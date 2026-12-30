"use strict";

const element = (tag, value, className) => {
  const node = document.createElement(tag);
  if (value != null) node.textContent = value;
  if (className) node.className = className;
  return node;
};
let lastSimulation, lastReceipt, envelopeReviewed;
let draggedFrame;
$("actions").ondragstart=e=>{
  if(!e.target.closest(".drag")) { e.preventDefault();return; }
  draggedFrame=e.target.closest(".frame");e.dataTransfer.effectAllowed="move";
};
$("actions").ondragover=e=>{if(draggedFrame)e.preventDefault();};
$("actions").ondrop=e=>{
  e.preventDefault();const target=e.target.closest(".frame");
  if(!draggedFrame || !target || target===draggedFrame)return;
  const links=editors().map(el=>field(el,"atomic").checked);
  const bounds=target.getBoundingClientRect();
  if(e.clientY>bounds.top+bounds.height/2)target.after(draggedFrame);else target.before(draggedFrame);
  editors().forEach((el,i)=>{field(el,"atomic").checked=links[i];field(el,"dependency").value="";});
  draggedFrame=null;updateBuilder();
};
$("actions").ondragend=()=>draggedFrame=null;
const templateKey = "framer.templates.v1";
const expiryTimestamp = () => $("expiry").value ? Math.floor(new Date($("expiry").value).getTime() / 1000) : null;
$("expiry").oninput=()=>{prefix();updateBuilder();};
const snapshot = () => ({ version: 1, expiry: expiryTimestamp(), actions: editors().map(readAction) });
function restoreDraft(draft) {
  if (state?.prepared) throw Error("Finish the outstanding signed transaction before rebuilding.");
  if (draft.version !== 1 || !Array.isArray(draft.actions) || !draft.actions.length || draft.actions.length > 61)
    throw Error("Expected a Framer version 1 draft with 1–61 actions.");
  for (const f of draft.actions) {
    if (!/^0x[0-9a-fA-F]{40}$/.test(f.to) || !/^[0-9]+(\.[0-9]{1,18})?$/.test(f.amount)
      || (f.data != null && !/^0x([a-fA-F0-9]{2})*$/.test(f.data))
      || ![f.execution,f.state].every(n => Number.isSafeInteger(n) && n >= 0 && n <= 999999999))
      throw Error("The draft contains invalid frame fields.");
  }
  $("actions").replaceChildren();
  $("expiry").value = draft.expiry ? new Date(draft.expiry * 1000 - new Date(draft.expiry * 1000).getTimezoneOffset() * 60000).toISOString().slice(0,16) : "";
  for (const f of draft.actions) {
    addFrame(null, { kind: f.entryPoint ? "default" : f.data != null ? "call" : "transfer",
      to:f.to, amount:f.amount, data:f.data || "", execution:String(f.execution), state:String(f.state) });
  }
  editors().forEach((el,i) => field(el,"atomic").checked = i < draft.actions.length-1 && draft.actions[i].atomic);
  updateBuilder();
  if (!state.unlocked && !testing) explore();
  section("compose");
  $("tools").close();
}
function downloadJson(name, data) {
  const link = element("a");
  link.href = URL.createObjectURL(new Blob([JSON.stringify(data,null,2)],{type:"application/json"}));
  link.download = name;
  link.click();
  setTimeout(() => URL.revokeObjectURL(link.href),1000);
}
function storedTemplates() {
  try { return JSON.parse(localStorage.getItem(templateKey) || "[]"); } catch { return []; }
}
on("saveTemplate", () => {
  const name = $("templateName").value.trim() || "Batch " + new Date().toLocaleString();
  const list = storedTemplates();
  list.unshift({ name:name.trim(), draft:snapshot() });
  localStorage.setItem(templateKey,JSON.stringify(list.slice(0,30)));
  message("Template saved in this browser.");
});
on("exportDraft", () => downloadJson("framer-draft.json",snapshot()));
on("openDraft", () => $("draftFile").click());
$("draftFile").onchange = async () => {
  const file = $("draftFile").files[0];
  $("draftFile").value = "";
  try {
    if (file.size > 256 * 1024) throw Error("Draft exceeds 256 KiB.");
    restoreDraft(JSON.parse(await file.text()));
  } catch (e) { message(e.message,true); }
};
function toolPane(name) {
  for (const button of $("toolTabs").children) button.setAttribute("aria-pressed",button.dataset.pane === name);
  for (const pane of ["abi","saved","envelope"]) show(pane+"Pane",pane === name);
  if (name === "saved") renderSaved();
}
for (const button of $("toolTabs").children) button.onclick = () => toolPane(button.dataset.pane);
on("openTools", () => {
  $("tools").showModal();
  toolPane("abi");
  $("envelopeRpc").value = state?.rpc || "http://127.0.0.1:8545";
  $("sendEnvelope").hidden = testing;
});
$("closeTools").onclick = () => $("tools").close();

function renderSaved() {
  const list = $("savedList");
  list.replaceChildren();
  const q = $("savedFilter").value.toLowerCase();
  const records = [...storedTemplates().map((v,i) => ({...v,template:i})),
    ...(state?.history || []).slice().reverse().map(v => ({ name:short(v.hash) + " · Chain " + v.chainId, tx:v }))];
  for (const r of records.filter(r => JSON.stringify(r).toLowerCase().includes(q))) {
    const row = element("article",null,"savedRow");
    row.append(element("strong",r.name));
    if (r.tx) row.append(element("small",new Date((r.tx.savedAt || 0)*1000).toLocaleString()+" · "+r.tx.amount+" ETH"));
    const buttons = element("div",null,"row compact");
    const inspect = element("button","Inspect","quiet");
    inspect.onclick = () => {
      const detail = element("pre",JSON.stringify(r.tx || r.draft,null,2));
      row.append(detail);
      inspect.disabled = true;
    };
    const rebuild = element("button",r.tx ? "Rebuild" : "Load template","outline");
    rebuild.onclick = () => {
      try {
        const draft = r.draft || {version:1, expiry:null, actions:r.tx.frames.filter(f => ["Sender","Default"].includes(f.mode)).map(f => ({
          to:f.to,amount:f.amount,data:f.data,entryPoint:f.mode==="Default",atomic:f.atomic,execution:f.execution,state:f.state
        }))};
        restoreDraft(draft);
      } catch(e) { message(e.message,true); }
    };
    const save = element("button","Export","quiet");
    save.onclick = () => downloadJson("framer-saved.json",r.draft || r.tx);
    buttons.append(inspect,rebuild,save);
    if (r.template != null) {
      const remove = element("button","Delete","quiet");
      remove.onclick = () => { const items=storedTemplates();items.splice(r.template,1);localStorage.setItem(templateKey,JSON.stringify(items));renderSaved(); };
      buttons.append(remove);
    }
    row.append(buttons);
    list.append(row);
  }
  if (!list.children.length) list.append(element("p","No saved transactions or templates match."));
}
$("savedFilter").oninput = renderSaved;

const erc20 = [
  {type:"function",name:"transfer",inputs:[{name:"to",type:"address"},{name:"amount",type:"uint256"}],outputs:[{type:"bool"}],stateMutability:"nonpayable"},
  {type:"function",name:"approve",inputs:[{name:"spender",type:"address"},{name:"amount",type:"uint256"}],outputs:[{type:"bool"}],stateMutability:"nonpayable"},
  {type:"function",name:"balanceOf",inputs:[{name:"owner",type:"address"}],outputs:[{type:"uint256"}],stateMutability:"view"},
  {type:"event",name:"Transfer",inputs:[{type:"address",name:"from",indexed:true},{type:"address",name:"to",indexed:true},{type:"uint256",name:"value",indexed:false}],anonymous:false},
  {type:"event",name:"Approval",inputs:[{type:"address",name:"owner",indexed:true},{type:"address",name:"spender",indexed:true},{type:"uint256",name:"value",indexed:false}],anonymous:false}
];
$("ercAbi").onclick = () => $("abiJson").value = JSON.stringify(erc20,null,2);
$("ercAbi").click();
$("abiKind").onchange = () => {
  show("abiArgLabel",$("abiKind").value === "encode");
  show("abiTopicLabel",$("abiKind").value === "event");
};
$("abiKind").onchange();
$("abiForm").onsubmit = async e => {
  e.preventDefault();
  try {
    const result = await post(testing ? "/test/abi" : "/api/abi", {
      abi:JSON.parse($("abiJson").value),kind:$("abiKind").value,
      data:$("abiData").value.trim(),function:$("abiFunction").value.trim(),
      args:$("abiKind").value === "encode" ? JSON.parse($("abiArgs").value) : null,
      topics:JSON.parse($("abiTopics").value || "[]")
    });
    text("abiResult",JSON.stringify(result,null,2));
  } catch(e) { text("abiResult",e.message); }
};
function openAbi(kind, data, topics = [], signature = "") {
  $("debug").close();
  $("tools").showModal();toolPane("abi");
  $("abiKind").value = kind;$("abiKind").onchange();
  $("abiData").value = data;$("abiTopics").value = JSON.stringify(topics);
  $("abiFunction").value = signature;
}
function tokenCalldata(el) {
  const recipient = field(el,"tokenTo").value.trim();
  const amount = field(el,"tokenAmount").value.trim();
  const decimals = Number(field(el,"decimals").value);
  if (!/^0x[0-9a-fA-F]{40}$/.test(recipient) || !Number.isInteger(decimals) || decimals < 0 || decimals > 77 ||
      !/^[0-9]+(\.[0-9]+)?$/.test(amount)) return "";
  const [whole,fraction=""] = amount.split(".");
  if (fraction.length > decimals) return "";
  const value = BigInt(whole + fraction.padEnd(decimals,"0"));
  if (value >= (1n<<256n)) return "";
  return "0x"+(field(el,"kind").value==="approve" ? "095ea7b3" : "a9059cbb")+recipient.slice(2).padStart(64,"0")+value.toString(16).padStart(64,"0");
}

function profile(container, frames, receipts) {
  const out=$(container);out.replaceChildren();
  if (!receipts?.length) return;
  if(!receipts.some(r=>r.executionGasUsed != null || r.stateGasUsed != null)) {
    out.append(element("small","Per-frame gas usage was not reported."));return;
  }
  out.append(element("h3","Frame gas"));
  const statuses = frameOutcomes(frames,receipts);
  const max = Math.max(1,...receipts.map(r => Number(BigInt(r.executionGasUsed || 0)) + Number(BigInt(r.stateGasUsed || 0))));
  frames.forEach((f,i) => {
    const r = receipts[i];if (!r) return;
    const line=element("div",null,"gasRow");
    const execution=Number(BigInt(r.executionGasUsed || 0)), state=Number(BigInt(r.stateGasUsed || 0));
    line.append(element("span","#"+i+" "+f.mode+" · "+statuses[i]));
    for(const [name,value] of [["Execution",execution],["State",state]]) {
      if(name==="Execution" && r.executionGasUsed==null || name==="State" && r.stateGasUsed==null)continue;
      const meter=element("meter");meter.min=0;meter.max=max;meter.value=value;meter.title=name+" gas "+value;
      meter.setAttribute("aria-label",name+" gas for frame "+i);line.append(meter);
    }
    line.append(element("code","Execution "+(r.executionGasUsed==null?"—":number(execution))+" · State "+(r.stateGasUsed==null?"—":number(state))));
    out.append(line);
  });
  out.append(element("small","Gas includes failed and rolled-back frames. Transaction overhead and refunds are separate."));
}
function simulationView(sim) {
  $("simulation").replaceChildren();
  show("simulation",true);
  const out=$("simulation");
  out.append(element("h3",sim.scripted ? "Scripted test result" : "Simulation at "+short(sim.blockHash)),
    element("p",sim.scripted ? "Test mode does not execute bytecode." :
      sim.proofsValidated ? "Proofs were supplied for validation." : "Native proofs are placeholders. Authorization signatures have not been validated."));
  if (sim.calls?.error) out.append(element("p",sim.calls.error,"traceError"));
  if (sim.calls) {
    const inspect=element("button","Inspect simulation","outline");
    inspect.onclick=()=>openDebugger(null,sim);
    out.append(inspect);
  }
  const stateDiff=element("details"), summary=element("summary","Balance and storage changes");
  stateDiff.append(summary,element("pre",JSON.stringify(sim.state || {},null,2)));
  out.append(stateDiff);
  const gas=element("div");gas.id="simGas";out.append(gas);
  const calls=sim.calls?.calls || [];
  const rs=sim.receipts || calls.map(c=>({status:c.error?.includes("skipped")?"0x2":c.error?"0x0":"0x1",executionGasUsed:c.executionGasUsed || c.gasUsed,stateGasUsed:c.stateGasUsed}));
  if (rs.length === reviewed.frames.length) profile("simGas",reviewed.frames,rs);
}
on("simulate",async()=>{
  lastSimulation = testing ? { scripted:true,hash:reviewed.hash,receipts:reviewed.frames.map(()=>({status:"0x1"})) } : await api("simulate",{hash:reviewed.hash});
  simulationView(lastSimulation);
});
function recordReceipt(result) {
  lastReceipt=result;
  if (testing) (state.history ||= []).push({...reviewed,receipt:result.receipt,savedAt:Date.now()/1000});
  profile("gasProfile",result.frames,result.receipt.frameReceipts);
  const out=$("executionComparison");out.replaceChildren();
  if (lastSimulation?.hash !== result.hash) return;
  out.append(element("h3","Expected and actual execution"));
  const calls=lastSimulation.calls?.calls || [];
  (result.receipt.frameReceipts||[]).forEach((r,i)=>{
    const expected=calls[i];
    out.append(element("p","#"+i+" · Expected "+(expected ? expected.error || "success" : "unavailable")+
      " · Actual "+frameOutcomes(result.frames,result.receipt.frameReceipts)[i]+
      " · Execution gas "+(expected?.executionGasUsed || expected?.gasUsed || "—")+" → "+(r.executionGasUsed || "—")));
  });
}

on("editEnvelope",async()=>{
  const data=testing ? null : await api("envelope");
  $("tools").showModal();toolPane("envelope");
  $("envelopeJson").value=JSON.stringify(data?.transaction || {message:"Connect a wallet and review a real transaction to export a complete envelope."},null,2);
  $("envelopeRaw").value="";$("envelopeRpc").value=state.rpc || "http://127.0.0.1:8545";
});
function invalidateEnvelope(){envelopeReviewed=null;$("confirmEnvelope").checked=false;$("sendEnvelope").disabled=true;}
for(const id of ["envelopeJson","envelopeRaw","envelopeRpc"])$(id).oninput=invalidateEnvelope;
$("confirmEnvelope").onchange=()=> $("sendEnvelope").disabled=!envelopeReviewed || !$("confirmEnvelope").checked || testing;
async function envelopeAction(action) {
  if(testing)throw Error("External envelopes require the wallet page and a connected node.");
  const raw=$("envelopeRaw").value.trim();
  const req={action,rpc:$("envelopeRpc").value.trim(),raw:raw||null,
    transaction:raw?null:JSON.parse($("envelopeJson").value),hash:envelopeReviewed?.hash};
  const result=await post("/api/envelope",req);
  text("envelopeResult",JSON.stringify(result,null,2));
  if(action==="inspect") {invalidateEnvelope();envelopeReviewed=result;}
}
for(const [id,action] of [["inspectEnvelope","inspect"],["simulateEnvelope","simulate"],["sendEnvelope","send"]])
  $(id).onclick=async()=>{try{await envelopeAction(action);}catch(e){text("envelopeResult",e.message);}};
