use crate::*;
use alloy_eips::eip8141::{
    DEFAULT_ACCOUNT, DEFAULT_ACCOUNT_KEY_SLOT, Frame, FrameLimits, FrameMode, LEANSPHINCS_VERIFIER,
    SET_KEY_SELECTOR,
};

pub fn delegation() -> Vec<u8> {
    [&[0xef, 0x01, 0x01][..], DEFAULT_ACCOUNT.as_slice()].concat()
}
pub fn stored_key(public: wallet::PublicKey) -> Vec<u8> {
    let mut bytes = LEANSPHINCS_VERIFIER.as_slice().to_vec();
    bytes.push(public.len() as u8);
    bytes.extend(public);
    bytes.resize(64, 0);
    bytes
}
pub fn frames(w: &OpenWallet) -> Result<Vec<Frame>> {
    let mut data = SET_KEY_SELECTOR.to_vec();
    data.extend(LEANSPHINCS_VERIFIER.as_slice());
    data.extend(w.public_key());
    Ok(vec![
        w.proof_frame()?,
        w.pq_proof(),
        Frame {
            mode: FrameMode::Verify,
            flags: 3,
            limits: FrameLimits {
                execution: 10_000,
                state: 0,
            },
            ..Default::default()
        },
        Frame {
            mode: FrameMode::Sender,
            limits: FrameLimits {
                execution: 100_000,
                state: 500_000,
            },
            data: data.into(),
            ..Default::default()
        },
    ])
}
pub fn view(w: &OpenWallet) -> Option<Value> {
    w.data.migration.as_ref().map(|m| {
        json!({"account":m.account,"publicKey":hex::encode_prefixed(w.public_key()),
        "confirmed":!w.data.ethereum,"backedUp":m.backed_up,"delegate":DEFAULT_ACCOUNT})
    })
}
pub async fn matches(app: &App) -> Result<bool> {
    let w = app.wallet.as_ref().context("Unlock the wallet")?;
    let m = w
        .data
        .migration
        .as_ref()
        .context("No migration was prepared")?;
    ensure!(
        identity(app).await? == (m.account.chain_id, m.account.genesis),
        "Reconnect to the migration network"
    );
    if rpc(app, "eth_getCode", json!([m.account.address, "latest"])).await?
        != json!(hex::encode_prefixed(delegation()))
    {
        return Ok(false);
    }
    let mut bytes = Vec::new();
    for i in 0..2 {
        bytes.extend(
            quantity(
                &rpc(
                    app,
                    "eth_getStorageAt",
                    json!([
                        m.account.address,
                        format!("{:#x}", DEFAULT_ACCOUNT_KEY_SLOT + U256::from(i)),
                        "latest"
                    ]),
                )
                .await?,
            )?
            .to_be_bytes::<32>(),
        );
    }
    Ok(bytes == stored_key(w.public_key()))
}
pub async fn reconcile(app: &mut App) -> Result<()> {
    let Some(w) = &app.wallet else { return Ok(()) };
    if !w.data.ethereum || w.data.migration.is_none() {
        return Ok(());
    }
    let m = w.data.migration.as_ref().unwrap();
    if identity(app).await? != (m.account.chain_id, m.account.genesis) {
        return Ok(());
    }
    if matches(app).await? {
        let w = app.wallet.as_mut().unwrap();
        w.data.ethereum = false;
        if let Err(err) = w.save(&app.path) {
            w.data.ethereum = true;
            return Err(err);
        }
    }
    Ok(())
}
pub async fn prepare(app: &mut App) -> Result<Value> {
    let account = current(app).await?;
    let w = app.wallet.as_ref().context("Unlock the wallet")?;
    ensure!(w.data.ethereum, "This wallet already uses leanSPHINCS");
    ensure!(
        w.data.prepared.is_none(),
        "Finish the outstanding signed transaction first"
    );
    check_code(app, account.address).await?;
    let w = app.wallet.as_mut().unwrap();
    w.prepare_migration(account.clone())?;
    w.save(&app.path)?;
    let nonce = quantity(
        &rpc(
            app,
            "eth_getTransactionCount",
            json!([account.address, "latest"]),
        )
        .await?,
    )?
    .try_into()?;
    let mut tx = TxEip8141 {
        chain_id: account.chain_id,
        nonce,
        sender: account.address,
        nonce_keys: Some(vec![]),
        frames: frames(app.wallet.as_ref().unwrap())?,
        ..Default::default()
    };
    let block = rpc(app, "eth_getBlockByNumber", json!(["latest", false])).await?;
    let tip = quantity(&rpc(app, "eth_maxPriorityFeePerGas", json!([])).await?)?;
    let max_fee = quantity(&block["baseFeePerGas"])?
        .checked_mul(U256::from(2))
        .and_then(|n| n.checked_add(tip))
        .and_then(|n| n.checked_mul(U256::from(tx.gas_limit())))
        .context("Fee overflow")?;
    tx.fees = TransactionFees {
        max_fee,
        max_priority_fee_per_gas: tip,
    };
    tx.validate()?;
    check_balance(app, &tx).await?;
    let mut summary = frames::summary(&tx, &[3])?;
    summary["migration"] = json!(true);
    app.draft = Some(Draft {
        tx,
        calls: vec![3],
        genesis: account.genesis,
        replaces: None,
        migration: true,
    });
    Ok(summary)
}
pub async fn check_balance(app: &App, tx: &TxEip8141) -> Result<()> {
    ensure!(
        quantity(&rpc(app, "eth_getBalance", json!([tx.sender, "latest"])).await?)?
            >= tx.fees.max_fee,
        "Insufficient balance for the migration fee"
    );
    Ok(())
}
pub fn check_draft(w: &OpenWallet, tx: &TxEip8141) -> Result<()> {
    let m = w
        .data
        .migration
        .as_ref()
        .context("Prepare migration first")?;
    ensure!(
        w.data.ethereum && m.backed_up,
        "Download the PQ backup before signing migration"
    );
    ensure!(
        tx.sender == m.account.address
            && tx.chain_id == m.account.chain_id
            && tx.frames == frames(w)?,
        "The migration draft changed"
    );
    Ok(())
}
