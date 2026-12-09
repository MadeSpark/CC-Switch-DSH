#!/usr/bin/env node
// Stop only the CC Switch process tree started by start-app.mjs.
import fs from "node:fs";
import process from "node:process";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import path from "node:path";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const PID_FILE = path.join(HERE, "app.pid.json");

function sleep(ms) { return new Promise((resolve) => setTimeout(resolve, ms)); }

async function portReady(port) {
  try {
    const res = await fetch("http://127.0.0.1:" + port + "/json/list", {
      signal: AbortSignal.timeout(1200),
    });
    return res.ok;
  } catch (e) {
    return false;
  }
}

async function main() {
  if (!fs.existsSync(PID_FILE)) {
    console.log(JSON.stringify({ ok: true, stopped: false, reason: "no app.pid.json" }));
    return;
  }
  const state = JSON.parse(fs.readFileSync(PID_FILE, "utf8"));
  const r = spawnSync("taskkill", ["/PID", String(state.pid), "/T", "/F"], {
    encoding: "utf8",
    windowsHide: true,
  });
  const text = (r.stdout || "") + (r.stderr || "");
  const ok = r.status === 0 || /not found|没有运行|not running/i.test(text);
  console.log(JSON.stringify({
    ok,
    pid: state.pid,
    taskkillExit: r.status,
    stdout: (r.stdout || "").trim(),
    stderr: (r.stderr || "").trim(),
  }, null, 2));
  for (let i = 0; i < 20; i++) {
    if (!(await portReady(state.port || 9222))) break;
    await sleep(250);
  }
  console.log(JSON.stringify({
    port: state.port || 9222,
    cdpStillListening: await portReady(state.port || 9222),
  }));
}

main().catch((err) => {
  console.error((err && err.stack) || (err && err.message) || String(err));
  process.exitCode = 1;
});
