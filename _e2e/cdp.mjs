#!/usr/bin/env node
// CC Switch E2E helper: controls WebView2 only through the Chrome DevTools Protocol.
// It never uses the system cursor, mouse_event, keybd_event, SendKeys, or screen capture.
import fs from "node:fs";
import path from "node:path";
import process from "node:process";
import { fileURLToPath } from "node:url";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.resolve(HERE, "..");
const DEFAULT_PORT = Number(process.env.CDP_PORT || 9222);

function usage() {
  console.log([
    "Usage:",
    "  node _e2e/cdp.mjs list [--port 9222]",
    "  node _e2e/cdp.mjs shot --out _e2e/shots/01-main.png [--wait 1200] [--full]",
    "  node _e2e/cdp.mjs eval --js \"document.title\"",
    "  node _e2e/cdp.mjs click --text \"新增供应商\"",
    "  node _e2e/cdp.mjs type --selector \"input[name=name]\" --value \"My provider\"",
    "  node _e2e/cdp.mjs wait --selector \"[role=dialog]\" [--timeout 10000]",
    "  node _e2e/cdp.mjs key --key Enter",
    "",
    "Options:",
    "  --port <n>       CDP HTTP port (default 9222 / $CDP_PORT)",
    "  --target-id <id> Pick a specific page target from list output",
  ].join("\n"));
}

function parseArgs(argv) {
  const out = { _: [] };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (!a.startsWith("--")) {
      out._.push(a);
      continue;
    }
    const key = a.slice(2);
    if (key === "full") {
      out.full = true;
      continue;
    }
    const next = argv[i + 1];
    if (next == null || next.startsWith("--")) out[key] = true;
    else { out[key] = next; i++; }
  }
  return out;
}

async function listTargets(port = DEFAULT_PORT) {
  const ctrl = new AbortController();
  const timer = setTimeout(() => ctrl.abort(), 5000);
  try {
    const res = await fetch("http://127.0.0.1:" + port + "/json/list", { signal: ctrl.signal });
    if (!res.ok) throw new Error("CDP /json/list returned HTTP " + res.status);
    const all = await res.json();
    return all.filter((t) => t.type === "page" || t.type === "webview");
  } catch (err) {
    throw new Error("Cannot reach WebView2 CDP on 127.0.0.1:" + port + ". Run start-app.mjs first. " + err.message);
  } finally {
    clearTimeout(timer);
  }
}

function chooseTarget(targets, wantedId) {
  if (!targets.length) throw new Error("No page/webview target was returned by CDP.");
  if (wantedId) {
    const found = targets.find((t) => t.id === wantedId);
    if (!found) throw new Error("Target id not found: " + wantedId);
    return found;
  }
  return targets.find((t) => /^https?:|^tauri:/.test(t.url)) || targets[0];
}

class CDP {
  constructor(wsUrl) {
    this.wsUrl = wsUrl;
    this.seq = 0;
    this.pending = new Map();
  }

  async connect() {
    if (typeof WebSocket === "undefined") {
      throw new Error("This Node.js has no global WebSocket. Node >= 22 is required.");
    }
    this.ws = new WebSocket(this.wsUrl);
    await new Promise((resolve, reject) => {
      const timer = setTimeout(() => reject(new Error("WebSocket connect timeout")), 10000);
      this.ws.addEventListener("open", () => { clearTimeout(timer); resolve(); }, { once: true });
      this.ws.addEventListener("error", (e) => {
        clearTimeout(timer);
        reject(new Error("WebSocket error: " + (e.message || e.type)));
      }, { once: true });
    });
    this.ws.addEventListener("message", (event) => {
      let msg;
      try { msg = JSON.parse(event.data); } catch { return; }
      if (msg.id && this.pending.has(msg.id)) {
        const entry = this.pending.get(msg.id);
        this.pending.delete(msg.id);
        if (msg.error) entry.reject(new Error("CDP " + msg.error.code + ": " + msg.error.message));
        else entry.resolve(msg.result);
      }
    });
    this.ws.addEventListener("close", () => {
      for (const entry of this.pending.values()) entry.reject(new Error("CDP WebSocket closed"));
      this.pending.clear();
    });
  }

  send(method, params = {}) {
    const id = ++this.seq;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pending.delete(id);
        reject(new Error("CDP timeout: " + method));
      }, 30000);
      this.pending.set(id, {
        resolve: (v) => { clearTimeout(timer); resolve(v); },
        reject: (e) => { clearTimeout(timer); reject(e); },
      });
      this.ws.send(JSON.stringify({ id, method, params }));
    });
  }

  async evaluate(expression, opts = {}) {
    const res = await this.send("Runtime.evaluate", {
      expression,
      awaitPromise: opts.awaitPromise !== false,
      returnByValue: true,
      userGesture: true,
    });
    if (res.exceptionDetails) {
      const d = res.exceptionDetails;
      throw new Error((d.exception && d.exception.description) || d.text || "Runtime.evaluate failed");
    }
    return res.result && res.result.value;
  }

  close() {
    try { if (this.ws) this.ws.close(); } catch (e) {}
  }
}

async function connect(opts) {
  const targets = await listTargets(Number(opts.port || DEFAULT_PORT));
  const target = chooseTarget(targets, opts["target-id"]);
  const cdp = new CDP(target.webSocketDebuggerUrl);
  await cdp.connect();
  await cdp.send("Runtime.enable");
  await cdp.send("Page.enable");
  return { cdp, target };
}

async function clickByText(cdp, text) {
  const wanted = String(text);
  const expr = "(function(){" +
    "const wanted=" + JSON.stringify(wanted) + ";" +
    "const norm=(s)=>String(s||'').replace(/\\s+/g,' ').trim();" +
    "const visible=(el)=>{if(!el)return false;const r=el.getBoundingClientRect();const s=getComputedStyle(el);return r.width>0&&r.height>0&&s.display!=='none'&&s.visibility!=='hidden'&&s.opacity!=='0';};" +
    "const all=[...document.querySelectorAll('button,a,[role=\"button\"],[role=\"tab\"],[role=\"menuitem\"],li,label')];" +
    "const exact=all.filter((el)=>visible(el)&&norm(el.innerText||el.textContent)===wanted);" +
    "const partial=all.filter((el)=>visible(el)&&norm(el.innerText||el.textContent).includes(wanted));" +
    "const pool=exact.length?exact:partial;" +
    "if(!pool.length){return {ok:false,reason:'not-found',candidates:all.filter(visible).map((e)=>norm(e.innerText||e.textContent)).filter(Boolean).slice(0,80)};}" +
    "pool.sort((a,b)=>{const da=a.querySelectorAll('*').length;const db=b.querySelectorAll('*').length;const ea=norm(a.innerText||a.textContent).length;const eb=norm(b.innerText||b.textContent).length;return (da-db)||(ea-eb);});" +
    "const el=pool[0];el.scrollIntoView({block:'center',inline:'center'});el.click();" +
    "return {ok:true,text:norm(el.innerText||el.textContent),tag:el.tagName,className:String(el.className||'').slice(0,180)};" +
  "})()";
  return cdp.evaluate(expr);
}

async function typeInto(cdp, selector, value) {
  const expr = "(function(){const el=document.querySelector(" + JSON.stringify(selector) + ");" +
    "if(!el)return {ok:false,reason:'not-found'};" +
    "el.scrollIntoView({block:'center'});el.focus();" +
    "if(typeof el.select==='function')el.select();" +
    "return {ok:true,tag:el.tagName,type:el.type||'',value:el.value==null?'':el.value};})()";
  const focus = await cdp.evaluate(expr);
  if (!focus.ok) return focus;
  await cdp.send("Input.insertText", { text: String(value) });
  return { ok: true, selector, inserted: String(value) };
}

async function waitFor(cdp, selector, timeoutMs) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    const found = await cdp.evaluate("Boolean(document.querySelector(" + JSON.stringify(selector) + "))", { awaitPromise: false });
    if (found) return { ok: true, selector };
    await new Promise((r) => setTimeout(r, 150));
  }
  return { ok: false, selector, timeoutMs };
}

const keyMap = {
  Enter: { key: "Enter", code: "Enter", windowsVirtualKeyCode: 13, nativeVirtualKeyCode: 13 },
  Escape: { key: "Escape", code: "Escape", windowsVirtualKeyCode: 27, nativeVirtualKeyCode: 27 },
  Tab: { key: "Tab", code: "Tab", windowsVirtualKeyCode: 9, nativeVirtualKeyCode: 9 },
  Backspace: { key: "Backspace", code: "Backspace", windowsVirtualKeyCode: 8, nativeVirtualKeyCode: 8 },
  ArrowDown: { key: "ArrowDown", code: "ArrowDown", windowsVirtualKeyCode: 40, nativeVirtualKeyCode: 40 },
  ArrowUp: { key: "ArrowUp", code: "ArrowUp", windowsVirtualKeyCode: 38, nativeVirtualKeyCode: 38 },
};

async function main() {
  const opts = parseArgs(process.argv.slice(2));
  const cmd = opts._[0];
  if (!cmd || cmd === "help" || opts.help) { usage(); return; }

  if (cmd === "list") {
    const targets = await listTargets(Number(opts.port || DEFAULT_PORT));
    console.log(JSON.stringify(targets.map((t) => ({
      id: t.id, type: t.type, title: t.title, url: t.url, ws: t.webSocketDebuggerUrl,
    })), null, 2));
    return;
  }

  const pair = await connect(opts);
  const cdp = pair.cdp;
  try {
    if (cmd === "eval") {
      if (typeof opts.js !== "string") throw new Error("eval requires --js <expression>");
      const value = await cdp.evaluate(opts.js);
      console.log(JSON.stringify(value, null, 2));
    } else if (cmd === "click") {
      if (typeof opts.text !== "string") throw new Error("click requires --text <text>");
      const result = await clickByText(cdp, opts.text);
      console.log(JSON.stringify(result, null, 2));
      if (!result.ok) process.exitCode = 2;
    } else if (cmd === "type") {
      if (typeof opts.selector !== "string") throw new Error("type requires --selector <css>");
      if (typeof opts.value !== "string") throw new Error("type requires --value <text>");
      const result = await typeInto(cdp, opts.selector, opts.value);
      console.log(JSON.stringify(result, null, 2));
      if (!result.ok) process.exitCode = 2;
    } else if (cmd === "wait") {
      if (typeof opts.selector !== "string") throw new Error("wait requires --selector <css>");
      const result = await waitFor(cdp, opts.selector, Number(opts.timeout || 10000));
      console.log(JSON.stringify(result, null, 2));
      if (!result.ok) process.exitCode = 2;
    } else if (cmd === "key") {
      const name = String(opts.key || "Enter");
      const k = keyMap[name];
      if (!k) throw new Error("Unsupported key: " + name);
      await cdp.send("Input.dispatchKeyEvent", { type: "keyDown", ...k });
      await cdp.send("Input.dispatchKeyEvent", { type: "keyUp", ...k });
      console.log(JSON.stringify({ ok: true, key: name }));
    } else if (cmd === "shot") {
      if (typeof opts.out !== "string") throw new Error("shot requires --out <png>");
      const wait = Number(opts.wait == null ? 1000 : opts.wait);
      if (wait > 0) await new Promise((r) => setTimeout(r, wait));
      const res = await cdp.send("Page.captureScreenshot", {
        format: "png",
        fromSurface: true,
        captureBeyondViewport: Boolean(opts.full),
      });
      const out = path.resolve(ROOT, opts.out);
      fs.mkdirSync(path.dirname(out), { recursive: true });
      fs.writeFileSync(out, Buffer.from(res.data, "base64"));
      const st = fs.statSync(out);
      console.log(JSON.stringify({
        ok: true,
        out,
        bytes: st.size,
        target: { id: pair.target.id, title: pair.target.title, url: pair.target.url },
      }, null, 2));
    } else {
      usage();
      throw new Error("Unknown command: " + cmd);
    }
  } finally {
    cdp.close();
  }
}

main().catch((err) => {
  console.error((err && err.stack) || (err && err.message) || String(err));
  process.exitCode = 1;
});
