"use strict";
const $ = (id) => document.getElementById(id);
const text = (id, value) => { $(id).textContent = value; };
const show = (id, visible) => { $(id).hidden = !visible; };
const eth = (amount) => amount.replace(/(\.\d*?)0+$/, "$1").replace(/\.$/, "");
const testing = location.pathname === "/test";
let state, address, reviewed, connected = false, busy = false, importing = true;

const preference = matchMedia("(prefers-color-scheme: dark)");
function theme(choice) {
  document.documentElement.dataset.theme = choice === "system" ? (preference.matches ? "dark" : "light") : choice;
  for (const button of $("theme").children) button.setAttribute("aria-pressed", button.dataset.theme === choice);
}
function syncTheme() {
  let choice;
  try { choice = localStorage.getItem("theme"); } catch {}
  theme(["light", "dark"].includes(choice) ? choice : "system");
}
for (const button of $("theme").children) button.onclick = () => {
  theme(button.dataset.theme);
  try { localStorage.setItem("theme", button.dataset.theme); } catch {}
};
preference.onchange = syncTheme;
syncTheme();

function message(value = "", error = false) {
  text("message", value);
  show("message", !!value);
  $("message").classList.toggle("error", error);
  if (value && $("message").getBoundingClientRect().bottom < 0) $("message").scrollIntoView();
}

function api(action, fields = {}) {
  if (testing) return testAction(action, fields);
  return post("/api/action", { action, ...fields });
}
async function post(path, fields, signal) {
  const response = await fetch(path, {
    signal,
    method: "POST",
    headers: { "Content-Type": "application/json", "X-Framer-Request": "1" },
    body: JSON.stringify(fields),
  });
  if (response.status === 413) throw Error("The frame list and calldata exceed the 256 KiB request limit.");
  if (!response.headers.get("Content-Type")?.includes("application/json")) throw Error("Check each address and gas limit.");
  const data = await response.json();
  if (!response.ok) throw Error(data.error || "Request failed");
  return data;
}

function on(id, task) {
  const el = $(id);
  el.addEventListener(el.tagName === "FORM" ? "submit" : "click", async (e) => {
    e.preventDefault();
    if (busy) return;
    message();
    busy = true;
    document.body.classList.add("busy");
    const button = e.submitter || el;
    button.setAttribute("aria-busy", "true");
    try {
      await task();
    } catch (err) {
      message(err.message, true);
    } finally {
      button.removeAttribute("aria-busy");
      document.body.classList.remove("busy");
      busy = false;
    }
  });
}

function section(id) {
  for (const name of ["setup", "compose", "review", "receipt"]) show(name, name === id);
  if (testing) $("testSigner").disabled = $("testFailure").disabled = id !== "compose";
  if (id === "compose") { prefix(); updateBuilder(); }
}

const short = (v) => v ? v.slice(0, 8) + "…" + v.slice(-6) : "";
const editors = () => [...$("actions").children];
const field = (el, name) => el.querySelector('[name="' + name + '"]');
const label = (el, selector, value) => { el.querySelector(selector).textContent = value; };
const number = (value) => Number(value).toLocaleString();
function toWei(value) {
  const [whole, fraction = ""] = value.split(".");
  return BigInt(whole + fraction.padEnd(18, "0"));
}
function fromWei(value) {
  const digits = value.toString().padStart(19, "0");
  return eth(digits.slice(0, -18) + "." + digits.slice(-18));
}

function heading(el, i, frame, subtitle) {
  const { mode, to, amount, data } = frame;
  const call = data != null;
  const title = { Proof: "Signature proof", Verify: "Account approval", Default: "Entry point call", Sender: call ? "Contract call" : "ETH transfer" };
  const icon = { Proof: "key", Verify: "shield", Default: "call", Sender: call ? "call" : "sendIcon" };
  el.dataset.mode = mode;
  el.querySelector(".node use").setAttribute("href", "#" + icon[mode]);
  const link = subtitle == null && frame.atomic ? " · Linked to #" + (i + 1) : "";
  label(el, ".mode", "#" + i + " · " + mode + link);
  label(el, "strong", frame.label || title[mode]);
  if(mode==="Verify" && to===state.templates.expiry?.to)label(el,"strong","Expiry check");
  label(el, ".sub", subtitle ?? [amount ? eth(amount) + " ETH" : "", short(to)].filter(Boolean).join(" → "));
  el.classList.toggle("linked", frame.atomic);
}

function frameOutcomes(frames, receipts) {
  const statuses = { "0x0": "Failed", "0x1": "Succeeded", "0x2": "Skipped" };
  const outcomes = frames.map((_, i) => statuses[receipts[i]?.status] || "Unknown");
  for (let i = 0; i < outcomes.length; i++) {
    if (outcomes[i] !== "Failed") continue;
    for (let j = i - 1; frames[j]?.atomic; j--) outcomes[j] = "Rolled back";
  }
  return outcomes;
}

function timeline(id, frames, sender, receipts) {
  const list = $(id);
  const outcomes = receipts && frameOutcomes(frames, receipts);
  list.replaceChildren();
  let start = 0;
  frames.forEach((f, i) => {
    const el = $("frame").content.firstElementChild.cloneNode(true);
    const proof = f.mode === "Proof";
    const verify = f.mode === "Verify";
    const expiry=verify && f.to===state.templates.expiry?.to;
    const signer = f.to === state.templates.ethereum.to ? "secp256k1" : "leanSPHINCS";
    heading(el, i, f, proof ? signer + " · " + number(f.bytes) + " bytes" :
      verify ? expiry ? "Transaction deadline" : "Execution and payment" : eth(f.amount) + " ETH" + (f.data ? " · " + number(f.bytes) + " bytes" : ""));
    if (!proof && !verify) {
      const target = document.createElement("code");
      target.textContent = f.to;
      el.querySelector(".caption").append(target);
      el.open = f.data != null;
    }
    const dl = document.createElement("dl");
    function row(name, value) {
      const pair = document.createElement("div");
      for (const [tag, txt] of [["dt", name], ["dd", value]]) {
        const item = document.createElement(tag);
        item.textContent = txt;
        pair.append(item);
      }
      dl.append(pair);
    }
    if (proof || verify) row("Target", f.to || sender || "Wallet address");
    if (proof) row("Signature", number(f.witness) + " bytes");
    else row("Caller", f.mode === "Sender" ? sender : state.templates.entryPoint);
    row("Flags", "0x" + f.flags.toString(16));
    row("Execution gas", number(f.execution));
    row("State gas", number(f.state));
    if (f.data != null) row("Calldata", f.data);
    if(f.data?.length===138 && /^0x(a9059cbb|095ea7b3)/.test(f.data)) {
      row("Decoded selector",f.data.slice(2,10)==="a9059cbb"?"transfer(address,uint256)":"approve(address,uint256)");
      row("Recipient / spender","0x"+f.data.slice(34,74));
      row("Token base units",BigInt("0x"+f.data.slice(74)).toString());
    }
    el.querySelector(".body").append(dl);
    if (receipts) {
      const r = receipts[i];
      const status = outcomes[i];
      label(el, ".status", status);
      el.dataset.result = status;
      if (r?.executionGasUsed != null) row("Execution used", number(r.executionGasUsed));
      if (r?.stateGasUsed != null) row("State used", number(r.stateGasUsed));
    }
    if (!f.atomic) {
      if (i > start) label(list.children[start], ".mode", "#" + start + " · " + frames[start].mode + " · Atomic through #" + i);
      start = i + 1;
    }
    list.append(el);
  });
}

function readAction(el) {
  const val = name => field(el, name).value.trim();
  const entryPoint = val("kind") === "default";
  const token = ["token","approve"].includes(val("kind"));
  return {
    to: val("to"), amount: entryPoint || token ? "0" : val("amount"), entryPoint,
    data: token ? tokenCalldata(el) : val("kind") === "transfer" ? null : val("data") || "0x",
    execution: Number(val("execution")), state: Number(val("state")),
    atomic: !!el.nextElementSibling && field(el, "atomic").checked,
  };
}

function updateBuilder() {
  if (!$("actions").firstChild) return addFrame();
  const items = editors();
  const count = items.length + 2;
  const reserved = $("expiry").value ? 1 : 0;
  const full = count + reserved >= state.templates.max;
  text("count", count + reserved + " frames");
  show("batch", count > 3);
  $("add").disabled = full;
  let links = 0, wei = 0n, valid = true;
  items.forEach((el, index) => {
    const f = readAction(el);
    const call = f.data != null;
    const token = ["token","approve"].includes(field(el,"kind").value);
    heading(el, index + 2 + reserved, { ...f, mode: f.entryPoint ? "Default" : "Sender" });
    label(el, ".kindHelp", f.entryPoint ? "The protocol entry point calls the contract with zero ETH." :
      call ? "Your wallet calls the contract. Use 0x for empty calldata." : "Use an address without contract code.");
    label(el, ".targetLabel", call ? "Contract address" : "Recipient address");
    const amount = field(el, "amount");
    amount.disabled = amount.closest("label").hidden = f.entryPoint || token;
    el.querySelector(".tokenFields").hidden = !token;
    for (const name of ["tokenTo","tokenAmount","decimals"]) field(el,name).disabled = !token;
    const data = field(el, "data");
    data.closest("label").hidden = !call || token;
    data.setCustomValidity(!token && call && !/^0x([a-fA-F0-9]{2})*$/.test(f.data) ? "Enter 0x followed by complete hex bytes." : "");
    field(el,"tokenAmount").setCustomValidity(token && !f.data ? "Enter a valid token recipient, amount and decimals." : "");
    const dep=field(el,"dependency"), chosen=dep.value;
    dep.replaceChildren(new Option("No dependency",""));
    items.slice(0,index).forEach((_,i)=>dep.add(new Option("Frame #"+(i+2+reserved),String(i+2+reserved))));
    dep.value=chosen;
    if(chosen && items.slice(Number(chosen)-2-reserved,index).some(row=>!field(row,"atomic").checked))dep.value="";
    el.querySelector(".up").disabled = !index;
    el.querySelector(".down").disabled = !el.nextElementSibling;
    el.querySelector(".remove").disabled = count === 3;
    el.querySelector(".duplicate").disabled = full;
    el.querySelector(".link").hidden = !el.nextElementSibling;
    if (f.atomic) links++;
    if (/^[0-9]+(\.[0-9]{0,18})?$/.test(f.amount || "0")) wei += toWei(f.amount);
    else valid = false;
  });
  text("total", valid ? fromWei(wei) + " ETH" : "—");
  if (testing) {
    const outcome = $("testFailure");
    const previous = outcome.value;
    outcome.replaceChildren(new Option("All frames succeed", ""));
    items.forEach((el, i) => outcome.add(new Option("Fail #" + (i + 2 + reserved) + " · " + el.querySelector("strong").textContent, i + 2 + reserved)));
    if (previous && Number(previous) < count + reserved && Number(previous)>=2+reserved) outcome.value = previous;
  }
  $("atomic").indeterminate = links > 0 && links < items.length - 1;
  $("atomic").checked = links === items.length - 1;
  text("batchHelp", $("atomic").indeterminate ? "Linked frames roll back together. Separate groups run independently." :
    links ? "If one action fails, all actions roll back. Gas fees still apply." :
    "Each action runs independently, even if an earlier action fails.");
}

function addFrame(source, sample) {
  const el = $("frame").content.firstElementChild.cloneNode(true);
  el.querySelector(".body").append($("editor").content.cloneNode(true));
  if (source) {
    for (const input of el.querySelectorAll("[name]")) input.value = field(source, input.name).value;
    field(el, "atomic").checked = field(source, "atomic").checked;
    source.after(el);
  } else {
    const last = $("actions").lastElementChild;
    if (last) field(last, "atomic").checked = $("atomic").checked;
    $("actions").append(el);
  }
  if (!el.nextElementSibling && source) field(source, "atomic").checked = $("atomic").checked;
  for (const item of editors()) item.open = item === el;
  field(el, "kind").onchange = () => {
    const transfer = field(el, "kind").value === "transfer";
    const gas = field(el, "execution");
    if (["30000", "150000"].includes(gas.value)) gas.value = transfer ? "30000" : "150000";
    if (!transfer && !field(el, "amount").value) field(el, "amount").value = "0";
    updateBuilder();
  };
  el.querySelector(".duplicate").onclick = () => addFrame(el);
  field(el,"dependency").onchange=()=>{
    const value=field(el,"dependency").value;
    if(value)for(let i=Number(value)-2-($("expiry").value?1:0);i<editors().indexOf(el);i++)field(editors()[i],"atomic").checked=true;
    updateBuilder();
  };
  // Batch boundaries stay in place when swapping the actions on either side.
  function swap(first, second) {
    const a = field(first, "atomic"), b = field(second, "atomic");
    [a.checked, b.checked] = [b.checked, a.checked];
    first.before(second);
    editors().forEach(row=>field(row,"dependency").value="");
    updateBuilder();
  }
  el.querySelector(".up").onclick = () => swap(el.previousElementSibling, el);
  el.querySelector(".down").onclick = () => swap(el, el.nextElementSibling);
  el.querySelector(".remove").onclick = () => {
    if (el.previousElementSibling && el.nextElementSibling && !field(el, "atomic").checked)
      field(el.previousElementSibling, "atomic").checked = false;
    const next = el.nextElementSibling || el.previousElementSibling;
    el.remove();
    next.open = true;
    updateBuilder();
  };
  updateBuilder();
  if (sample) {
    for (const [name, value] of Object.entries(sample)) field(el, name).value = value;
    field(el, "kind").onchange();
    el.open = false;
  } else if (el.previousElementSibling) el.querySelector("summary").focus();
  return el;
}
$("actions").oninput = updateBuilder;
$("compose").addEventListener("invalid", event => {
  for (let el = event.target; el; el = el.parentElement) if (el.tagName === "DETAILS") el.open = true;
}, true);
$("atomic").onchange = () => {
  for (const el of editors()) field(el, "atomic").checked = $("atomic").checked;
  updateBuilder();
};
on("add", () => addFrame());

function prefix() {
  const kind = testing || state.unlocked ? (state.ethereum ? "ethereum" : "pq") : $("draftSigner").value;
  const frames=[state.templates[kind]];
  if($("expiry").value)frames.push({...state.templates.expiry,data:"0x"+BigInt(expiryTimestamp()).toString(16).padStart(16,"0")});
  frames.push(state.templates.verify);
  timeline("prefix", frames, address);
}
$("draftSigner").onchange = prefix;
function clearCredentials() {
  $("password").value = $("privateKey").value = "";
  for (const button of document.querySelectorAll('.reveal[aria-pressed="true"]')) button.click();
}
function explore() {
  clearCredentials();
  show("vault", false);
  show("workspace", true);
  show("offline", true);
  for (const id of ["walletBalance", "details", "refresh", "preview", "hint"]) show(id, false);
  text("exitDraft", state.exists ? "Unlock wallet" : "Set up wallet");
  $("draftSigner").value = importing ? "ethereum" : "pq";
  prefix();
  section("compose");
}
on("explore", explore);
on("exitDraft", () => {
  method($("draftSigner").value === "ethereum");
  render(state);
});

function method(useKey) {
  importing = useKey;
  $("import").setAttribute("aria-pressed", importing);
  $("create").setAttribute("aria-pressed", !importing);
  $("privateKey").value = "";
  $("privateKey").required = importing && !state.exists;
  show("keyField", $("privateKey").required);
  show("pqHelp", !state.exists && !importing);
  text("submitLabel", state.exists ? "Unlock wallet" : importing ? "Import wallet" : "Create wallet");
}
on("import", () => method(true));
on("create", () => method(false));
for (const button of document.querySelectorAll(".reveal")) {
  button.onclick = () => {
    const field = button.previousElementSibling;
    const reveal = field.type === "password";
    field.type = reveal ? "text" : "password";
    button.setAttribute("aria-pressed", reveal);
    button.setAttribute("aria-label", (reveal ? "Hide " : "Show ") + (field.id === "password" ? "password" : "private key"));
  };
}

function render(data) {
  state = data;
  show("vault", !state.unlocked);
  for (const id of ["workspace", "lock", "backup"]) show(id, state.unlocked);
  if (!state.unlocked) {
    show("methods", !state.exists);
    method(importing);
    if (state.exists) {
      text("vaultTitle", "Unlock your wallet");
      text("intro", "Enter your password to open the vault on this device.");
      $("password").autocomplete = "current-password";
      $("password").minLength = 1;
      $("password").placeholder = "Enter vault password";
    }
    return;
  }
  show("offline", false);
  for (const id of ["walletBalance", "details", "refresh", "preview", "hint"]) show(id, true);
  text("signer", state.ethereum ? "Ethereum · secp256k1" : "leanSPHINCS");
  show("usage", !state.ethereum);
  text("used", state.used.toLocaleString() + " / " + state.budget.toLocaleString());
  show("pkDetails", !state.ethereum);
  text("publicKey", state.publicKey || "");
  show("migratePq",state.ethereum);
  $("migratePq").disabled=!connected || !!state.prepared;
  text("migratePq",state.migration && !state.migration.confirmed ? "Continue PQ migration" : "Migrate to PQ");
  show("migrationStatus",!!state.migration?.confirmed);
  text("migrationStatus",state.migration?.confirmed ? "PQ delegation active at this address. Protocol ECDSA authentication is disabled." : "");
  $("rpc").value = state.rpc;
}
async function load() {
  const response = await fetch("/api/status");
  if (!response.ok) throw Error("Unable to read the local vault status.");
  render(await response.json());
}

function account(value) {
  address = value;
  $("address").disabled = !address;
  $("address").title = address ? "Copy " + address : "";
  text("addressText", short(address) || "No address");
  prefix();
}

async function connect() {
  const rpc = $("rpc").value;
  connected = false;
  $("dot").classList.add("off");
  text("network", "Disconnected");
  text("refreshLabel", "RPC settings");
  $("preview").disabled = true;
  account(state.address);
  text("balance", "—");
  text("nonce", "—");
  text("hint", "Connect to a Hegota devnet 1 RPC to continue.");
  section("compose");
  $("settings").open = true;
  const n = await api("connect", { rpc });
  connected = true;
  text("refreshLabel", "Refresh");
  $("settings").open = false;
  $("dot").classList.remove("off");
  text("network", "Chain " + n.chainId);
  $("deployer").replaceChildren(...n.deployers.map(a => new Option(a, a)));
  if (!n.deployers.length) $("deployer").add(new Option("No unlocked accounts", ""));
  $("deploy").disabled = !n.deployers.length;
  await refresh();
}

async function refresh(acknowledged = false) {
  $("preview").disabled = true;
  reviewed = null;
  section("compose");
  text("balance", "—");
  text("nonce", "—");
  text("hint", "Refresh your account before sending.");
  account(state.address);
  let a;
  try {
    a = await api("refresh");
  } catch (err) {
    if (!state.ethereum && err.message.includes("Deploy or attach")) {
      section("setup");
      show("deployment", true);
      text("setupText", "Choose a funded RPC account to pay the deployment fee.");
      return;
    }
    $("settings").open = true;
    throw err;
  }
  if (a.pendingDeployment) {
    section("setup");
    show("deployment", false);
    text("setupText", "Deployment submitted. Refresh after mining. " + a.pendingDeployment);
    return;
  }
  await load();
  account(a.address);
  text("balance", eth(a.balance));
  text("nonce", BigInt(a.nonce).toString());
  if (a.settled && !a.settled.pending && !acknowledged) return receipt(a.settled);
  if (a.settled?.pending) message("The nonce was used, but no matching receipt was found. Check the account before retrying.", true);
  if (state.prepared) {
    if (state.prepared.chainId !== a.chainId || state.prepared.genesis !== a.genesis) {
      text("hint", "Reconnect to the original network for the signed transaction on chain " + state.prepared.chainId + ".");
      $("settings").open = true;
      return;
    }
    return review(state.prepared, true);
  }
  text("hint", "Review the maximum fee before signing.");
  $("preview").disabled = false;
}

function review(p, signed = false) {
  reviewed = p;
  if(p.migration)p.frames[3].label="Install PQ key";
  section("review");
  show("signed", signed);
  show("unsigned", !signed);
  text("reviewTitle", signed ? "Signed transaction" : p.replaces ? "Review fee update" : "Review transaction");
  timeline("reviewFrames", p.frames, p.sender);
  text("reviewAmount", eth(p.amount) + " ETH");
  text("reviewGas", number(p.gas));
  text("reviewSize",p.encodedBytes == null ? "—" : number(p.encodedBytes)+" bytes");
  text("reviewProof",p.proofBytes == null ? "—" : number(p.proofBytes)+" bytes");
  show("reviewExpiryRow",!!p.expiry);
  if(p.expiry)text("reviewExpiry",new Date(p.expiry*1000).toLocaleString());
  show("simulate",!signed);
  show("simulation",false);
  text("reviewFee", eth(p.maxFee) + " ETH");
  text("reviewNonce", p.nonce);
  text("reviewChain", "Chain " + p.chainId);
  text("reviewHash", signed ? p.hash : "");
  text("edit", p.replaces ? "Keep original" : "Edit frames");
  text("sign", p.replaces ? "Sign replacement" : "Sign transaction");
  text("reviewHelp", signed ? "Saved on this device. Resending uses the same signed bytes." :
    p.replaces ? "The original can still be mined first. The replacement keeps the same frames and nonce." :
    p.frames.some(f => f.data != null) ? "Check each contract and its calldata. Framer does not simulate these calls." :
    "Signing saves this transaction locally. Sending is a separate step.");
  show("migrationReview",!!p.migration);
  $("sign").disabled=false;
  if(p.migration) {
    text("reviewTitle",signed ? "Signed PQ migration" : p.replaces ? "Review migration fee update" : "Migrate to leanSPHINCS");
    text("reviewHelp",signed ? "Send this migration, then refresh to verify the installed delegation and PQ key." :
      "Both keys sign the same transaction. Download the new encrypted backup before signing. Backups from before preparation do not contain the PQ key.");
    text("migrationAddress",p.sender);
    text("migrationKey",state.migration?.publicKey || "");
    show("migrationActions",!signed);
    $("migrationConfirm").checked=false;
    $("sign").disabled=!signed;
    text("sign",p.replaces ? "Sign migration replacement" : "Sign migration");
    text("edit",p.replaces ? "Keep original" : "Back to wallet");
  }
  if (testing) {
    text("reviewChain", "Test mode");
    text("sign", p.replaces ? "Simulate replacement" : "Simulate signature");
    if (signed) text("reviewTitle", "Simulated signature");
    text("reviewHelp", signed ? "Simulate sending, then check the receipt to apply the test result." :
      $("testFailure").selectedOptions[0].text + ". The test deducts the maximum fee from the simulated balance.");
  }
  $("reviewTitle").scrollIntoView({ block: "nearest" });
}

function receipt(result) {
  if(result.migration)result.frames[3].label="Install PQ key";
  section("receipt");
  const frames = result.receipt.frameReceipts || [];
  const success = frames.length === result.frames.length && frames.every(f => f.status === "0x1");
  text("outcome", testing ? (success ? "Test succeeded" : "Test frame failed") :
    result.migration ? result.migrationConfirmed ? "PQ migration confirmed" : "Check migration results" :
    success ? "Transaction confirmed" : "Check frame results");
  text("receiptHash", result.hash);
  $("debugReceipt").onclick = () => openDebugger(result);
  timeline("frames", result.frames, result.sender, frames);
  text("rawReceipt", JSON.stringify(result.receipt, null, 2));
  $("actions").replaceChildren();
  $("atomic").checked = true;
  $("expiry").value="";
  recordReceipt(result);
  $("outcome").scrollIntoView({ block: "nearest" });
}

on("vaultForm", async () => {
  const password = $("password").value;
  const privateKey = $("privateKey").value.trim();
  clearCredentials();
  render(await api(state.exists ? "unlock" : importing ? "import" : "create", { password, privateKey }));
  await connect();
});
on("lock", async () => { await api("lock"); location.reload(); });
on("connectForm", connect);
on("refresh", () => {
  if (testing) return location.reload();
  if (connected) return refresh();
  $("settings").open = true;
  $("rpc").focus();
});
async function copy(value, label) {
  await navigator.clipboard.writeText(value);
  message(label + " copied.");
}
on("address", () => copy(address, "Wallet address"));
on("initcode", async () => copy((await api("initcode")).initcode, "Deployment bytecode"));
on("deploy", async () => {
  await api("deploy", { address: $("deployer").value });
  await refresh();
});
on("attachForm", async () => {
  await api("attach", { address: $("attachAddress").value.trim() });
  await refresh();
});
on("compose", async () => {
  if ((!testing && !state.unlocked) || $("preview").disabled) return;
  review(await api("preview", { frames: editors().map(readAction), expiry: expiryTimestamp() }));
});
on("edit", () => reviewed.replaces ? review(state.prepared, true) : section("compose"));
on("sign", async () => {
  if (!testing) message("Signing transaction…");
  const p = await api(reviewed.migration ? "migration_sign" : "sign", { hash: reviewed.hash,confirm:$("migrationConfirm").checked });
  message();
  review(p, true);
  if (!testing) await load();
});
on("migratePq",async()=>{
  const p=await api("migration_prepare");
  await load();
  review(p);
});
$("migrationConfirm").onchange=()=>{
  if(reviewed?.migration)$("sign").disabled=!$("migrationConfirm").checked || !state.migration?.backedUp;
};
on("migrationBackup",async()=>{
  const {vault}=await api("migration_backup");
  const link=document.createElement("a");
  link.href=URL.createObjectURL(new Blob([vault],{type:"application/json"}));
  link.download="framer-pq-migration-vault.json";link.click();
  setTimeout(()=>URL.revokeObjectURL(link.href),1000);
  state.migration.backedUp=true;
  $("migrationConfirm").onchange();
  message("PQ backup downloaded. Keep it with your vault password.");
});
on("send", async () => {
  const result = await api("send", { hash: reviewed.hash });
  if (result.pending) message(testing ? "Simulated transaction pending. Select Check receipt for the result." : "Transaction submitted. Check the receipt after mining.");
  else {if(result.migration)await load();receipt(result);}
});
on("check", async () => {
  const result = await api("receipt", { hash: reviewed.hash });
  if (result.pending) message("No receipt yet. Check again after mining.");
  else {if(result.migration)await load();receipt(result);}
});
on("bump", async () => review(await api("bump", { hash: reviewed.hash })));
on("done", () => testing ? sampleBatch() : refresh(true));
on("backup", async () => {
  const { vault } = await api("backup");
  const link = document.createElement("a");
  link.href = URL.createObjectURL(new Blob([vault], { type: "application/json" }));
  link.download = "framer-vault.json";
  link.click();
  setTimeout(() => URL.revokeObjectURL(link.href), 1000);
  message("Encrypted backup downloaded. Store the password separately.");
});
function sampleBatch() {
  addFrame(null, { to: "0x" + "11".repeat(20), amount: "0.25" });
  addFrame(null, { kind: "call", to: "0x" + "22".repeat(20), amount: "0.1", data: "0x12345678" });
  addFrame(null, { kind: "default", to: "0x" + "33".repeat(20), data: "0xabcdef01" });
  section("compose");
  window.scrollTo(0, 0);
}

async function startTest() {
  const response = await fetch("/test/frames");
  if (!response.ok) throw Error("Unable to load test frames.");
  state = { templates: await response.json(), nonce: 7, balance: toWei("10") };
  document.title = "Framer · Test mode";
  for (const id of ["testLink", "details", "offline", "hint"]) show(id, false);
  for (const id of ["testControls", "workspace", "testBanner"]) show(id, true);
  text("network", "Test mode");
  text("refreshLabel", "Reset test");
  text("balanceLabel", "Simulated balance");
  text("balance", fromWei(state.balance));
  text("send", "Simulate send");
  text("done", "New test transaction");
  $("preview").disabled = false;
  $("testSigner").onchange = () => {
    state.ethereum = $("testSigner").value === "ethereum";
    account("0x" + (state.ethereum ? "44" : "55").repeat(20));
    $("address").disabled = true;
    $("address").title = "Sample address";
  };
  $("testSigner").onchange();
  sampleBatch();
}

// The only request in this flow builds an unsigned preview using placeholder proof bytes.
async function testAction(action, fields) {
  const p = state.prepared;
  if (action === "preview" || action === "bump") {
    const price = action === "bump" ? Math.ceil(p.price * 1.125) : 3_000_000_000;
    const frames = fields.frames || p.inputs;
    const preview = await post("/test/frames", { frames, price, sender: address, ethereum: state.ethereum, nonce: state.nonce, expiry: fields.expiry ?? p?.expiry });
    if (toWei(preview.amount) + toWei(preview.maxFee) > state.balance)
      throw Error("Insufficient simulated balance for all frames and the maximum fee.");
    return { ...preview, inputs: frames, price, replaces: p?.hash };
  }
  if (action === "sign") {
    state.prepared = { ...reviewed, replaces: null, pending: false };
    return state.prepared;
  }
  if (action === "send") {
    p.pending = true;
    return p;
  }
  if (action !== "receipt") throw Error("This action is unavailable in test mode.");
  if (!p?.pending) throw Error("Simulate sending the transaction first.");
  const failure = Number($("testFailure").value || -1);
  let first = failure, last = failure;
  while (p.frames[first - 1]?.atomic) first--;
  while (p.frames[last]?.atomic) last++;
  const frameReceipts = p.frames.map((f, i) => {
    if (i < first || i > last) state.balance -= toWei(f.amount);
    return { status: i === failure ? "0x0" : i > failure && i <= last ? "0x2" : "0x1" };
  });
  state.balance -= toWei(p.maxFee);
  text("balance", fromWei(state.balance));
  state.nonce++;
  state.prepared = null;
  return { ...p, pending: false, receipt: { simulated: true, transactionHash: p.hash, frameReceipts } };
}

(testing ? startTest() : load().then(() => {
  if (state.unlocked) return connect();
  if (location.hash === "#builder") explore();
})).catch(err => message(err.message, true));
