"use strict";

// Keep trace data in this dialog. RPC responses and imported JSON are untrusted text.
const openDebugger = (() => {
  let source, traces, kind, rows, matches, selection, request, receipt;
  const collapsed = new Set();
  const dialog = $("debug");
  const kinds = ["calls", "steps", "state"];
  const title = { calls: "calls", steps: "opcodes", state: "accounts" };
  const qty = n => n == null ? "—" : BigInt(n).toLocaleString();
  const hex = n => "0x" + n.toString(16);
  const clipped = s => typeof s === "string" && s.length > 16 ? short(s) : s;
  const node = (tag, value, cls) => {
    const el = document.createElement(tag);
    if (value != null) el.textContent = value;
    if (cls) el.className = cls;
    return el;
  };
  function notice(msg = "") {
    text("traceMessage", msg);
    show("traceMessage", !!msg);
    if (msg) show("traceContent", false);
  }
  function calls(root) {
    const items = [];
    const frames = receipt?.frames;
    const mapped = frames && root.calls?.length === frames.length &&
      root.calls.every((c, i) => c.to?.toLowerCase() === frames[i].to.toLowerCase());
    const outcomes = mapped ? frameOutcomes(frames, receipt.receipt.frameReceipts || []) : [];
    function visit(call, parent, pos) {
      if (!call || typeof call.type !== "string" || (call.calls && !Array.isArray(call.calls)))
        throw Error("Expected a callTracer call tree.");
      const depth = parent ? parent.depth + 1 : 0;
      if (depth > 1024 || items.length >= 25000) throw Error("Call tree exceeds the display limit.");
      const frame = depth === 1 && mapped ? frames[pos] : null;
      const name = frame ? "#" + pos + " " + frame.mode.toUpperCase() : call.type;
      const outcome = frame ? outcomes[pos] : null;
      const error = call.error || call.revertReason || (outcome === "Failed" && "Failed");
      const row = { call, parent, depth, name, error, outcome, index: items.length,
        address: call.to, value: outcome && outcome !== "Succeeded" ? outcome : qty(call.gasUsed),
        search: [name, call.type, call.from, call.to, call.input?.slice(0, 10), error, outcome].join(" ") };
      items.push(row);
      call.calls?.forEach((c, i) => visit(c, row, i));
    }
    visit(root, null, 0);
    return items;
  }
  function entries(data) {
    if (kind === "calls") return calls(data);
    if (kind === "steps") {
      if (!Array.isArray(data.structLogs)) throw Error("Expected an opcode trace with structLogs.");
      return data.structLogs.map((step, i) => ({
        name: step.op, address: "PC " + step.pc, depth: 0, step, error: step.error || ["REVERT", "INVALID"].includes(step.op),
        value: "d" + step.depth, search: [i, step.pc, step.op, step.error].join(" "),
      }));
    }
    if (!data.pre || !data.post) throw Error("Expected a prestateTracer diff with pre and post accounts.");
    return [...new Set([...Object.keys(data.pre), ...Object.keys(data.post)])].map(address => {
      const before = data.pre[address], after = data.post[address];
      const name = !before ? "Created" : !after ? "Removed" : "Changed";
      return { name, address, before, after, depth: 0, search: name + " " + address };
    });
  }

  function inspect(item) {
    const pane = $("traceDetail");
    pane.replaceChildren();
    pane.scrollTop = 0;
    function field(key, value) {
      if (value == null) return;
      const box = node("div", null, "datum");
      box.append(node("span", key), node("code", value));
      pane.append(box);
    }
    function words(key, values, stack = false) {
      if (!Array.isArray(values)) return;
      const list = stack ? values.slice().reverse() : values;
      if(stack) field(key, list.map((word,i)=>"["+i+"] "+word).join("\n") || "Empty");
      else {
        const viewer=node("details"), summary=node("summary",key);
        const seek=node("input");seek.type="number";seek.min="0";seek.step="32";seek.placeholder="Byte offset";
        seek.setAttribute("aria-label","Memory byte offset");
        const content=node("pre");
        const render=()=>{const start=Math.max(0,Math.floor(Number(seek.value)/32));content.textContent=list.slice(start,start+32).map((word,i)=>hex(32*(i+start))+"  "+word).join("\n")||"Empty";};
        seek.oninput=render;render();viewer.open=true;viewer.append(summary,seek,content);pane.append(viewer);
      }
    }
    if (item.error) pane.append(node("p", item.call?.revertReason || item.call?.error ||
      item.step?.error || item.name, "traceError"));
    if (kind === "calls") {
      const c = item.call;
      pane.append(node("h3", "Call stack"));
      const chain = node("div", null, "callPath");
      for (let cur = item; cur; cur = cur.parent) {
        const button = node("button", cur.name);
        button.title = cur.address || cur.name;
        button.onclick = () => { $("traceFilter").value = ""; filter(cur.index); };
        chain.prepend(button);
      }
      pane.append(chain);
      if(c.calls?.length) {
        const fold=node("button",collapsed.has(item.index)?"Expand child calls":"Collapse child calls","outline");
        fold.onclick=()=>{if(collapsed.has(item.index))collapsed.delete(item.index);else collapsed.add(item.index);$("traceFilter").value="";filter(item.index);};
        pane.append(fold);
      }
      field("Call type", c.type);
      field("Frame result", item.outcome);
      field("From", c.from);
      field("To", c.to);
      if (c.value != null) field("Value", fromWei(BigInt(c.value)) + " ETH");
      if (c.gas != null || c.gasUsed != null) field("Gas used / limit", qty(c.gasUsed) + " / " + qty(c.gas));
      if (c.executionGasUsed != null) field("Execution gas used", qty(c.executionGasUsed));
      if (c.stateGasUsed != null) field("State gas used", qty(c.stateGasUsed));
      if (c.input?.length >= 10) field("Selector", c.input.slice(0, 10));
      field("Input", c.input);
      field("Output", c.output);
      for(const [label,kind,data] of [["Decode input","input",c.input],["Decode output","output",c.output],["Decode revert","error",c.output]]) {
        if(!data)continue;const button=node("button",label,"quiet");button.onclick=()=>openAbi(kind,data);pane.append(button);
      }
      c.logs?.forEach((log, i) => {
        field("Log " + i, JSON.stringify(log, null, 2));
        const button=node("button","Decode event","quiet");button.onclick=()=>openAbi("event",log.data,log.topics);pane.append(button);
      });
    } else if (kind === "steps") {
      const s = item.step;
      pane.append(node("h3", s.op + " · PC " + s.pc + " · Depth " + s.depth));
      field("Gas left / cost", qty(s.gas) + " / " + qty(s.gasCost));
      if (s.stateGasCost != null) field("State gas cost", qty(s.stateGasCost));
      words("Stack · top first", s.stack, true);
      words("Memory · byte offset", s.memory);
      if (s.storage) {
        const box=node("details"), summary=node("summary","Storage slots"), search=node("input"), content=node("pre");
        search.placeholder="Filter slot or value";search.setAttribute("aria-label","Storage slot filter");
        const render=()=>content.textContent=Object.entries(s.storage).filter(([key,value])=>(key+" "+value).toLowerCase().includes(search.value.toLowerCase())).map(([key,value])=>key+"\n"+value).join("\n\n")||"No slots";
        search.oninput=render;render();box.open=true;box.append(summary,search,content);pane.append(box);
      }
      field("Return data", s.returnData);
    } else {
      pane.append(node("h3", item.name + " account"));
      field("Address", item.address);
      const changes = (before = {}, after = {}, prefix = "") => {
        for (const key of new Set([...Object.keys(before), ...Object.keys(after)])) {
          if (key === "storage" && !prefix) changes(before.storage, after.storage, "Slot ");
          else if (before[key] !== after[key]) field(prefix + key, (before[key] ?? "—") + "\n→ " + (after[key] ?? "—"));
        }
      };
      changes(item.before, item.after);
      pane.append(node("small", "A dash means the tracer omitted that value."));
    }
  }

  function select(i) {
    selection = i;
    const list = $("traceList");
    list.replaceChildren();
    $("tracePrev").disabled = i <= 0;
    $("traceNext").disabled = i >= matches.length - 1;
    $("traceFailure").disabled = !matches.some(row => row.error);
    text("tracePosition", (matches.length ? i + 1 : 0) + " / " + matches.length);
    if (!matches.length) {
      text("traceDetail", rows.length ? "No matching entries." : "No " + title[kind] + " in this trace.");
      return;
    }
    // Only render a page of rows, even for large opcode traces.
    const start = Math.floor(i / 100) * 100;
    for (let j = start; j < Math.min(start + 100, matches.length); j++) {
      const item = matches[j];
      const button = node("button");
      button.setAttribute("aria-current", j === i);
      button.classList.toggle("fault", !!item.error);
      const branch = item.depth ? "  ".repeat(Math.min(item.depth - 1, 6)) + "└ " : "";
      button.append(node("b", branch + item.name), node("span", clipped(item.address)), node("span", item.value));
      if(item.call?.gas != null && item.call?.gasUsed != null) {
        const meter=node("meter");meter.min=0;meter.max=Math.max(1,Number(BigInt(item.call.gas)));meter.value=Number(BigInt(item.call.gasUsed));meter.title="Call gas used / limit";button.append(meter);
      }
      button.onclick = () => select(j);
      list.append(button);
    }
    try { inspect(matches[i]); }
    catch { text("traceDetail", "This entry contains invalid trace fields."); }
    const current = list.children[i - start];
    if (current.offsetTop < list.scrollTop || current.offsetTop + current.offsetHeight > list.scrollTop + list.clientHeight)
      list.scrollTop = current.offsetTop - list.clientHeight / 2;
  }
  function filter(initial = 0) {
    const q = $("traceFilter").value.trim().toLowerCase();
    matches = rows.filter(item => {
      for(let parent=item.parent;parent;parent=parent.parent)if(collapsed.has(parent.index))return false;
      return item.search.toLowerCase().includes(q);
    });
    const at=matches.indexOf(rows[initial]);
    select(Math.max(0,at));
  }
  function goStep(predicate) {
    const current=matches[selection], index=rows.indexOf(current);
    if(!current)return;
    for(let i=index+1;i<rows.length;i++) {
      if(predicate(rows[i],current)){$("traceFilter").value="";filter(i);return;}
    }
  }
  $("stepInto").onclick=()=>goStep(()=>true);
  $("stepOver").onclick=()=>goStep((row,current)=>row.step.depth<=current.step.depth);
  $("stepOut").onclick=()=>goStep((row,current)=>row.step.depth<current.step.depth);
  $("runBreakpoint").onclick=()=>{
    const rule=$("breakpoint").value.trim().toUpperCase().replace(/^PC\s+/,"");
    if(!rule)return;
    goStep(row=>/^\d+$/.test(rule)?row.step.pc===Number(rule):row.step.op===rule);
  };
  $("traceFilter").oninput = () => filter();
  $("tracePrev").onclick = () => select(selection - 1);
  $("traceNext").onclick = () => select(selection + 1);
  $("traceFailure").onclick = () => {
    const next = matches.findIndex((item, i) => i > selection && item.error);
    select(next < 0 ? matches.findIndex(item => item.error) : next);
  };

  async function tab(name) {
    request?.abort();
    const controller = request = new AbortController();
    kind = name;
    for (const el of $("traceTabs").children) el.setAttribute("aria-pressed", el.dataset.kind === kind);
    $("traceFilter").value = "";
    $("traceFilter").placeholder = "Filter " + title[kind];
    $("exportTrace").disabled = true;
    show("traceFailure", kind !== "state");
    show("stepTools",kind==="steps");
    text("traceSource", source.label + (source.rpc && kind === "steps" ? " · Opcode output is limited and may be truncated." : ""));
    try {
      if (!traces[kind] && source.rpc) {
        notice("Loading " + title[kind] + "…");
        const data = await post("/api/trace", { rpc: source.rpc, hash: source.hash, kind }, controller.signal);
        if (controller.signal.aborted) return;
        if (!data) throw Error("No trace returned. Check the network and transaction hash.");
        traces[kind] = data;
      }
      if (!traces[kind]) return notice(source.empty || "This trace does not contain " + title[kind] + ".");
      rows = entries(traces[kind]);
      notice();
      show("traceContent", true);
      $("exportTrace").disabled = false;
      const failed = kind === "calls" ? rows.findLastIndex(r => r.error) : -1;
      filter(Math.max(0, failed));
    } catch (err) {
      if (!controller.signal.aborted) notice(err.message);
    }
  }
  for (const button of $("traceTabs").children) button.onclick = () => tab(button.dataset.kind);
  function display(next, data = {}, transaction = null) {
    collapsed.clear();
    source = next;
    traces = data;
    receipt = transaction;
    tab(kinds.find(k => traces[k]) || "calls");
  }
  $("traceForm").onsubmit = e => {
    e.preventDefault();
    if (testing) return;
    const hash = $("traceHash").value.trim();
    const rpc = $("traceRpc").value.trim();
    const matching = receipt?.hash === hash && rpc === state.rpc ? receipt : null;
    display({ rpc, hash, label: "RPC trace · " + short(hash) }, {}, matching);
  };
  $("exportTrace").onclick = () => {
    const a = node("a");
    a.href = URL.createObjectURL(new Blob([JSON.stringify(traces)], { type: "application/json" }));
    a.download = "framer-" + (source.hash || "trace") + ".json";
    a.click();
    setTimeout(() => URL.revokeObjectURL(a.href), 1000);
  };
  $("importTrace").onclick = () => $("traceFile").click();
  $("traceFile").onchange = async () => {
    const file = $("traceFile").files[0];
    if (!file) return;
    $("traceFile").value = "";
    try {
      if (file.size > 24 * 1024 * 1024) throw Error("Choose a JSON file smaller than 24 MiB.");
      const json = JSON.parse(await file.text());
      const data = json.result ?? json;
      const bundle = data.structLogs ? { steps: data } : data.type ? { calls: data } : data.pre ? { state: data } : data;
      if (!kinds.some(k => bundle[k])) throw Error("No call, opcode or state trace found.");
      display({ label: "Local file · " + file.name }, bundle);
    } catch (error) { notice(error.message); }
  };
  $("closeDebug").onclick = () => dialog.close();
  dialog.onclose = () => {
    request?.abort();
    source = traces = receipt = rows = matches = null;
    $("traceList").replaceChildren();
    $("traceDetail").replaceChildren();
  };
  $("sampleTrace").onclick = example;
  $("openDebug").onclick = () => openDebugger();
  return function openDebugger(transaction, simulation) {
    show("traceForm", !testing);
    dialog.showModal();
    if(simulation)return display({label:"Simulation · "+short(simulation.blockHash),empty:"Only call and state traces were requested for this simulation."},
      {calls:simulation.calls,state:simulation.state},null);
    if (testing) {
      if (!transaction) return example();
      const calls = transaction.frames.map((frame, i) => ({
        type: frame.mode, to: frame.to, from: frame.mode === "Sender" ? transaction.sender : state.templates.entryPoint,
        value: hex(toWei(frame.amount)), input: frame.data, gas: frame.execution,
        error: transaction.receipt.frameReceipts[i].status === "0x0" ? "Simulated failure" : null,
      }));
      return display({ label: "Simulated receipt · Top-level frames only", empty: "No bytecode ran in test mode. Open Example to explore a nested trace." },
        { calls: { type: "Transaction", from: transaction.sender, calls } }, transaction);
    }
    $("traceRpc").value = state?.rpc || "http://127.0.0.1:8545";
    $("traceHash").value = transaction?.hash || "";
    display({ label: "debug_traceTransaction", empty: "Load a mined transaction from a debug-enabled RPC, open a trace file or try the example." }, {}, transaction);
    if (transaction) $("traceForm").requestSubmit();
  };

  function example() {
    const address = byte => "0x" + byte.repeat(20);
    const [wallet, router, logic, guard] = ["55", "22", "66", "77"].map(address);
    const word = n => n.toString(16).padStart(64, "0");
    const panic = "0x4e487b71" + word(17);
    const failed = { error: "execution reverted", output: panic };
    const leaf = { ...failed, type: "STATICCALL", from: router, to: guard, input: "0x9854d21f",
      revertReason: "Panic 0x11 · Arithmetic overflow", gas: 48000, gasUsed: 29 };
    const nested = { ...failed, type: "DELEGATECALL", from: router, to: logic, input: "0x12345678",
      calls: [leaf], gas: 80000, gasUsed: 2750 };
    const calls = { ...failed, type: "CALL", from: wallet, to: router, value: "0x0", input: "0x12345678",
      calls: [nested], gas: 100000, gasUsed: 26300 };
    const mem = word(0x4e487b71);
    const steps = [
      [0,"PUSH4",3,[]], [5,"PUSH0",2,["0x4e487b71"]], [6,"MSTORE",6,["0x4e487b71","0x0"]],
      [7,"PUSH1",3,[]], [9,"PUSH1",3,["0x11"]], [11,"MSTORE",6,["0x11","0x20"]],
      [12,"PUSH1",3,[]], [14,"PUSH1",3,["0x24"]], [16,"REVERT",0,["0x24","0x1c"]],
    ];
    let gas = leaf.gas;
    const structLogs = steps.map(([pc, op, gasCost, stack]) => {
      const step = { pc, op, gas, gasCost, depth: 3, stack, memory: pc < 7 ? [] : pc < 12 ? [mem] : [mem, word(17)] };
      gas -= gasCost;
      return step;
    });
    const pre = { [wallet]: { nonce: 7, balance: hex(toWei("10")) } };
    const post = { [wallet]: { nonce: 8, balance: hex(toWei("9.9999737")) } };
    display({ label: "Scripted example · Nested revert · Opcode excerpt from the deepest call" },
      { calls, steps: { structLogs }, state: { pre, post } });
  }
})();
