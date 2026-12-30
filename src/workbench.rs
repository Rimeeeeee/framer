use crate::*;
use alloy_eips::{
    Decodable2718,
    eip8141::{EXPIRY_VERIFIER, EXPIRY_VERIFIER_RUNTIME},
};

pub fn expiry(tx: &mut TxEip8141, deadline: u64) -> Result<()> {
    ensure!(deadline > 0, "Choose a future expiry timestamp");
    ensure!(
        tx.frames.len() < alloy_eips::eip8141::MAX_FRAMES,
        "Expiry needs one additional frame"
    );
    tx.frames.insert(1, frames::expiry_frame(deadline));
    Ok(())
}

pub async fn simulate(app: &App, hash: B256) -> Result<Value> {
    let draft = app.draft.as_ref().context("Review the transaction first")?;
    ensure!(
        draft.tx.tx_hash() == hash,
        "The draft changed. Review it again"
    );
    ensure!(
        identity(app).await? == (draft.tx.chain_id, draft.genesis),
        "The network changed"
    );
    simulation(&app.client, &app.rpc, &draft.tx, true).await
}

pub fn call_request(tx: &TxEip8141, placeholders: bool) -> Value {
    let frames: Vec<_> = tx
        .frames
        .iter()
        .map(|f| {
            let data = if placeholders {
                f.proof().map(|c| c.encoded).unwrap_or(&f.data)
            } else {
                &f.data
            };
            json!({"mode":f.mode,"flags":format!("{:#x}",f.flags),
            "target":f.target,"executionGas":format!("{:#x}",f.limits.execution),
            "stateGas":format!("{:#x}",f.limits.state),"value":f.value,
            "data":hex::encode_prefixed(data)})
        })
        .collect();
    json!({"type":"0x6","from":tx.sender,"chainId":format!("{:#x}",tx.chain_id),
        "nonce":format!("{:#x}",tx.nonce),"nonceKeys":[],"frames":frames,
        "maxFee":tx.fees.max_fee,"maxPriorityFeePerGas":tx.fees.max_priority_fee_per_gas})
}

async fn simulation(
    client: &reqwest::Client,
    url: &str,
    tx: &TxEip8141,
    placeholders: bool,
) -> Result<Value> {
    let block = request_rpc(
        client,
        url,
        "eth_getBlockByNumber",
        json!(["latest", false]),
    )
    .await?;
    let at = block["hash"]
        .as_str()
        .context("Missing simulation block hash")?;
    let result = request_rpc(client, url, "debug_traceCall", json!([
        call_request(tx, placeholders), {"blockHash":at},
        {"tracer":"muxTracer","tracerConfig":{"callTracer":{"withLog":true},"prestateTracer":{"diffMode":true}}}
    ])).await?;
    ensure!(
        result["callTracer"].is_object() && result["prestateTracer"].is_object(),
        "The node did not return both call and state simulation traces"
    );
    Ok(
        json!({"hash":tx.tx_hash(),"blockHash":at,"blockNumber":block["number"],
        "proofsValidated":!placeholders,"calls":result["callTracer"],"state":result["prestateTracer"]}),
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Envelope {
    action: String,
    rpc: String,
    raw: Option<String>,
    transaction: Option<TxEip8141>,
    hash: Option<B256>,
}

// Custom accounts obtain their proof bytes from their own signer or co-signing workflow.
pub async fn envelope(State(state): State<Shared>, Json(req): Json<Envelope>) -> ApiResult {
    Ok(envelope_inner(state, req).await?)
}
async fn envelope_inner(state: Shared, req: Envelope) -> Result<Json<Value>> {
    let tx = if let Some(raw) = req.raw.as_ref().filter(|s| !s.trim().is_empty()) {
        TxEip8141::decode_2718_exact(&hex::decode(raw.trim())?).map_err(anyhow::Error::from)?
    } else {
        req.transaction
            .context("Enter a frame transaction or its raw bytes")?
    };
    tx.validate().map_err(anyhow::Error::from)?;
    ensure!(
        tx.blob_versioned_hashes.is_empty(),
        "Blob sidecars are not supported in this editor"
    );
    ensure!(
        tx.eip2718_encoded_length() <= 128 * 1024,
        "Envelope exceeds 128 KiB"
    );
    let calls = tx
        .frames
        .iter()
        .enumerate()
        .filter_map(|(i, f)| (!f.mode.is_proof() && !f.data.is_empty()).then_some(i))
        .collect::<Vec<_>>();
    let mut raw = Vec::new();
    tx.eip2718_encode(&mut raw);
    let mut summary = frames::summary(&tx, &calls)?;
    summary["transaction"] = serde_json::to_value(&tx)?;
    summary["raw"] = json!(hex::encode_prefixed(&raw));
    if req.action == "inspect" {
        return Ok(Json(summary));
    }
    let client = state.lock().await.client.clone();
    ensure!(
        matches!(reqwest::Url::parse(&req.rpc)?.scheme(), "http" | "https"),
        "Use an HTTP or HTTPS RPC"
    );
    let chain = quantity(&request_rpc(&client, &req.rpc, "eth_chainId", json!([])).await?)?;
    ensure!(
        chain == U256::from(tx.chain_id),
        "The envelope belongs to a different chain"
    );
    if req.action == "simulate" {
        let validation = request_rpc(
            &client,
            &req.rpc,
            "eth_simulateFrameTransaction",
            json!([hex::encode_prefixed(&raw), "latest"]),
        )
        .await?;
        ensure!(
            validation["valid"] == true,
            "Envelope validation failed: {}",
            validation["violation"]
        );
        let mut result = simulation(&client, &req.rpc, &tx, false).await?;
        result["validation"] = validation;
        return Ok(Json(result));
    }
    ensure!(
        req.action == "send" && req.hash == Some(tx.tx_hash()),
        "Inspect the envelope and confirm its hash before sending"
    );
    let validation = request_rpc(
        &client,
        &req.rpc,
        "eth_simulateFrameTransaction",
        json!([hex::encode_prefixed(&raw), "latest"]),
    )
    .await?;
    ensure!(
        validation["valid"] == true,
        "Envelope validation failed: {}",
        validation["violation"]
    );
    let hash = request_rpc(
        &client,
        &req.rpc,
        "eth_sendRawTransaction",
        json!([hex::encode_prefixed(raw)]),
    )
    .await?;
    ensure!(
        hash.as_str() == Some(tx.tx_hash().to_string().as_str()),
        "Unexpected transaction hash"
    );
    Ok(Json(json!({"hash":tx.tx_hash(),"validation":validation})))
}

pub async fn check_expiry(app: &App, tx: &TxEip8141) -> Result<()> {
    if let Some(f) = tx.frames.iter().find(|f| f.is_expiry_verifier()) {
        ensure!(
            rpc(app, "eth_getCode", json!([EXPIRY_VERIFIER, "latest"])).await?
                == json!(hex::encode_prefixed(EXPIRY_VERIFIER_RUNTIME)),
            "The canonical expiry verifier is not deployed on this network"
        );
        let block = rpc(app, "eth_getBlockByNumber", json!(["latest", false])).await?;
        ensure!(
            quantity(&block["timestamp"])?
                < U256::from(u64::from_be_bytes(f.data[..8].try_into()?)),
            "The transaction has expired"
        );
    }
    Ok(())
}
