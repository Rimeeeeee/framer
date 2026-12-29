use super::*;
use alloy_consensus::transaction::Recovered;
use alloy_eips::{Decodable2718, eip8141::FrameStatus};
use alloy_primitives::keccak256;
use evm2::{
    BaseEvmTypes, Evm, Precompiles, SpecId,
    bytecode::Bytecode,
    env::BlockEnvExt,
    ethereum::{TxEnvelope, ethereum_tx_registry},
    evm::{AccountInfo, InMemoryDB},
};

fn vm(sender: Address, owner: Option<wallet::PublicKey>) -> Evm<'static, BaseEvmTypes> {
    let code = owner.map(wallet::runtime).unwrap_or_default();
    let mut db = InMemoryDB::default();
    db.insert_account_info(
        &sender,
        AccountInfo::default()
            .with_balance(parse_ether("10").unwrap())
            .with_code(Bytecode::new_legacy(code.into())),
    );
    Evm::new(
        SpecId::BOGOTA,
        BlockEnvExt::default(),
        ethereum_tx_registry(SpecId::BOGOTA),
        db,
        Precompiles::base(SpecId::BOGOTA),
    )
}
#[tokio::test]
async fn real_prepare_roundtrip_executes_and_rejects_wrong_owner_and_tampering() {
    exercise_transfer(false).await;
}
#[tokio::test]
async fn imported_ethereum_key_sends_from_its_existing_address() {
    exercise_transfer(true).await;
}
async fn exercise_transfer(ethereum: bool) {
    let path = std::env::temp_dir()
        .join(format!("framer-transfer-{}", rand::random::<u64>()))
        .join("vault.json");
    let w = if ethereum {
        OpenWallet::import_ethereum(&path, "test-password-123", &format!("0x{:064x}", 1)).unwrap()
    } else {
        OpenWallet::create(&path, "test-password-123").unwrap()
    };
    let sender = w
        .ethereum_address()
        .unwrap()
        .unwrap_or(Address::with_last_byte(0x90));
    if ethereum {
        assert_eq!(
            sender,
            "0x7e5f4552091a69125d5dfcb7b8c2659029395bdf"
                .parse::<Address>()
                .unwrap()
        );
    }
    let restored = Vault::open(&path, "test-password-123").unwrap();
    assert_eq!(
        restored.ethereum_address().unwrap(),
        w.ethereum_address().unwrap()
    );
    let recipient = Address::with_last_byte(0x91);
    let owner = (!ethereum).then(|| w.public_key());
    let code = hex::encode_prefixed(owner.map(wallet::runtime).unwrap_or_default());
    let genesis = B256::repeat_byte(7);
    let mined = Arc::new(std::sync::OnceLock::<Value>::new());
    let observed = mined.clone();
    let mock = Router::new().route(
        "/",
        post(move |Json(request): Json<Value>| {
            let code = code.clone();
            let mined = observed.clone();
            async move {
                let result = match request["method"].as_str().unwrap() {
                    "eth_chainId" => json!("0x1"),
                    "eth_getBlockByNumber" => json!({"hash":genesis,"baseFeePerGas":"0x1"}),
                    "eth_getTransactionCount" => {
                        if mined.get().is_some() {
                            json!("0x1")
                        } else {
                            json!("0x0")
                        }
                    }
                    "eth_getBalance" => json!(format!("{:#x}", parse_ether("10").unwrap())),
                    "eth_maxPriorityFeePerGas" => json!("0x1"),
                    "eth_getCode" => {
                        if request["params"][0] == json!(sender) {
                            json!(code)
                        } else {
                            json!("0x")
                        }
                    }
                    "eth_getTransactionReceipt" => match mined.get() {
                        Some(hash) if hash == &request["params"][0] => {
                            json!({"transactionHash":hash})
                        }
                        _ => Value::Null,
                    },
                    "eth_sendRawTransaction" => {
                        let raw = hex::decode(request["params"][0].as_str().unwrap()).unwrap();
                        json!(TxEip8141::decode_2718_exact(&raw).unwrap().tx_hash())
                    }
                    _ => panic!("Unexpected RPC method"),
                };
                Json(json!({"jsonrpc":"2.0","id":1,"result":result}))
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
    let mut app = App {
        wallet: Some(w),
        draft: None,
        path: path.clone(),
        rpc: format!("http://{addr}"),
        client: reqwest::Client::new(),
    };
    app.wallet.as_mut().unwrap().data.accounts.push(Account {
        chain_id: 1,
        genesis,
        address: sender,
        deployment: None,
    });
    let old = preview(&mut app, recipient, "0.2", false).await.unwrap();
    let draft = preview(&mut app, recipient, "0.1", false).await.unwrap();
    assert!(
        sign(
            &mut app,
            serde_json::from_value(old["hash"].clone()).unwrap()
        )
        .await
        .is_err()
    );
    assert_eq!(app.wallet.as_ref().unwrap().data.used, 0);
    assert!(app.wallet.as_ref().unwrap().data.prepared.is_none());
    let prepared = sign(
        &mut app,
        serde_json::from_value(draft["hash"].clone()).unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(prepared["hash"], draft["hash"]);
    assert_eq!(prepared["gas"], draft["gas"]);
    assert_eq!(prepared["maxFee"], draft["maxFee"]);
    let submitted = send(&mut app, prepared["hash"].as_str().unwrap())
        .await
        .unwrap();
    assert_eq!(submitted["hash"], prepared["hash"]);
    let retry = send(&mut app, prepared["hash"].as_str().unwrap())
        .await
        .unwrap();
    assert_eq!(retry["hash"], prepared["hash"]);
    let raw = hex::decode(prepared["raw"].as_str().unwrap()).unwrap();
    let tx = TxEip8141::decode_2718_exact(&raw).unwrap();
    assert!(tx.nonce_keys.as_deref().unwrap_or_default().is_empty());
    assert_eq!(tx.frames[0].data.len(), if ethereum { 131 } else { 6854 });
    assert!(tx.frames[0].proof().unwrap().uses_signing_hash());
    tx.validate().unwrap();
    assert_eq!(tx.tx_hash().to_string(), prepared["hash"].as_str().unwrap());
    assert_eq!(app.wallet.as_ref().unwrap().data.used, 1);
    assert_eq!(
        Vault::open(&path, "test-password-123")
            .unwrap()
            .data
            .prepared
            .as_ref()
            .unwrap()
            .raw,
        prepared["raw"]
    );
    // Public prefix and full execution both run the devnet's independent leanVM verifier.
    let recovered = Recovered::new_unchecked(TxEnvelope::Eip8141(tx.clone()), sender);
    let mut evm = vm(sender, owner);
    let prefix = evm.validate_frame_prefix(&recovered, 2).unwrap();
    assert!(prefix.sender_approved);
    assert_eq!(prefix.payer, sender);
    let result = evm.transact(&recovered).unwrap().commit();
    assert!(
        result
            .frame
            .unwrap()
            .receipts
            .iter()
            .all(|r| r.status == FrameStatus::Success)
    );
    assert_eq!(
        evm.state_mut().account(&recipient).unwrap().balance(),
        parse_ether("0.1").unwrap()
    );
    assert_eq!(evm.state_mut().account(&sender).unwrap().nonce(), 1);
    let mut changed = tx.clone();
    changed.frames[2].value += U256::ONE;
    assert!(
        vm(sender, owner)
            .transact(&Recovered::new_unchecked(
                TxEnvelope::Eip8141(changed),
                sender
            ))
            .is_err()
    );
    if !ethereum {
        // A cryptographically valid claim for another key cannot authorize this account.
        let other_owner = Some([99; 40]);
        let err = vm(sender, other_owner).transact(&recovered).unwrap_err();
        assert!(matches!(
            err,
            evm2::registry::HandlerError::InvalidFrameTransaction(
                evm2::registry::FrameTransactionError::VerifyFrameFailed
            )
        ));
    }
    assert!(
        preview(&mut app, recipient, "0.2", false).await.is_err(),
        "Never sign a second transaction for an outstanding nonce"
    );
    let bump = preview(&mut app, recipient, "0.1", true).await.unwrap();
    assert_eq!(app.wallet.as_ref().unwrap().data.used, 1);
    let replacement = sign(
        &mut app,
        serde_json::from_value(bump["hash"].clone()).unwrap(),
    )
    .await
    .unwrap();
    let replacement =
        TxEip8141::decode_2718_exact(&hex::decode(replacement["raw"].as_str().unwrap()).unwrap())
            .unwrap();
    let original = TxEip8141::decode_2718_exact(&raw).unwrap();
    assert_eq!(replacement.nonce, original.nonce);
    assert_eq!(replacement.frames[2], original.frames[2]);
    assert!(replacement.fees.max_fee > original.fees.max_fee);
    assert!(replacement.fees.max_priority_fee_per_gas > original.fees.max_priority_fee_per_gas);
    assert_eq!(app.wallet.as_ref().unwrap().data.used, 2);
    vm(sender, owner)
        .validate_frame_prefix(
            &Recovered::new_unchecked(TxEnvelope::Eip8141(replacement), sender),
            2,
        )
        .unwrap();
    // The original transaction can still win after a replacement was signed.
    mined.set(prepared["hash"].clone()).unwrap();
    let refreshed = refresh(&mut app).await.unwrap();
    assert_eq!(refreshed["settled"]["hash"], prepared["hash"]);
    assert!(app.wallet.as_ref().unwrap().data.prepared.is_none());
    server.abort();
    std::fs::remove_file(&path).unwrap();
    std::fs::remove_dir(path.parent().unwrap()).unwrap();
}

#[test]
fn creation_bytecode_deploys_the_exact_account_runtime() {
    use alloy_consensus::TxLegacy;
    use alloy_primitives::TxKind;
    let deployer = Address::with_last_byte(0x93);
    let owner = [42; 40];
    let mut db = InMemoryDB::default();
    db.insert_account_info(
        &deployer,
        AccountInfo::default().with_balance(parse_ether("1").unwrap()),
    );
    let mut evm = Evm::<BaseEvmTypes>::new(
        SpecId::BOGOTA,
        BlockEnvExt::default(),
        ethereum_tx_registry(SpecId::BOGOTA),
        db,
        Precompiles::base(SpecId::BOGOTA),
    );
    let tx = TxLegacy {
        chain_id: Some(1),
        gas_limit: 1_000_000,
        to: TxKind::Create,
        input: wallet::initcode(owner).into(),
        ..Default::default()
    };
    let tx = Recovered::new_unchecked(TxEnvelope::Legacy(tx), deployer);
    let result = evm.transact(&tx).unwrap().commit();
    assert!(result.status);
    let deployed = evm
        .state_mut()
        .account(&deployer.create(0))
        .unwrap()
        .code_hash();
    assert_eq!(deployed, keccak256(wallet::runtime(owner)));
}
