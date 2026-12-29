"use strict";
const $ = (id) => document.getElementById(id);
const text = (id, value) => { $(id).textContent = value; };
const show = (id, visible) => { $(id).hidden = !visible; };
const eth = (amount) => amount.replace(/(\.\d*?)0+$/, "$1").replace(/\.$/, "");
let state, address, reviewed, connected = false, busy = false, importing = true;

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
}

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
  text("addressText", address ? address.slice(0, 8) + "…" + address.slice(-6) : "No address");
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
      text("hint", "Reconnect to the original network for the signed transfer on chain " + state.prepared.chainId + ".");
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
  text("reviewTitle", signed ? "Signed transfer" : p.replaces ? "Review fee update" : "Review transfer");
  text("reviewAmount", eth(p.amount) + " ETH");
  text("reviewTo", p.to);
  text("reviewFee", eth(p.maxFee) + " ETH");
  text("reviewNonce", p.nonce);
  text("reviewChain", "Chain " + p.chainId);
  text("reviewHash", signed ? p.hash : "");
  text("edit", p.replaces ? "Keep original" : "Edit transfer");
  text("sign", p.replaces ? "Sign replacement" : "Sign transfer");
  text("reviewHelp", signed ? "Saved on this device. Resending uses the same signed bytes." :
    p.replaces ? "The original can still be mined first. The replacement keeps the same amount and recipient." :
    "Signing saves this transfer locally. You can edit it until you sign.");
}

function receipt(result) {
  section("receipt");
  const frames = result.receipt.frameReceipts || [];
  const status = { "0x0": "Failed", "0x1": "Succeeded", "0x2": "Skipped" };
  text("outcome", frames.length === 3 && frames.every(f => f.status === "0x1")
    ? "Transfer confirmed" : "Check transfer results");
  text("receiptHash", result.hash);
  $("frames").replaceChildren();
  frames.forEach((frame, i) => {
    const row = document.createElement("div");
    const label = document.createElement("dt");
    const outcome = document.createElement("dd");
    label.textContent = frames.length === 3 ? ["Signature proof", "Account approval", "ETH transfer"][i] : "Frame " + (i + 1);
    outcome.textContent = status[frame.status] || "Unknown";
    row.append(label, outcome);
    $("frames").append(row);
  });
  text("rawReceipt", JSON.stringify(result.receipt, null, 2));
  $("compose").reset();
}

on("vaultForm", async () => {
  const password = $("password").value;
  const privateKey = $("privateKey").value.trim();
  for (const button of document.querySelectorAll('.reveal[aria-pressed="true"]')) button.click();
  $("password").value = $("privateKey").value = "";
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
on("compose", async () => review(await api("preview", { to: $("to").value.trim(), amount: $("amount").value })));
on("edit", () => reviewed.replaces ? review(state.prepared, true) : section("compose"));
on("sign", async () => {
  message("Signing transfer…");
  const p = await api("sign", { hash: reviewed.hash });
  message();
  review(p, true);
  await load();
});
on("send", async () => {
  const result = await api("send", { hash: reviewed.hash });
  if (result.pending) message("Transfer submitted. Check the receipt after mining.");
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
load().then(() => state.unlocked && connect()).catch(err => message(err.message, true));
