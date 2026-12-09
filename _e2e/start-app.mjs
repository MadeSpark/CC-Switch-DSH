#!/usr/bin/env node
// Start CC Switch with a loopback-only WebView2 CDP endpoint.
// No physical mouse/keyboard APIs are used anywhere in this harness.
import fs from "node:fs";
import path from "node:path";
import process from "node:process";
import { spawn, spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.resolve(HERE, "..");
const PORT = Number(process.env.CDP_PORT || 9222);
const PID_FILE = path.join(HERE, "app.pid.json");
const LOG_FILE = path.join(HERE, "app-launch.log");

function parseArgs(argv) {
  const out = {};
  for (let i = 0; i < argv.length; i++) {
    if (!argv[i].startsWith("--")) continue;
    const key = argv[i].slice(2);
    const val = argv[i + 1];
    if (val == null || val.startsWith("--")) out[key] = true;
    else { out[key] = val; i++; }
  }
  return out;
}

function sleep(ms) { return new Promise((resolve) => setTimeout(resolve, ms)); }

function exeCandidates() {
  return [
    process.env.CCSWITCH_EXE,
    "D:\\Tools\\CCSwitch\\cc-switch.exe",
    path.join(ROOT, "src-tauri", "target", "release", "cc-switch.exe"),
  ].filter(Boolean);
}

function newestMtime(inputs) {
  let newest = 0;
  const stack = inputs.slice();
  while (stack.length) {
    const cur = stack.pop();
    try {
      const st = fs.statSync(cur);
      if (st.isFile()) {
        newest = Math.max(newest, st.mtimeMs);
        continue;
      }
      if (!st.isDirectory()) continue;
      for (const name of fs.readdirSync(cur)) {
        if (name === "target" || name === "node_modules" || name === ".git") continue;
        stack.push(path.join(cur, name));
      }
    } catch (e) {}
  }
  return newest;
}

function findExe() {
  for (const p of exeCandidates()) {
    if (fs.existsSync(p)) return p;
  }
  return null;
}

function isStale(exe) {
  const exeTime = fs.statSync(exe).mtimeMs;
  const inputs = [
    path.join(ROOT, "package.json"),
    path.join(ROOT, "index.html"),
    path.join(ROOT, "vite.config.ts"),
    path.join(ROOT, "tailwind.config.cjs"),
    path.join(ROOT, "src"),
    path.join(ROOT, "src-tauri", "src"),
  ].filter((p) => fs.existsSync(p));
  return newestMtime(inputs) > exeTime + 1000;
}

function runBuild() {
  const script = path.resolve(ROOT, "..", "ccswitch-build.ps1");
  if (!fs.existsSync(script)) {
    throw new Error("Executable is stale/missing and build script was not found: " + script);
  }
  console.error("[start-app] Building with " + script + " -Mode build ...");
  const r = spawnSync("pwsh", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", script, "-Mode", "build"], {
    cwd: ROOT,
    stdio: "inherit",
    windowsHide: true,
  });
  if (r.status !== 0) throw new Error("Build failed with exit code " + r.status);
}

async function targets() {
  const ctrl = new AbortController();
  const timer = setTimeout(() => ctrl.abort(), 2000);
  try {
    const res = await fetch("http://127.0.0.1:" + PORT + "/json/list", { signal: ctrl.signal });
    if (!res.ok) return null;
    const all = await res.json();
    return all.filter((t) => t.type === "page" || t.type === "webview");
  } catch (e) {
    return null;
  } finally {
    clearTimeout(timer);
  }
}

async function main() {
  const opts = parseArgs(process.argv.slice(2));
  fs.mkdirSync(HERE, { recursive: true });

  const already = await targets();
  if (already && already.length) {
    const state = fs.existsSync(PID_FILE) ? JSON.parse(fs.readFileSync(PID_FILE, "utf8")) : null;
    console.log(JSON.stringify({
      ok: true,
      reused: true,
      pid: state ? state.pid : null,
      port: PORT,
      targets: already,
    }, null, 2));
    return;
  }

  let exe = findExe();
  const stale = exe ? isStale(exe) : true;
  if (!exe || stale) {
    console.error("[start-app] exe=" + (exe || "(missing)") + " stale=" + stale);
    if (!opts["no-build"]) runBuild();
    exe = findExe();
  }
  if (!exe) throw new Error("CC Switch executable not found after build.");
  if (opts["no-build"] && isStale(exe)) {
    console.error("[start-app] WARNING: executable appears older than source; continuing because --no-build was given.");
  }

  const browserArgs = "--remote-debugging-port=" + PORT + " --remote-allow-origins=*";
  const env = Object.assign({}, process.env, { WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: browserArgs });
  const log = fs.openSync(LOG_FILE, "a");
  const child = spawn(exe, [], {
    cwd: path.dirname(exe),
    env,
    detached: true,
    stdio: ["ignore", log, log],
    windowsHide: false,
  });
  child.unref();
  fs.writeFileSync(PID_FILE, JSON.stringify({
    pid: child.pid,
    exe,
    port: PORT,
    browserArgs,
    startedAt: new Date().toISOString(),
  }, null, 2));
  fs.closeSync(log);

  console.error("[start-app] pid=" + child.pid + " exe=" + exe);
  console.error("[start-app] WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=" + browserArgs);

  const deadline = Date.now() + 45000;
  while (Date.now() < deadline) {
    await sleep(500);
    const list = await targets();
    if (list && list.length) {
      console.log(JSON.stringify({
        ok: true,
        reused: false,
        pid: child.pid,
        exe,
        port: PORT,
        targets: list,
      }, null, 2));
      return;
    }
  }
  throw new Error("Timed out waiting for CDP on " + PORT + ". See " + LOG_FILE);
}

main().catch((err) => {
  console.error((err && err.stack) || (err && err.message) || String(err));
  process.exitCode = 1;
});
