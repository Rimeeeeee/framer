"use strict";
const $ = (id) => document.getElementById(id);
const text = (id, value) => { $(id).textContent = value; };
const show = (id, visible) => { $(id).hidden = !visible; };
const eth = (amount) => amount.replace(/(\.\d*?)0+$/, "$1").replace(/\.$/, "");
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

async function api(action, fields = {}) {
  const response = await fetch("/api/action", {
    method: "POST",
    headers: { "Content-Type": "application/json", "X-Framer-Request": "1" },
    body: JSON.stringify({ action, ...fields }),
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
  if (id === "compose") updateBuilder();
}

const short = (v) => v ? v.slice(0, 8) + "…" + v.slice(-6) : "";
const editors = () => [...$("actions").children];
const field = (el, name) => el.querySelector('[name="' + name + '"]');
const label = (el, selector, value) => { el.querySelector(selector).textContent = value; };
const number = (value) => Number(value).toLocaleString();

function heading(el, i, frame, subtitle) {
  const { mode, to, amount, data } = frame;
  const call = data != null;
  const title = { Proof: "Signature proof", Verify: "Account approval", Default: "Entry point call", Sender: call ? "Contract call" : "ETH transfer" };
  const icon = { Proof: "key", Verify: "shield", Default: "call", Sender: call ? "call" : "sendIcon" };
  el.dataset.mode = mode;
  el.querySelector(".node use").setAttribute("href", "#" + icon[mode]);
  const link = subtitle == null && frame.atomic ? " · Linked to #" + (i + 1) : "";
  label(el, ".mode", "#" + i + " · " + mode + link);
  label(el, "strong", title[mode]);
  label(el, ".sub", subtitle ?? [amount ? eth(amount) + " ETH" : "", short(to)].filter(Boolean).join(" → "));
  el.classList.toggle("linked", frame.atomic);
}

function timeline(id, frames, sender, receipts) {
  const list = $(id);
  list.replaceChildren();
  let start = 0;
  frames.forEach((f, i) => {
    const el = $("frame").content.firstElementChild.cloneNode(true);
    const proof = f.mode === "Proof";
    const verify = f.mode === "Verify";
    const signer = f.to === state.templates.ethereum.to ? "secp256k1" : "leanSPHINCS";
    heading(el, i, f, proof ? signer + " · " + number(f.bytes) + " bytes" :
      verify ? "Execution and payment" : eth(f.amount) + " ETH" + (f.data ? " · " + number(f.bytes) + " bytes" : ""));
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
    el.querySelector(".body").append(dl);
    if (receipts) {
      const r = receipts[i];
      const status = { "0x0": "Failed", "0x1": "Succeeded", "0x2": "Skipped" }[r?.status] || "Unknown";
      label(el, ".status", status);
      if (r?.executionGasUsed != null) row("Execution used", number(r.executionGasUsed));
      if (r?.stateGasUsed != null) row("State used", number(r.stateGasUsed));
      if (status === "Failed") {
        for (let j = start; j < i; j++) label(list.children[j], ".status", "Rolled back");
      }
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
  return {
    to: val("to"), amount: entryPoint ? "0" : val("amount"), entryPoint,
    data: val("kind") === "transfer" ? null : val("data") || "0x",
    execution: Number(val("execution")), state: Number(val("state")),
    atomic: !!el.nextElementSibling && field(el, "atomic").checked,
  };
}

function updateBuilder() {
  if (!$("actions").firstChild) return addFrame();
  const items = editors();
  const count = items.length + 2;
  const full = count >= state.templates.max;
  text("count", count + " frames");
  show("batch", count > 3);
  $("add").disabled = full;
  let links = 0, wei = 0n, valid = true;
  items.forEach((el, index) => {
    const f = readAction(el);
    const call = f.data != null;
    heading(el, index + 2, { ...f, mode: f.entryPoint ? "Default" : "Sender" });
    label(el, ".kindHelp", f.entryPoint ? "The protocol entry point calls the contract with zero ETH." :
      call ? "Your wallet calls the contract. Use 0x for empty calldata." : "Use an address without contract code.");
    label(el, ".targetLabel", call ? "Contract address" : "Recipient address");
    const amount = field(el, "amount");
    amount.disabled = amount.closest("label").hidden = f.entryPoint;
    const data = field(el, "data");
    data.closest("label").hidden = !call;
    data.setCustomValidity(call && !/^0x([a-fA-F0-9]{2})*$/.test(f.data) ? "Enter 0x followed by complete hex bytes." : "");
    el.querySelector(".up").disabled = !index;
    el.querySelector(".down").disabled = !el.nextElementSibling;
    el.querySelector(".remove").disabled = count === 3;
    el.querySelector(".duplicate").disabled = full;
    el.querySelector(".link").hidden = !el.nextElementSibling;
    if (f.atomic) links++;
    const [whole, fraction = ""] = f.amount.split(".");
    if (/^[0-9]+(\.[0-9]{0,18})?$/.test(f.amount || "0")) wei += BigInt(whole + fraction.padEnd(18, "0"));
    else valid = false;
  });
  const digits = wei.toString().padStart(19, "0");
  text("total", valid ? eth(digits.slice(0, -18) + "." + digits.slice(-18)) + " ETH" : "—");
  $("atomic").indeterminate = links > 0 && links < items.length - 1;
  $("atomic").checked = links === items.length - 1;
  text("batchHelp", $("atomic").indeterminate ? "Linked frames roll back together. Separate groups run independently." :
    links ? "If one action fails, all actions roll back. Gas fees still apply." :
    "Each action runs independently, even if an earlier action fails.");
}

function addFrame(source) {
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
  // Batch boundaries stay in place when swapping the actions on either side.
  function swap(first, second) {
    const a = field(first, "atomic"), b = field(second, "atomic");
    [a.checked, b.checked] = [b.checked, a.checked];
    first.before(second);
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
  if (el.previousElementSibling) el.querySelector("summary").focus();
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
  const kind = state.unlocked ? (state.ethereum ? "ethereum" : "pq") : $("draftSigner").value;
  timeline("prefix", [state.templates[kind], state.templates.verify], address);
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
  section("review");
  show("signed", signed);
  show("unsigned", !signed);
  text("reviewTitle", signed ? "Signed transaction" : p.replaces ? "Review fee update" : "Review transaction");
  timeline("reviewFrames", p.frames, p.sender);
  text("reviewAmount", eth(p.amount) + " ETH");
  text("reviewGas", number(p.gas));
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
  $("reviewTitle").scrollIntoView({ block: "nearest" });
}

function receipt(result) {
  section("receipt");
  const frames = result.receipt.frameReceipts || [];
  text("outcome", frames.length === result.frames.length && frames.every(f => f.status === "0x1")
    ? "Transaction confirmed" : "Check frame results");
  text("receiptHash", result.hash);
  timeline("frames", result.frames, result.sender, frames);
  text("rawReceipt", JSON.stringify(result.receipt, null, 2));
  $("actions").replaceChildren();
  $("atomic").checked = true;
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
  if (!state.unlocked || $("preview").disabled) return;
  review(await api("preview", { frames: editors().map(readAction) }));
});
on("edit", () => reviewed.replaces ? review(state.prepared, true) : section("compose"));
on("sign", async () => {
  message("Signing transaction…");
  const p = await api("sign", { hash: reviewed.hash });
  message();
  review(p, true);
  await load();
});
on("send", async () => {
  const result = await api("send", { hash: reviewed.hash });
  if (result.pending) message("Transaction submitted. Check the receipt after mining.");
  else receipt(result);
});
on("check", async () => {
  const result = await api("receipt", { hash: reviewed.hash });
  if (result.pending) message("No receipt yet. Check again after mining.");
  else receipt(result);
});
on("bump", async () => review(await api("bump", { hash: reviewed.hash })));
on("done", () => refresh(true));
on("backup", async () => {
  const { vault } = await api("backup");
  const link = document.createElement("a");
  link.href = URL.createObjectURL(new Blob([vault], { type: "application/json" }));
  link.download = "framer-vault.json";
  link.click();
  setTimeout(() => URL.revokeObjectURL(link.href), 1000);
  message("Encrypted backup downloaded. Store the password separately.");
});
load().then(() => {
  if (state.unlocked) return connect();
  if (location.hash === "#builder") explore();
}).catch(err => message(err.message, true));
