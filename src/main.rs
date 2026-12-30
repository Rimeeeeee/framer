mod abi;
mod frames;
mod migration;
mod wallet;
mod workbench;

use alloy_consensus::TxEip8141;
use alloy_eips::eip8141::TransactionFees;
use alloy_primitives::{Address, B256, U256, hex, utils::format_ether};
use anyhow::{Context, Result, bail, ensure};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State},
    http::StatusCode,
    response::{Html, IntoResponse},
    routing::{MethodRouter, get, post},
};
use frames::ActionFrame;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{path::PathBuf, sync::Arc, time::Duration};
use tokio::sync::Mutex;
use wallet::{Account, OpenWallet, Prepared, Vault};

const ORIGIN: &str = "http://127.0.0.1:8141";
struct App {
    wallet: Option<OpenWallet>,
    draft: Option<Draft>,
    path: PathBuf,
    rpc: String,
    client: reqwest::Client,
}
struct Draft {
    tx: TxEip8141,
    calls: Vec<usize>,
    genesis: B256,
    replaces: Option<B256>,
    migration: bool,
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
        draft: None,
        path: data_dir.join("vault.json"),
        rpc: "http://127.0.0.1:8545".into(),
        client: reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .redirect(reqwest::redirect::Policy::none())
            .build()?,
    }));
    let router = Router::new()
        .route("/", get(index))
        .route("/test", get(index))
        .route(
            "/framer.svg",
            asset("image/svg+xml", include_str!("../ui/framer.svg")),
        )
        .route(
            "/favicon.svg",
            asset("image/svg+xml", include_str!("../ui/favicon.svg")),
        )
        .route(
            "/debugger.js",
            asset("text/javascript", include_str!("../ui/debugger.js")),
        )
        .route(
            "/test/frames",
            get(|| async { Json(frames::templates()) }).post(test_preview),
        )
        .route(
            "/wallet.css",
            asset("text/css", include_str!("../ui/wallet.css")),
        )
        .route(
            "/wallet.js",
            asset("text/javascript", include_str!("../ui/wallet.js")),
        )
        .route("/api/status", get(status))
        .route("/api/abi", post(abi::handle))
        .route("/test/abi", post(abi::handle))
        .route("/api/envelope", post(workbench::envelope))
        .route(
            "/workbench.js",
            asset("text/javascript", include_str!("../ui/workbench.js")),
        )
        .route("/api/trace", post(trace))
        .route("/api/action", post(action))
        .layer(DefaultBodyLimit::max(256 * 1024))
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

fn asset(mime: &'static str, body: &'static str) -> MethodRouter<Shared> {
    get(move || async move { ([("content-type", mime)], body) })
}

async fn index() -> Html<&'static str> {
    Html(include_str!("../ui/index.html"))
}

#[derive(Deserialize)]
struct TestPreview {
    frames: Vec<ActionFrame>,
    ethereum: bool,
    nonce: u64,
    price: u64,
    sender: Address,
    #[serde(default)]
    expiry: Option<u64>,
}

// Stateless UI fixture. This handler has no access to the wallet, draft or RPC client.
async fn test_preview(Json(req): Json<TestPreview>) -> ApiResult {
    let (frames, calls) = frames::build(OpenWallet::proof_template(req.ethereum), req.frames)?;
    let mut tx = TxEip8141 {
        chain_id: 31337,
        nonce: req.nonce,
        sender: req.sender,
        nonce_keys: Some(vec![]),
        frames,
        ..Default::default()
    };
    let mut calls = calls;
    if let Some(deadline) = req.expiry {
        workbench::expiry(&mut tx, deadline)?;
        calls.iter_mut().for_each(|i| *i += 1);
    }
    tx.fees.max_fee = U256::from(tx.gas_limit()) * U256::from(req.price);
    tx.validate().map_err(anyhow::Error::from)?;
    Ok(Json(frames::summary(&tx, &calls)?))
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
    let testing = request.uri().path() == "/test";
    let mut response = next.run(request).await;
    let h = response.headers_mut();
    h.insert("content-security-policy", "default-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'; object-src 'none'".parse().unwrap());
    if testing {
        h.append(
            "content-security-policy",
            format!("connect-src {ORIGIN}/test/frames {ORIGIN}/test/abi; form-action 'none'")
                .parse()
                .unwrap(),
        );
    }
    h.insert("cache-control", "no-store".parse().unwrap());
    h.insert("x-content-type-options", "nosniff".parse().unwrap());
    response
}

async fn status(State(state): State<Shared>) -> ApiResult {
    let app = state.lock().await;
    Ok(Json(view(&app)?))
}
fn view(app: &App) -> Result<Value> {
    let prepared = app.wallet.as_ref().and_then(|w| w.data.prepared.as_ref());
    Ok(
        json!({"exists": app.path.exists(), "unlocked": app.wallet.is_some(), "rpc": app.rpc,
        "templates": frames::templates(),
        "ethereum": app.wallet.as_ref().is_some_and(|w| w.data.ethereum),
        "address": app.wallet.as_ref().and_then(|w| w.ethereum_address().ok().flatten()),
        "publicKey": app.wallet.as_ref().filter(|w| !w.data.ethereum).map(|w| hex::encode_prefixed(w.public_key())),
        "used": app.wallet.as_ref().map(|w| w.used()), "budget": wallet::SIGNING_BUDGET,
        "migration":app.wallet.as_ref().and_then(migration::view),
        "accounts": app.wallet.as_ref().map(|w| &w.data.accounts),
        "history": app.wallet.as_ref().map(|w| &w.data.history),
        "prepared": prepared.map(Prepared::review).transpose()?}),
    )
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Action {
    action: String,
    password: Option<String>,
    private_key: Option<String>,
    rpc: Option<String>,
    address: Option<String>,
    frames: Option<Vec<ActionFrame>>,
    hash: Option<String>,
    expiry: Option<u64>,
    confirm: Option<bool>,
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
            view(&app)?
        }
        "lock" => {
            app.draft = None;
            app.wallet = None;
            view(&app)?
        }
        "connect" => {
            let rpc = req.text(&req.rpc, "an RPC URL")?;
            let url = reqwest::Url::parse(rpc)?;
            ensure!(
                matches!(url.scheme(), "http" | "https"),
                "Use an HTTP or HTTPS RPC URL"
            );
            app.draft = None;
            app.rpc = rpc.into();
            network(&app).await?
        }
        "backup" => {
            ensure!(app.wallet.is_some(), "Unlock your wallet");
            json!({"vault":std::fs::read_to_string(&app.path)?})
        }
        "migration_prepare" => migration::prepare(&mut app).await?,
        "migration_backup" => {
            let path = app.path.clone();
            let w = app.wallet.as_mut().context("Unlock your wallet")?;
            let m = w
                .data
                .migration
                .as_mut()
                .context("Prepare migration first")?;
            m.backed_up = true;
            w.save(&path)?;
            json!({"vault":std::fs::read_to_string(&app.path)?})
        }
        "migration_sign" => {
            ensure!(
                req.confirm == Some(true),
                "Confirm the backup and irreversible ECDSA retirement"
            );
            ensure!(
                app.draft.as_ref().is_some_and(|d| d.migration),
                "Review migration first"
            );
            sign(
                &mut app,
                req.text(&req.hash, "the migration hash")?.parse()?,
            )
            .await?
        }
        "initcode" => {
            let wallet = app.wallet.as_ref().context("Unlock your wallet")?;
            ensure!(
                !wallet.data.ethereum,
                "Ethereum EOAs use their existing address directly"
            );
            json!({"initcode":hex::encode_prefixed(wallet::initcode(wallet.public_key()))})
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
        "preview" => {
            prepare(
                &mut app,
                Some(req.frames.context("Add a frame")?),
                req.expiry,
            )
            .await?
        }
        "simulate" => {
            workbench::simulate(&app, req.text(&req.hash, "the draft hash")?.parse()?).await?
        }
        "envelope" => {
            let tx = &app
                .draft
                .as_ref()
                .context("Review the transaction first")?
                .tx;
            json!({"transaction":tx})
        }
        "bump" => {
            let previous = app
                .wallet
                .as_ref()
                .context("Unlock your wallet")?
                .data
                .prepared
                .as_ref()
                .context("Review a transaction first")?;
            ensure!(
                req.text(&req.hash, "the reviewed hash")?.parse::<B256>()? == previous.hash,
                "The reviewed transaction changed"
            );
            preview(&mut app, None).await?
        }
        "sign" => {
            ensure!(
                !app.draft.as_ref().is_some_and(|d| d.migration),
                "Use the migration confirmation to sign"
            );
            sign(&mut app, req.text(&req.hash, "the preview hash")?.parse()?).await?
        }
        "send" => {
            send(
                &mut app,
                req.text(&req.hash, "the reviewed transaction hash")?,
            )
            .await?
        }
        "receipt" => {
            migration::reconcile(&mut app).await?;
            receipt(&app, req.text(&req.hash, "a transaction hash")?).await?
        }
        _ => bail!("Unknown action"),
    };
    Ok(response)
}
#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum TraceKind {
    Calls,
    Steps,
    State,
}

#[derive(Deserialize)]
struct TraceRequest {
    rpc: String,
    hash: B256,
    kind: TraceKind,
}

async fn trace(State(state): State<Shared>, Json(req): Json<TraceRequest>) -> ApiResult {
    if !reqwest::Url::parse(&req.rpc).is_ok_and(|url| matches!(url.scheme(), "http" | "https")) {
        return Err(anyhow::anyhow!("Use an HTTP or HTTPS RPC URL").into());
    }
    let options = match req.kind {
        TraceKind::Calls => json!({"tracer":"callTracer","tracerConfig":{"withLog":true}}),
        TraceKind::Steps => json!({"enableMemory":true,"enableReturnData":true,"limit":1_000_000}),
        TraceKind::State => json!({"tracer":"prestateTracer","tracerConfig":{"diffMode":true}}),
    };
    // Tracing may be slow. Never hold the wallet lock during the request.
    let client = state.lock().await.client.clone();
    let result = request_rpc(
        &client,
        req.rpc.as_str(),
        "debug_traceTransaction",
        json!([req.hash, options]),
    )
    .await?;
    Ok(Json(result))
}

async fn rpc(app: &App, method: &str, params: Value) -> Result<Value> {
    request_rpc(&app.client, &app.rpc, method, params).await
}

async fn request_rpc(
    client: &reqwest::Client,
    url: &str,
    method: &str,
    params: Value,
) -> Result<Value> {
    let mut response = client
        .post(url)
        .json(&json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}))
        .send()
        .await
        .context("Could not reach the RPC")?
        .error_for_status()?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(
            bytes.len() + chunk.len() <= 8 * 1024 * 1024,
            "RPC response exceeds 8 MiB"
        );
        bytes.extend_from_slice(&chunk);
    }
    let mut response: Value = serde_json::from_slice(&bytes)?;
    if let Some(error) = response.get("error") {
        bail!(
            "{method}: {}",
            error["message"]
                .as_str()
                .unwrap_or("RPC rejected the request")
        );
    }
    response
        .get_mut("result")
        .map(Value::take)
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
    if !wallet.data.ethereum && wallet.data.migration.is_some() {
        ensure!(
            wallet.ethereum_address()? == Some(address) && migration::matches(app).await?,
            "The address no longer has this wallet's PQ delegation and key"
        );
        return Ok(());
    }
    if wallet.data.ethereum {
        ensure!(
            wallet.ethereum_address()? == Some(address),
            "The account does not match the imported key"
        );
        ensure!(
            code == "0x",
            "This address already has delegated code. Restore its PQ migration backup if it was migrated with Framer."
        );
        return Ok(());
    }
    let owner = wallet.public_key();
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
        "Finish the outstanding transaction and refresh before attaching another account"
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
    let owner = w.public_key();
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
    migration::reconcile(app).await?;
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
    let consumed = app
        .wallet
        .as_ref()
        .unwrap()
        .data
        .prepared
        .as_ref()
        .filter(|p| {
            p.chain_id == account.chain_id
                && p.genesis == account.genesis
                && quantity(&nonce).is_ok_and(|n| n > U256::from(p.nonce))
        });
    let mut settled = None;
    if let Some(pending) = consumed {
        settled = Some(pending_receipt(app, pending).await?);
        app.draft = None;
        let wallet = app.wallet.as_mut().unwrap();
        let old = wallet.data.prepared.take();
        let history = wallet.data.history.clone();
        if let Some(result) = &settled
            && let Some(entry) = wallet
                .data
                .history
                .iter_mut()
                .find(|entry| entry["hash"] == result["hash"])
        {
            entry["receipt"] = result["receipt"].clone();
        }
        if let Err(error) = wallet.save(&app.path) {
            wallet.data.prepared = old;
            wallet.data.history = history;
            return Err(error);
        }
    }
    Ok(
        json!({"address":account.address,"balance":format_ether(balance),"nonce":nonce,"chainId":account.chain_id,"genesis":account.genesis,"settled":settled}),
    )
}

async fn check_actions(app: &App, tx: &TxEip8141, calls: &[usize]) -> Result<()> {
    let mut targets = std::collections::HashMap::new();
    for (i, frame) in tx.frames.iter().enumerate().skip(2) {
        if frame.mode.is_verify() {
            continue;
        }
        let target = frame.resolved_target(tx.sender);
        let call = calls.contains(&i);
        if let Some(previous) = targets.insert(target, call) {
            ensure!(
                previous == call,
                "Use the same action type for this address in frame {i}"
            );
            continue;
        }
        let code = rpc(app, "eth_getCode", json!([target, "latest"])).await?;
        let code = code.as_str().context("Invalid RPC code response")?;
        if call {
            ensure!(
                !hex::decode(code)?.is_empty(),
                "Frame {i} needs a deployed contract"
            );
        } else {
            ensure!(
                code == "0x",
                "Frame {i} targets contract code. Choose a contract call."
            );
        }
    }
    let balance = quantity(&rpc(app, "eth_getBalance", json!([tx.sender, "latest"])).await?)?;
    ensure!(
        balance
            >= frames::total(tx)?
                .checked_add(tx.fees.max_fee)
                .context("Amount overflow")?,
        "Insufficient balance for all frames and the maximum fee"
    );
    Ok(())
}

async fn preview(app: &mut App, actions: Option<Vec<ActionFrame>>) -> Result<Value> {
    prepare(app, actions, None).await
}
async fn prepare(
    app: &mut App,
    actions: Option<Vec<ActionFrame>>,
    expiry: Option<u64>,
) -> Result<Value> {
    app.draft = None;
    let account = current(app).await?;
    ensure!(!account.address.is_zero(), "Wait for wallet deployment");
    check_code(app, account.address).await?;
    let wallet = app.wallet.as_ref().unwrap();
    let previous = wallet.data.prepared.as_ref();
    let migration = previous.is_some_and(|p| p.migration);
    let (frames, mut calls, old) = if let Some(previous) = previous {
        ensure!(
            previous.chain_id == account.chain_id && previous.genesis == account.genesis,
            "Return to the network of the signed transaction and refresh its receipt first"
        );
        ensure!(
            actions.is_none(),
            "A signed transaction is outstanding. Check its receipt first."
        );
        let mut old = previous.transaction()?;
        ensure!(
            old.sender == account.address && !old.frames.is_empty(),
            "Invalid saved transaction"
        );
        old.frames[0] = wallet.proof_frame()?;
        if migration {
            old.frames[1] = wallet.pq_proof();
        }
        (
            old.frames,
            previous.calls.clone(),
            Some((old.nonce, old.fees)),
        )
    } else {
        let (frames, calls) = frames::build(
            wallet.proof_frame()?,
            actions.context("No transaction to replace")?,
        )?;
        (frames, calls, None)
    };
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
    let bump = |value: U256| {
        value
            .checked_mul(U256::from(1125))
            .and_then(|v| (v / U256::from(1000)).checked_add(U256::ONE))
            .context("Fee overflow")
    };
    if let Some((previous_nonce, fees)) = &old {
        ensure!(
            *previous_nonce == nonce,
            "The previous transaction has been mined. Refresh the wallet"
        );
        tip = tip.max(bump(fees.max_priority_fee_per_gas)?);
    }
    let mut tx = TxEip8141 {
        chain_id: account.chain_id,
        nonce,
        sender: account.address,
        nonce_keys: Some(vec![]),
        frames,
        ..Default::default()
    };
    if old.is_none()
        && let Some(deadline) = expiry
    {
        workbench::expiry(&mut tx, deadline)?;
        calls.iter_mut().for_each(|i| *i += 1);
    }
    let mut max_fee = base_fee
        .checked_mul(U256::from(2))
        .and_then(|fee| fee.checked_add(tip))
        .context("Fee overflow")?
        .checked_mul(U256::from(tx.gas_limit()))
        .context("Fee overflow")?;
    if let Some((_, fees)) = old {
        max_fee = max_fee.max(bump(fees.max_fee)?);
    }
    tx.fees = TransactionFees {
        max_priority_fee_per_gas: tip,
        max_fee,
    };
    tx.validate()?;
    workbench::check_expiry(app, &tx).await?;
    ensure!(
        tx.eip2718_encoded_length() <= 128 * 1024,
        "The encoded transaction exceeds the default 128 KiB pool limit"
    );
    if migration {
        migration::check_balance(app, &tx).await?;
    } else {
        check_actions(app, &tx, &calls).await?;
    }
    let replaces = previous.map(|p| p.hash);
    let mut summary = frames::summary(&tx, &calls)?;
    summary["replaces"] = json!(replaces);
    if migration {
        summary["migration"] = json!(true);
    }
    app.draft = Some(Draft {
        tx,
        calls,
        genesis: account.genesis,
        replaces,
        migration,
    });
    Ok(summary)
}

async fn sign(app: &mut App, hash: B256) -> Result<Value> {
    let draft = app
        .draft
        .as_ref()
        .context("Review your transaction again")?;
    let tx = &draft.tx;
    let account = current(app).await?;
    let w = app.wallet.as_ref().context("Unlock your wallet")?;
    ensure!(
        hash == tx.tx_hash()
            && account.chain_id == tx.chain_id
            && account.genesis == draft.genesis
            && account.address == tx.sender
            && w.data.prepared.as_ref().map(|p| p.hash) == draft.replaces,
        "The transaction or network changed. Review it again."
    );
    check_code(app, tx.sender).await?;
    workbench::check_expiry(app, tx).await?;
    let count =
        quantity(&rpc(app, "eth_getTransactionCount", json!([tx.sender, "latest"])).await?)?;
    ensure!(
        count == U256::from(tx.nonce),
        "Nonce changed. Refresh your wallet."
    );
    if draft.migration {
        migration::check_draft(w, tx)?;
        migration::check_balance(app, tx).await?;
    } else {
        check_actions(app, tx, &draft.calls).await?;
    }
    let Draft {
        mut tx,
        calls,
        migration,
        ..
    } = app.draft.take().unwrap();
    let path = app.path.clone();
    let w = app.wallet.as_mut().unwrap();
    // Persist the reservation before signing so crashes and rejected submissions consume budget.
    w.reserve(migration)?;
    w.save(&path)?;
    if migration {
        w.sign_migration(&mut tx)?;
    } else {
        w.sign_transaction(&mut tx)?;
    }
    ensure!(tx.tx_hash() == hash, "Signed transaction changed");
    let mut raw = Vec::new();
    tx.eip2718_encode(&mut raw);
    let mut replaced = Vec::new();
    if let Some(old) = &w.data.prepared {
        replaced.clone_from(&old.replaced);
        replaced.push(old.hash);
    }
    let prepared = Prepared {
        hash,
        replaced,
        raw: hex::encode_prefixed(raw),
        calls,
        chain_id: account.chain_id,
        genesis: account.genesis,
        nonce: tx.nonce,
        migration,
    };
    let review = prepared.review()?;
    let old = w.data.prepared.replace(prepared);
    let history = w.data.history.clone();
    w.record(review.clone());
    if let Err(error) = w.save(&path) {
        w.data.prepared = old;
        w.data.history = history;
        return Err(error);
    }
    Ok(review)
}
async fn send(app: &mut App, hash: &str) -> Result<Value> {
    migration::reconcile(app).await?;
    let hash: B256 = hash.parse()?;
    let account = current(app).await?;
    let prepared = app
        .wallet
        .as_ref()
        .unwrap()
        .data
        .prepared
        .as_ref()
        .context("Review a transaction first")?;
    ensure!(
        prepared.hash == hash
            && prepared.chain_id == account.chain_id
            && prepared.genesis == account.genesis,
        "The reviewed transaction belongs to a different network"
    );
    let result = pending_receipt(app, prepared).await?;
    if result["pending"] == false {
        return Ok(result);
    }
    check_code(app, account.address).await?;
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
async fn pending_receipt(app: &App, prepared: &Prepared) -> Result<Value> {
    for hash in std::iter::once(&prepared.hash).chain(prepared.replaced.iter().rev()) {
        let receipt = rpc(app, "eth_getTransactionReceipt", json!([hash])).await?;
        if !receipt.is_null() {
            let tx = prepared.transaction()?;
            return Ok(
                json!({"hash":hash,"pending":false,"receipt":receipt, "sender":tx.sender,
                "migration":prepared.migration,"migrationConfirmed":prepared.migration && !app.wallet.as_ref().unwrap().data.ethereum,
                "frames":frames::describe_all(&tx, &prepared.calls)}),
            );
        }
    }
    Ok(json!({"hash":prepared.hash,"pending":true}))
}
async fn receipt(app: &App, hash: &str) -> Result<Value> {
    let p = app
        .wallet
        .as_ref()
        .and_then(|w| w.data.prepared.as_ref())
        .context("No signed transaction")?;
    ensure!(
        p.hash == hash.parse::<B256>()? && identity(app).await? == (p.chain_id, p.genesis),
        "Reconnect to the network of the signed transaction"
    );
    pending_receipt(app, p).await
}

#[cfg(test)]
mod tests;
