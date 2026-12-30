use super::*;
use alloy_consensus::transaction::Recovered;
use alloy_eips::{Decodable2718, eip8141::FrameStatus};
use alloy_primitives::{keccak256, utils::parse_ether};
use evm2::{
    BaseEvmTypes, Evm, Precompiles, SpecId,
    bytecode::Bytecode,
    env::BlockEnvExt,
    ethereum::{TxEnvelope, ethereum_tx_registry},
    evm::{AccountInfo, InMemoryDB},
};

const CONTRACT: Address = Address::with_last_byte(0x92);

fn vm(sender: Address, owner: Option<wallet::PublicKey>) -> Evm<'static, BaseEvmTypes> {
    let code = owner.map(wallet::runtime).unwrap_or_default();
    let mut db = InMemoryDB::default();
    db.insert_account_info(
        &alloy_eips::eip8141::EXPIRY_VERIFIER,
        AccountInfo::default().with_code(Bytecode::new_legacy(
            alloy_eips::eip8141::EXPIRY_VERIFIER_RUNTIME.to_vec().into(),
        )),
    );
    // Revert on empty input, otherwise stop.
    db.insert_account_info(
        &CONTRACT,
        AccountInfo::default().with_code(Bytecode::new_legacy(hex!("366007575f5ffd5b00").into())),
    );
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
                    "eth_getBlockByNumber" => json!({"hash":genesis,"baseFeePerGas":"0x1","timestamp":"0x100","number":"0x1"}),
                    "debug_traceCall" => {
                        assert_eq!(request["params"][2]["tracer"], "muxTracer");
                        assert_eq!(serde_json::from_value::<alloy_eips::eip8141::FrameMode>(request["params"][0]["frames"][0]["mode"].clone()).unwrap(),alloy_eips::eip8141::FrameMode::Proof);
                        let proof = hex::decode(request["params"][0]["frames"][0]["data"].as_str().unwrap()).unwrap();
                        assert_eq!(proof.len(), if ethereum { 66 } else { 82 });
                        json!({"callTracer":{"type":"CALL","input":"0x","gasUsed":"0x100"},"prestateTracer":{"pre":{},"post":{}}})
                    }
                    "eth_getTransactionCount" => {
                        if mined.get().is_some() {
                            json!("0x1")
                        } else {
                            json!("0x0")
                        }
                    }
                    "eth_getBalance" => json!(format!("{:#x}", parse_ether("10").unwrap())),
                    "eth_maxPriorityFeePerGas" => json!("0x1"),
                    "debug_traceTransaction" if request["params"][0] == json!(B256::ZERO) => {
                        return Json(json!({"jsonrpc":"2.0","id":1,"error":{"code":-32601,"message":"Tracing unavailable"}}));
                    }
                    "debug_traceTransaction" => request["params"].clone(),
                    "eth_getCode" => {
                        if request["params"][0] == json!(alloy_eips::eip8141::EXPIRY_VERIFIER) {
                            json!(hex::encode_prefixed(alloy_eips::eip8141::EXPIRY_VERIFIER_RUNTIME))
                        } else if request["params"][0] == json!(sender) {
                            json!(code)
                        } else if request["params"][0] == json!(CONTRACT) {
                            json!("0x366007575f5ffd5b00")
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
    let transfer = |amount: &str| ActionFrame {
        to: recipient,
        amount: amount.into(),
        data: None,
        entry_point: false,
        atomic: false,
        execution: 30_000,
        state: 500_000,
    };
    let batch = |amount: &str, data: &str| {
        vec![
            ActionFrame {
                atomic: true,
                ..transfer(amount)
            },
            ActionFrame {
                to: CONTRACT,
                data: Some(data.into()),
                atomic: true,
                ..transfer("0.2")
            },
            ActionFrame {
                to: CONTRACT,
                data: Some("0xab".into()),
                entry_point: true,
                ..transfer("0")
            },
            transfer("0.3"),
        ]
    };
    for invalid in [
        vec![],
        (0..63).map(|_| transfer("0.01")).collect(),
        vec![ActionFrame {
            atomic: true,
            ..transfer("1")
        }],
        vec![ActionFrame {
            to: CONTRACT,
            ..transfer("1")
        }],
        vec![ActionFrame {
            data: Some("0x".into()),
            ..transfer("1")
        }],
        vec![ActionFrame {
            to: CONTRACT,
            entry_point: true,
            data: Some("0x".into()),
            ..transfer("1")
        }],
        vec![transfer("0.0000000000000000001")],
        batch("9.5", "0x12"),
        batch("0.1", "0x1"),
    ] {
        assert!(preview(&mut app, Some(invalid)).await.is_err());
    }
    let old = preview(&mut app, Some(vec![transfer("0.2")]))
        .await
        .unwrap();
    assert_eq!(old["frames"].as_array().unwrap().len(), 3);
    let expiring = prepare(&mut app, Some(vec![transfer("0.2")]), Some(1024))
        .await
        .unwrap();
    assert_eq!(expiring["expiry"], 1024);
    assert_eq!(expiring["frames"][1]["mode"], "Verify");
    assert_eq!(expiring["frames"][3]["mode"], "Sender");
    let mut tx = app.draft.as_ref().unwrap().tx.clone();
    app.wallet
        .as_ref()
        .unwrap()
        .sign_transaction(&mut tx)
        .unwrap();
    vm(sender, owner)
        .validate_frame_prefix(
            &Recovered::new_unchecked(TxEnvelope::Eip8141(tx), sender),
            3,
        )
        .unwrap();
    assert!(
        prepare(&mut app, Some(vec![transfer("0.2")]), Some(1))
            .await
            .is_err()
    );
    let draft = preview(&mut app, Some(batch("0.1", "0x1234")))
        .await
        .unwrap();
    let Json(sample) = test_preview(Json(TestPreview {
        frames: batch("0.1", "0x1234"),
        ethereum,
        nonce: 7,
        price: 3_000_000_000,
        sender,
        expiry: None,
    }))
    .await
    .map_err(|err| err.0)
    .unwrap();
    assert_eq!(sample["frames"], draft["frames"]);
    assert_eq!(sample["nonce"], "7");
    assert!(sample.get("raw").is_none());
    assert_eq!(draft["amount"], format_ether(parse_ether("0.6").unwrap()));
    assert_eq!(draft["frames"][3]["data"], "0x1234");
    assert_eq!(draft["frames"][4]["mode"], "Default");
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
    let sim = workbench::simulate(&app, serde_json::from_value(draft["hash"].clone()).unwrap())
        .await
        .unwrap();
    assert_eq!(sim["proofsValidated"], false);
    assert_eq!(sim["blockHash"], json!(genesis));
    assert_eq!(app.wallet.as_ref().unwrap().data.used, 0);
    let prepared = sign(
        &mut app,
        serde_json::from_value(draft["hash"].clone()).unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(prepared["hash"], draft["hash"]);
    assert_eq!(prepared["gas"], draft["gas"]);
    assert_eq!(prepared["maxFee"], draft["maxFee"]);
    assert_eq!(prepared["frames"], draft["frames"]);
    assert_eq!(app.wallet.as_ref().unwrap().data.history.len(), 1);
    assert_eq!(view(&app).unwrap()["prepared"], prepared);
    let submitted = send(&mut app, prepared["hash"].as_str().unwrap())
        .await
        .unwrap();
    assert_eq!(submitted["hash"], prepared["hash"]);
    let retry = send(&mut app, prepared["hash"].as_str().unwrap())
        .await
        .unwrap();
    assert_eq!(retry["hash"], prepared["hash"]);
    let saved = app.wallet.as_ref().unwrap().data.prepared.as_ref().unwrap();
    let raw = hex::decode(&saved.raw).unwrap();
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
        saved.raw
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
        parse_ether("0.4").unwrap()
    );
    assert_eq!(
        evm.state_mut().account(&CONTRACT).unwrap().balance(),
        parse_ether("0.2").unwrap()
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
        preview(&mut app, Some(vec![transfer("0.2")]))
            .await
            .is_err(),
        "Never sign a second transaction for an outstanding nonce"
    );
    let bump = preview(&mut app, None).await.unwrap();
    assert_eq!(app.wallet.as_ref().unwrap().data.used, 1);
    let replacement = sign(
        &mut app,
        serde_json::from_value(bump["hash"].clone()).unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(replacement["frames"], draft["frames"]);
    let replacement = app
        .wallet
        .as_ref()
        .unwrap()
        .data
        .prepared
        .as_ref()
        .unwrap()
        .transaction()
        .unwrap();
    let original = TxEip8141::decode_2718_exact(&raw).unwrap();
    assert_eq!(replacement.nonce, original.nonce);
    assert_eq!(replacement.frames[1..], original.frames[1..]);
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
    assert_eq!(refreshed["settled"]["frames"], draft["frames"]);
    assert!(app.wallet.as_ref().unwrap().data.prepared.is_none());
    if ethereum {
        let w = app.wallet.as_ref().unwrap();
        let mut failing = original;
        failing.frames = frames::build(w.proof_frame().unwrap(), batch("0.1", "0x"))
            .unwrap()
            .0;
        w.sign_transaction(&mut failing).unwrap();
        let mut evm = vm(sender, owner);
        let result = evm
            .transact(&Recovered::new_unchecked(
                TxEnvelope::Eip8141(failing),
                sender,
            ))
            .unwrap()
            .commit();
        let receipts = result.frame.unwrap().receipts;
        assert_eq!(receipts[3].status, FrameStatus::Failure);
        assert_eq!(receipts[4].status, FrameStatus::SkippedAtomicBatch);
        // Only the independent transfer after the failed group persists.
        assert_eq!(
            evm.state_mut().account(&recipient).unwrap().balance(),
            parse_ether("0.3").unwrap()
        );
    }
    if ethereum {
        let rpc = app.rpc.clone();
        let state = Arc::new(Mutex::new(app));
        let request = serde_json::from_value(
            json!({"action":"inspect","rpc":rpc,"raw":hex::encode_prefixed(&raw)}),
        )
        .unwrap();
        let Json(inspected) = workbench::envelope(State(state.clone()), Json(request))
            .await
            .map_err(|e| e.0)
            .unwrap();
        assert_eq!(inspected["hash"], prepared["hash"]);
        assert_eq!(inspected["raw"], hex::encode_prefixed(&raw));
        let request = serde_json::from_value(
            json!({"action":"send","rpc":rpc,"raw":hex::encode_prefixed(&raw),"hash":B256::ZERO}),
        )
        .unwrap();
        assert!(
            workbench::envelope(State(state.clone()), Json(request))
                .await
                .is_err()
        );
        let unavailable = trace(
            State(state.clone()),
            Json(TraceRequest {
                rpc: rpc.clone(),
                hash: B256::ZERO,
                kind: TraceKind::Calls,
            }),
        )
        .await
        .unwrap_err();
        assert!(unavailable.0.to_string().contains("Tracing unavailable"));
        for (kind, tracer) in [
            (TraceKind::Calls, json!("callTracer")),
            (TraceKind::Steps, Value::Null),
            (TraceKind::State, json!("prestateTracer")),
        ] {
            let Json(params) = trace(
                State(state.clone()),
                Json(TraceRequest {
                    rpc: rpc.clone(),
                    hash: genesis,
                    kind,
                }),
            )
            .await
            .map_err(|e| e.0)
            .unwrap();
            assert_eq!(params[0], json!(genesis));
            assert_eq!(params[1]["tracer"], tracer);
            if tracer.is_null() {
                assert_eq!(params[1]["enableMemory"], true);
                assert!(params[1]["limit"].as_u64().unwrap() > 0);
            }
        }
    }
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
