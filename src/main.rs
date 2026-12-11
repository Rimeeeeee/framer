mod wallet;

use alloy_consensus::TxEip8141;
use alloy_eips::Decodable2718;
use alloy_eips::eip8141::{Frame, FrameLimits, FrameMode, TransactionFees};
use alloy_primitives::{
    Address, B256, U256, hex,
    utils::{format_ether, parse_ether},
};
use anyhow::{Context, Result, bail, ensure};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State},
    http::StatusCode,
    response::{Html, IntoResponse},
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{path::PathBuf, sync::Arc, time::Duration};
use tokio::sync::Mutex;
use wallet::{Account, OpenWallet, Prepared, Vault};

const ORIGIN: &str = "http://127.0.0.1:8141";
struct App {
    wallet: Option<OpenWallet>,
    path: PathBuf,
    rpc: String,
    client: reqwest::Client,
}
type Shared = Arc<Mutex<App>>;
struct ApiError(anyhow::Error);
impl<E: Into<anyhow::Error>> From<E> for ApiError {
    fn from(e: E) -> Self {
        Self(e.into())
    }
}
impl IntoResponse for ApiError {
    fn into_response(self) -> axum::response::Response {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": self.0.to_string()})),
        )
            .into_response()
    }
}
type ApiResult = Result<Json<Value>, ApiError>;

#[tokio::main]
async fn main() -> Result<()> {
    let data_dir = std::env::var_os("FRAMER_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or(std::env::current_dir()?.join(".framer"));
    let state = Arc::new(Mutex::new(App {
        wallet: None,
        path: data_dir.join("vault.json"),
        rpc: "http://127.0.0.1:8545".into(),
        client: reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .redirect(reqwest::redirect::Policy::none())
            .build()?,
    }));
    let router = Router::new()
        .route(
            "/",
            get(|| async { Html(include_str!("../ui/index.html")) }),
        )
        .route("/api/status", get(status))
        .route("/api/action", post(action))
        .layer(DefaultBodyLimit::max(32_768))
        .layer(axum::middleware::from_fn(guard))
        .with_state(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:8141")
        .await
        .context("Framer is already running, or port 8141 is unavailable")?;
    println!(
        "Framer is ready at {ORIGIN}\nVault directory: {}",
        data_dir.display()
    );
    axum::serve(listener, router)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}

async fn guard(
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let headers = request.headers();
    let valid_host = headers.get("host").and_then(|h| h.to_str().ok()) == Some("127.0.0.1:8141");
    let valid_origin = headers.get("origin").is_none_or(|h| h == ORIGIN);
    let same_site = headers
        .get("sec-fetch-site")
        .is_none_or(|h| h == "same-origin" || h == "none");
    let valid_post =
        request.method() != "POST" || headers.get("x-framer-request").is_some_and(|h| h == "1");
    if !(valid_host && valid_origin && same_site && valid_post) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let mut response = next.run(request).await;
    let h = response.headers_mut();
    h.insert("content-security-policy", "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'".parse().unwrap());
    h.insert("cache-control", "no-store".parse().unwrap());
    h.insert("x-content-type-options", "nosniff".parse().unwrap());
    response
}

async fn status(State(state): State<Shared>) -> ApiResult {
    let app = state.lock().await;
    Ok(Json(view(&app)))
}
fn view(app: &App) -> Value {
    json!({"exists": app.path.exists(), "unlocked": app.wallet.is_some(), "rpc": app.rpc,
        "ethereum": app.wallet.as_ref().is_some_and(|w| w.data.ethereum),
        "address": app.wallet.as_ref().and_then(|w| w.ethereum_address().ok().flatten()),
        "publicKey": app.wallet.as_ref().filter(|w| !w.data.ethereum).map(|w| hex::encode_prefixed(w.public_key())),
        "used": app.wallet.as_ref().map(|w| w.data.used), "budget": wallet::SIGNING_BUDGET,
        "accounts": app.wallet.as_ref().map(|w| &w.data.accounts),
        "prepared": app.wallet.as_ref().and_then(|w| w.data.prepared.as_ref())})
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Action {
    action: String,
    password: Option<String>,
    private_key: Option<String>,
    rpc: Option<String>,
    address: Option<String>,
    to: Option<String>,
    amount: Option<String>,
    hash: Option<String>,
}
impl Action {
    fn text<'a>(&'a self, value: &'a Option<String>, name: &str) -> Result<&'a str> {
        value
            .as_deref()
            .filter(|v| !v.is_empty())
            .with_context(|| format!("Enter {name}"))
    }
}

async fn action(State(state): State<Shared>, Json(req): Json<Action>) -> ApiResult {
    Ok(Json(action_inner(state, req).await?))
}
async fn action_inner(state: Shared, mut req: Action) -> Result<Value> {
    let mut app = state.lock().await;
    let response = match req.action.as_str() {
        "create" | "import" | "unlock" => {
            let password =
                zeroize::Zeroizing::new(req.password.take().context("Enter a password")?);
            ensure!(app.wallet.is_none(), "Lock the current wallet first");
            app.wallet = Some(if req.action == "create" {
                OpenWallet::create(&app.path, &password)?
            } else if req.action == "import" {
                let private_key = zeroize::Zeroizing::new(
                    req.private_key
                        .take()
                        .context("Enter your Ethereum private key")?,
                );
                OpenWallet::import_ethereum(&app.path, &password, &private_key)?
            } else {
                Vault::open(&app.path, &password)?
            });
            view(&app)
        }
        "lock" => {
            app.wallet = None;
            view(&app)
        }
        "connect" => {
            let rpc = req.text(&req.rpc, "an RPC URL")?;
            let url = reqwest::Url::parse(rpc)?;
            ensure!(
                matches!(url.scheme(), "http" | "https"),
                "Use an HTTP or HTTPS RPC URL"
            );
            app.rpc = rpc.into();
            network(&app).await?
        }
        "backup" => {
            ensure!(app.wallet.is_some(), "Unlock your wallet");
            json!({"vault":std::fs::read_to_string(&app.path)?})
        }
        "initcode" => {
            ensure!(
                !app.wallet
                    .as_ref()
                    .context("Unlock your wallet")?
                    .data
                    .ethereum,
                "Ethereum EOAs use their existing address directly"
            );
            json!({"initcode":hex::encode_prefixed(wallet::initcode(app.wallet.as_ref().context("Unlock your wallet")?.owner()))})
        }
        "refresh" => refresh(&mut app).await?,
        "deploy" => deploy(&mut app, req.address.as_deref()).await?,
        "attach" => {
            attach(
                &mut app,
                req.text(&req.address, "the wallet address")?.parse()?,
            )
            .await?
        }
        "prepare" => {
            prepare(
                &mut app,
                req.text(&req.to, "a recipient address")?.parse()?,
                req.text(&req.amount, "an ETH amount")?,
                false,
            )
            .await?
        }
        "bump" => {
            let previous = app
                .wallet
                .as_ref()
                .context("Unlock your wallet")?
                .data
                .prepared
                .clone()
                .context("Review a transfer first")?;
            ensure!(
                req.text(&req.hash, "the reviewed hash")?.parse::<B256>()? == previous.hash,
                "The reviewed transfer changed"
            );
            prepare(&mut app, previous.to, &previous.amount, true).await?
        }
        "send" => {
            send(
                &mut app,
                req.text(&req.hash, "the reviewed transaction hash")?,
            )
            .await?
        }
        "receipt" => receipt(&app, req.text(&req.hash, "a transaction hash")?).await?,
        _ => bail!("Unknown action"),
    };
    Ok(response)
}
async fn rpc(app: &App, method: &str, params: Value) -> Result<Value> {
    let response: Value = app
        .client
        .post(&app.rpc)
        .json(&json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}))
        .send()
        .await
        .context("Could not reach the RPC")?
        .error_for_status()?
        .json()
        .await?;
    if let Some(error) = response.get("error") {
        bail!(
            "{method}: {}",
            error["message"]
                .as_str()
                .unwrap_or("RPC rejected the request")
        );
    }
    response
        .get("result")
        .cloned()
        .context("RPC response has no result")
}
fn quantity(value: &Value) -> Result<U256> {
    value
        .as_str()
        .context("Expected an RPC quantity")?
        .parse()
        .context("Invalid RPC quantity")
}
async fn identity(app: &App) -> Result<(u64, B256)> {
    let chain = quantity(&rpc(app, "eth_chainId", json!([])).await?)?
        .try_into()
        .context("Chain ID exceeds u64")?;
    let genesis = rpc(app, "eth_getBlockByNumber", json!(["0x0", false])).await?["hash"]
        .as_str()
        .context("Genesis block unavailable")?
        .parse()?;
    Ok((chain, genesis))
}
async fn network(app: &App) -> Result<Value> {
    let (chain, genesis) = identity(app).await?;
    let accounts = rpc(app, "eth_accounts", json!([]))
        .await
        .unwrap_or(json!([]));
    Ok(json!({"chainId":chain,"genesis":genesis,"deployers":accounts}))
}
async fn current(app: &App) -> Result<Account> {
    let (chain, genesis) = identity(app).await?;
    if let Some(address) = app
        .wallet
        .as_ref()
        .context("Unlock your wallet")?
        .ethereum_address()?
    {
        return Ok(Account {
            chain_id: chain,
            genesis,
            address,
            deployment: None,
        });
    }
    app.wallet
        .as_ref()
        .context("Unlock your wallet")?
        .data
        .accounts
        .iter()
        .find(|a| a.chain_id == chain && a.genesis == genesis)
        .cloned()
        .context("Deploy or attach the wallet on this network")
}
async fn check_code(app: &App, address: Address) -> Result<()> {
    let wallet = app.wallet.as_ref().context("Unlock your wallet")?;
    let code = rpc(app, "eth_getCode", json!([address, "latest"])).await?;
    if wallet.data.ethereum {
        ensure!(
            wallet.ethereum_address()? == Some(address),
            "The account does not match the imported key"
        );
        ensure!(
            code == "0x",
            "This imported EOA has delegated code. Framer currently supports undelegated EOAs."
        );
        return Ok(());
    }
    let owner = wallet.owner();
    ensure!(
        code.as_str() == Some(hex::encode_prefixed(wallet::runtime(owner)).as_str()),
        "This address does not contain this wallet's Framer account code"
    );
    Ok(())
}
async fn attach(app: &mut App, address: Address) -> Result<Value> {
    ensure!(
        !app.wallet
            .as_ref()
            .context("Unlock your wallet")?
            .data
            .ethereum,
        "Ethereum EOAs use their existing address directly"
    );
    ensure!(
        app.wallet
            .as_ref()
            .context("Unlock your wallet")?
            .data
            .prepared
            .is_none(),
        "Finish the outstanding transfer and refresh before attaching another account"
    );
    check_code(app, address).await?;
    let (chain_id, genesis) = identity(app).await?;
    let path = app.path.clone();
    let w = app.wallet.as_mut().context("Unlock your wallet")?;
    w.data
        .accounts
        .retain(|a| a.chain_id != chain_id || a.genesis != genesis);
    w.data.accounts.push(Account {
        chain_id,
        genesis,
        address,
        deployment: None,
    });
    w.save(&path)?;
    refresh(app).await
}
async fn deploy(app: &mut App, from: Option<&str>) -> Result<Value> {
    let (chain_id, genesis) = identity(app).await?;
    let w = app.wallet.as_ref().context("Unlock your wallet")?;
    ensure!(
        !w.data.ethereum,
        "An imported Ethereum EOA is ready to use without deployment"
    );
    ensure!(
        !w.data
            .accounts
            .iter()
            .any(|a| a.chain_id == chain_id && a.genesis == genesis),
        "A wallet is already deployed or awaiting deployment on this network"
    );
    let owner = w.owner();
    let accounts = rpc(app, "eth_accounts", json!([])).await?;
    let from: Address = from.or_else(|| accounts[0].as_str()).context("RPC has no unlocked funded account. Deploy the initcode with your external signer, then attach its address.")?.parse()?;
    let initcode = hex::encode_prefixed(wallet::initcode(owner));
    let request = json!({"from":from,"data":initcode,"value":"0x0"});
    let gas = rpc(app, "eth_estimateGas", json!([request])).await?;
    let hash = rpc(
        app,
        "eth_sendTransaction",
        json!([{"from":from,"data":initcode,"value":"0x0","gas":gas}]),
    )
    .await?;
    let hash: B256 = hash.as_str().context("Invalid deployment hash")?.parse()?;
    let path = app.path.clone();
    let w = app.wallet.as_mut().unwrap();
    w.data.accounts.push(Account {
        chain_id,
        genesis,
        address: Address::ZERO,
        deployment: Some(hash),
    });
    w.save(&path)?;
    Ok(json!({"deployment":hash}))
}
async fn refresh(app: &mut App) -> Result<Value> {
    let mut account = current(app).await?;
    if account.address.is_zero() {
        let hash = account.deployment.context("Missing deployment hash")?;
        let receipt = rpc(app, "eth_getTransactionReceipt", json!([hash])).await?;
        if receipt.is_null() {
            return Ok(json!({"pendingDeployment":hash}));
        }
        let path = app.path.clone();
        if receipt["status"] != "0x1" {
            let w = app.wallet.as_mut().unwrap();
            w.data.accounts.retain(|a| a.deployment != Some(hash));
            w.save(&path)?;
            bail!("Wallet deployment failed. You can retry deployment.");
        }
        account.address = receipt["contractAddress"]
            .as_str()
            .context("No contract address in receipt")?
            .parse()?;
        check_code(app, account.address).await?;
        let w = app.wallet.as_mut().unwrap();
        *w.data
            .accounts
            .iter_mut()
            .find(|a| a.deployment == Some(hash))
            .unwrap() = account.clone();
        w.save(&path)?;
    }
    check_code(app, account.address).await?;
    let balance = quantity(&rpc(app, "eth_getBalance", json!([account.address, "latest"])).await?)?;
    let nonce = rpc(
        app,
        "eth_getTransactionCount",
        json!([account.address, "latest"]),
    )
    .await?;
    let mined = app
        .wallet
        .as_ref()
        .unwrap()
        .data
        .prepared
        .as_ref()
        .is_some_and(|p| {
            p.chain_id == account.chain_id
                && p.genesis == account.genesis
                && quantity(&nonce).is_ok_and(|n| n > U256::from(p.nonce))
        });
    if mined {
        let path = app.path.clone();
        let wallet = app.wallet.as_mut().unwrap();
        wallet.data.prepared = None;
        wallet.save(&path)?;
    }
    Ok(
        json!({"address":account.address,"balance":format_ether(balance),"nonce":nonce,"chainId":account.chain_id,"ethereum":app.wallet.as_ref().unwrap().data.ethereum}),
    )
}
async fn prepare(app: &mut App, to: Address, amount: &str, replace: bool) -> Result<Value> {
    ensure!(!to.is_zero(), "Enter a nonzero recipient");
    let account = current(app).await?;
    ensure!(!account.address.is_zero(), "Wait for wallet deployment");
    check_code(app, account.address).await?;
    let previous = app.wallet.as_ref().unwrap().data.prepared.clone();
    if let Some(previous) = previous.as_ref() {
        ensure!(
            previous.chain_id == account.chain_id && previous.genesis == account.genesis,
            "Return to the network of the signed transfer and refresh its receipt first"
        );
        let count = quantity(
            &rpc(
                app,
                "eth_getTransactionCount",
                json!([account.address, "latest"]),
            )
            .await?,
        )?;
        ensure!(
            count > U256::from(previous.nonce)
                || (replace
                    && count == U256::from(previous.nonce)
                    && to == previous.to
                    && parse_ether(amount)? == parse_ether(&previous.amount)?),
            "A signed transfer is outstanding. Submit it or wait for its receipt before preparing another."
        );
    }
    let value =
        parse_ether(amount).context("Enter an ETH amount with at most 18 decimal places")?;
    ensure!(value > U256::ZERO, "Amount must be greater than zero");
    let nonce: u64 = quantity(
        &rpc(
            app,
            "eth_getTransactionCount",
            json!([account.address, "latest"]),
        )
        .await?,
    )?
    .try_into()?;
    let block = rpc(app, "eth_getBlockByNumber", json!(["latest", false])).await?;
    let base_fee = quantity(&block["baseFeePerGas"])?;
    let mut tip = quantity(&rpc(app, "eth_maxPriorityFeePerGas", json!([])).await?)?;
    let old = if replace {
        Some(TxEip8141::decode_2718_exact(&hex::decode(
            &previous.as_ref().context("No transfer to replace")?.raw,
        )?)?)
    } else {
        None
    };
    let bump = |value: U256| {
        value
            .checked_mul(U256::from(1125))
            .and_then(|v| (v / U256::from(1000)).checked_add(U256::ONE))
            .context("Fee overflow")
    };
    if let Some(old) = old.as_ref() {
        ensure!(
            old.nonce == nonce,
            "The previous transfer has been mined. Refresh the wallet"
        );
        tip = tip.max(bump(old.fees.max_priority_fee_per_gas)?);
    }
    let proof_frame = app.wallet.as_ref().unwrap().proof_frame()?;
    let recipient_code = rpc(app, "eth_getCode", json!([to, "latest"])).await?;
    ensure!(
        recipient_code == "0x",
        "This first version sends ETH to addresses without code"
    );
    // A fresh recipient may require state gas. Reserve it separately from execution.
    let mut tx = TxEip8141 {
        chain_id: account.chain_id,
        nonce,
        sender: account.address,
        nonce_keys: Some(vec![]),
        frames: vec![
            proof_frame,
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
                target: to.into(),
                limits: FrameLimits {
                    execution: 30_000,
                    state: 500_000,
                },
                value,
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    let mut max_fee = base_fee
        .checked_mul(U256::from(2))
        .and_then(|fee| fee.checked_add(tip))
        .context("Fee overflow")?
        .checked_mul(U256::from(tx.gas_limit()))
        .context("Fee overflow")?;
    if let Some(old) = old {
        max_fee = max_fee.max(bump(old.fees.max_fee)?);
    }
    tx.fees = TransactionFees {
        max_priority_fee_per_gas: tip,
        max_fee,
    };
    ensure!(
        quantity(&rpc(app, "eth_getBalance", json!([account.address, "latest"])).await?)?
            >= value.checked_add(max_fee).context("Amount overflow")?,
        "Fund the wallet with enough ETH for the amount and maximum fee"
    );
    let path = app.path.clone();
    let w = app.wallet.as_mut().unwrap();
    ensure!(
        w.data.ethereum || w.data.used < wallet::SIGNING_BUDGET,
        "Signing budget exhausted. Move to a new key before reaching the limit."
    );
    // Persist the reservation before signing so crashes and rejected submissions consume budget.
    w.data.used += 1;
    w.save(&path)?;
    w.sign_transaction(&mut tx)?;
    let mut raw = Vec::new();
    tx.eip2718_encode(&mut raw);
    let prepared = Prepared {
        hash: tx.tx_hash(),
        raw: hex::encode_prefixed(raw),
        to,
        amount: format_ether(value),
        max_fee: format_ether(max_fee),
        chain_id: account.chain_id,
        genesis: account.genesis,
        nonce,
        gas: tx.gas_limit(),
    };
    w.data.prepared = Some(prepared.clone());
    w.save(&path)?;
    Ok(serde_json::to_value(prepared)?)
}
async fn send(app: &mut App, hash: &str) -> Result<Value> {
    let hash: B256 = hash.parse()?;
    let account = current(app).await?;
    check_code(app, account.address).await?;
    let prepared = app
        .wallet
        .as_ref()
        .unwrap()
        .data
        .prepared
        .as_ref()
        .context("Review a transfer first")?;
    ensure!(
        prepared.hash == hash
            && prepared.chain_id == account.chain_id
            && prepared.genesis == account.genesis,
        "The reviewed transfer belongs to a different network"
    );
    if !rpc(app, "eth_getTransactionReceipt", json!([hash]))
        .await?
        .is_null()
    {
        return receipt(app, &hash.to_string()).await;
    }
    let returned = rpc(app, "eth_sendRawTransaction", json!([prepared.raw])).await?;
    ensure!(
        returned
            .as_str()
            .context("Missing transaction hash")?
            .parse::<B256>()?
            == hash,
        "RPC returned an unexpected transaction hash"
    );
    Ok(json!({"hash":hash,"pending":true}))
}
async fn receipt(app: &App, hash: &str) -> Result<Value> {
    let hash: B256 = hash.parse()?;
    let receipt = rpc(app, "eth_getTransactionReceipt", json!([hash])).await?;
    Ok(json!({"hash":hash,"pending":receipt.is_null(),"receipt":receipt}))
}

#[cfg(test)]
mod tests;
