#!/usr/bin/env node
'use strict';

const fs = require('fs');
const path = require('path');
const http = require('http');
const crypto = require('crypto');
const { spawn } = require('child_process');

let WebSocket;
try {
  WebSocket = require('ws');
} catch {
  const fallback = path.join(__dirname, 'node_modules', 'ws');
  WebSocket = require(fallback);
}

const DEFAULT_URL = process.env.PIULINK_MC_URL || 'wss://47.93.41.226';
const DEFAULT_USER = process.env.PIULINK_MC_USER || 'operator';
const PASS_FILE = process.env.PIULINK_MC_PASS_FILE ||
  'C:\\Users\\15227\\.gemini\\antigravity\\brain\\80415a0c-586d-4155-93ad-0e140120e68a\\scratch\\op-pass.txt';
let DAEMON_PORT = parseInt(process.env.PIULINK_MC_PORT || '18923', 10);

function getPass() {
  if (process.env.PIULINK_MC_PASS) return process.env.PIULINK_MC_PASS.trim();
  return fs.readFileSync(PASS_FILE, 'utf8').trim();
}

function parseArgs(argv) {
  const cmd = argv[2];
  const opts = { _: [] };
  for (let i = 3; i < argv.length; i++) {
    const a = argv[i];
    if (a.startsWith('--')) {
      const k = a.slice(2);
      const v = (i + 1 < argv.length && !argv[i + 1].startsWith('--')) ? argv[++i] : 'true';
      opts[k] = v;
    } else {
      opts._.push(a);
    }
  }
  return { cmd, opts };
}

function authHeader() {
  return Buffer.from(DEFAULT_USER).toString('base64') + ',' + Buffer.from(getPass()).toString('base64');
}

async function listDevices() {
  return new Promise((resolve, reject) => {
    const ws = new WebSocket(DEFAULT_URL + '/control.ashx', {
      headers: { 'x-meshauth': authHeader() },
      rejectUnauthorized: false
    });
    const timer = setTimeout(() => { ws.close(); reject(new Error('Timeout listing devices')); }, 10000);
    ws.on('open', () => ws.send(JSON.stringify({ action: 'nodes' })));
    ws.on('message', (raw) => {
      const msg = JSON.parse(raw.toString());
      if (msg.action === 'nodes') {
        clearTimeout(timer);
        ws.close();
        const out = [];
        for (const meshid of Object.keys(msg.nodes || {})) {
          for (const n of msg.nodes[meshid]) {
            out.push({
              id: n._id,
              name: n.name,
              ip: n.ip || null,
              online: n.conn === 1,
              agentId: n.agent ? n.agent.id : null
            });
          }
        }
        resolve(out);
      }
    });
    ws.on('error', (err) => { clearTimeout(timer); reject(err); });
  });
}

function httpRequest(method, reqPath, body) {
  return new Promise((resolve, reject) => {
    const req = http.request({
      hostname: '127.0.0.1',
      port: DAEMON_PORT,
      path: reqPath,
      method,
      headers: body ? { 'Content-Type': 'application/json' } : {}
    }, (res) => {
      let data = '';
      res.on('data', (c) => data += c);
      res.on('end', () => {
        try { resolve({ status: res.statusCode, json: JSON.parse(data) }); }
        catch { resolve({ status: res.statusCode, text: data }); }
      });
    });
    req.on('error', reject);
    if (body) req.write(JSON.stringify(body));
    req.end();
  });
}

function runDaemon(nodeId, shellType) {
  const proto = shellType === 'cmd' ? 1 : 6;
  let outputBuf = '';
  let tunnelReady = false;
  let tunnelClosed = false;
  let closeReason = '';
  let tws = null;
  let ctrlWs = null;

  ctrlWs = new WebSocket(DEFAULT_URL + '/control.ashx', {
    headers: { 'x-meshauth': authHeader() },
    rejectUnauthorized: false
  });

  ctrlWs.on('open', () => ctrlWs.send(JSON.stringify({ action: 'authcookie' })));
  ctrlWs.on('error', (e) => {
    tunnelClosed = true;
    closeReason = 'Control websocket error: ' + (e && e.message ? e.message : String(e));
  });
  ctrlWs.on('close', () => {
    if (!tunnelReady) {
      tunnelClosed = true;
      closeReason = closeReason || 'Control websocket closed before tunnel ready';
    }
  });
  ctrlWs.on('message', (raw) => {
    const msg = JSON.parse(raw.toString());
    if (msg.action === 'authcookie') {
      const tid = crypto.randomBytes(6).toString('hex');
      ctrlWs.send(JSON.stringify({
        action: 'msg',
        nodeid: nodeId,
        type: 'tunnel',
        usage: 1,
        value: `*/meshrelay.ashx?p=${proto}&nodeid=${nodeId}&id=${tid}&rauth=${msg.rcookie}`,
        responseid: 'mc-shell'
      }));
      const tUrl = `${DEFAULT_URL}/meshrelay.ashx?browser=1&p=${proto}&nodeid=${encodeURIComponent(nodeId)}&id=${tid}&auth=${msg.cookie}`;
      tws = new WebSocket(tUrl, { rejectUnauthorized: false });
      let state = 0;
      tws.on('message', (d) => {
        const s = d.toString();
        if (state === 0) {
          if (s === 'c' || s === 'cr') {
            state = 1;
            tws.send(JSON.stringify({ ctrlChannel: '102938', type: 'options', cols: 160, rows: 40 }));
            tws.send(String(proto));
          }
          return;
        }
        if (s.startsWith('{"ctrlChannel":"102938"')) {
          try {
            const c = JSON.parse(s);
            if (c.type === 'console' && c.msg) {
              outputBuf += `[consent] ${c.msg}\n`;
            }
          } catch {}
          return;
        }
        tunnelReady = true;
        outputBuf += s;
      });
      tws.on('close', () => {
        tunnelClosed = true;
        closeReason = 'Remote tunnel closed';
      });
      tws.on('error', (e) => {
        tunnelClosed = true;
        closeReason = e.message;
      });
    } else if (msg.action === 'msg' && msg.responseid === 'mc-shell' && msg.result !== 'OK') {
      tunnelClosed = true;
      closeReason = msg.result || 'Unable to route';
    }
  });

  const server = http.createServer((req, res) => {
    let body = '';
    req.on('data', (c) => body += c);
    req.on('end', async () => {
      res.setHeader('Content-Type', 'application/json');
      if (req.url === '/status') {
        res.end(JSON.stringify({ ready: tunnelReady, closed: tunnelClosed, reason: closeReason, shell: shellType }));
        return;
      }
      if (req.url === '/close') {
        try { if (tws) tws.close(); } catch {}
        try { if (ctrlWs) ctrlWs.close(); } catch {}
        res.end(JSON.stringify({ ok: true }));
        setTimeout(() => process.exit(0), 100);
        return;
      }
      if (req.url === '/interrupt') {
        if (!tunnelReady || tunnelClosed || !tws) {
          res.statusCode = 409;
          res.end(JSON.stringify({ ok: false, error: closeReason || 'Tunnel not ready' }));
          return;
        }
        tws.send(Buffer.from('\x03'));
        await new Promise((r) => setTimeout(r, 600));
        const out = outputBuf;
        outputBuf = '';
        res.end(JSON.stringify({ ok: true, output: out }));
        return;
      }
      if (req.url === '/exec') {
        if (!tunnelReady || tunnelClosed || !tws) {
          res.statusCode = 409;
          res.end(JSON.stringify({ ok: false, error: closeReason || 'Tunnel not ready' }));
          return;
        }
        const parsed = JSON.parse(body || '{}');
        const cmdText = parsed.command || '';
        const timeoutMs = parsed.timeoutMs || 15000;
        const marker = '__PIULINK_DONE_' + crypto.randomBytes(4).toString('hex') + '__';
        outputBuf = '';
        const wrapped = shellType === 'cmd'
          ? `${cmdText}\r\necho ${marker}\r\n`
          : `${cmdText}\r\nWrite-Output "${marker}"\r\n`;
        tws.send(Buffer.from(wrapped, 'utf8'));

        const start = Date.now();
        while (Date.now() - start < timeoutMs) {
          if (tunnelClosed) break;
          const plain = outputBuf.replace(/\x1b\[[0-9;?]*[a-zA-Z]|\x1b\][^\x07]*\x07/g, '');
          const lines = plain.split(/\r?\n/);
          const doneLineIdx = lines.findIndex((l) => l.trim() === marker);
          if (doneLineIdx >= 0) {
            const clean = lines.slice(0, doneLineIdx).join('\n');
            outputBuf = '';
            res.end(JSON.stringify({ ok: true, output: clean }));
            return;
          }
          await new Promise((r) => setTimeout(r, 150));
        }
        const partial = outputBuf;
        outputBuf = '';
        res.end(JSON.stringify({ ok: !tunnelClosed, timeout: !tunnelClosed, closed: tunnelClosed, output: partial }));
        return;
      }
      res.statusCode = 404;
      res.end(JSON.stringify({ ok: false, error: 'Not found' }));
    });
  });

  server.on('error', (e) => {
    console.error('mc-shell daemon listen error:', e && e.message ? e.message : e);
    process.exit(1);
  });
  server.listen(DAEMON_PORT, '127.0.0.1');
  setInterval(() => {
    if (tunnelClosed && server.listening) {
      setTimeout(() => process.exit(0), 5000);
    }
  }, 1000);
}

async function main() {
  const { cmd, opts } = parseArgs(process.argv);
  if (opts.port) DAEMON_PORT = parseInt(opts.port, 10);
  if (cmd === 'devices') {
    const devs = await listDevices();
    console.log(JSON.stringify(devs, null, 2));
    return;
  }
  if (cmd === '__daemon') {
    runDaemon(opts.id, opts.shell || 'ps');
    return;
  }
  if (cmd === 'wait-ready') {
    const deadline = Date.now() + 65000;
    while (Date.now() < deadline) {
      await new Promise((r) => setTimeout(r, 400));
      try {
        const st = await httpRequest('GET', '/status');
        if (st.json && st.json.ready) {
          console.log(JSON.stringify({ ok: true, shell: st.json.shell, status: 'OPENED' }));
          return;
        }
        if (st.json && st.json.closed) {
          console.log(JSON.stringify({ ok: false, status: 'CLOSED', reason: st.json.reason }));
          process.exit(1);
        }
      } catch {}
    }
    console.log(JSON.stringify({ ok: false, status: 'TIMEOUT_WAITING_FOR_CONSENT' }));
    process.exit(1);
  }
  if (cmd === 'open') {
    const nodeId = opts.id;
    const shell = opts.shell || 'ps';
    if (!nodeId) { console.error('Missing --id'); process.exit(1); }
    try {
      await httpRequest('POST', '/close');
      await new Promise((r) => setTimeout(r, 200));
    } catch {}
    const child = spawn(process.execPath, [__filename, '__daemon', '--id', nodeId, '--shell', shell], {
      detached: true,
      stdio: 'ignore',
      windowsHide: true
    });
    child.unref();

    const deadline = Date.now() + 65000;
    while (Date.now() < deadline) {
      await new Promise((r) => setTimeout(r, 500));
      try {
        const st = await httpRequest('GET', '/status');
        if (st.json && st.json.ready) {
          console.log(JSON.stringify({ ok: true, shell, status: 'OPENED' }));
          return;
        }
        if (st.json && st.json.closed) {
          console.log(JSON.stringify({ ok: false, status: 'CLOSED', reason: st.json.reason }));
          process.exit(1);
        }
      } catch {}
    }
    console.log(JSON.stringify({ ok: false, status: 'TIMEOUT_WAITING_FOR_CONSENT' }));
    process.exit(1);
  }
  if (cmd === 'exec') {
    const command = opts._[0] || opts.cmd;
    if (!command) { console.error('Missing command'); process.exit(1); }
    const res = await httpRequest('POST', '/exec', { command, timeoutMs: parseInt(opts.timeout || '15000', 10) });
    if (res.json && res.json.output !== undefined) {
      process.stdout.write(res.json.output + '\n');
    } else {
      console.error(JSON.stringify(res));
      process.exit(1);
    }
    return;
  }
  if (cmd === 'interrupt') {
    const res = await httpRequest('POST', '/interrupt');
    console.log(JSON.stringify(res.json || res));
    return;
  }
  if (cmd === 'close') {
    try {
      const res = await httpRequest('POST', '/close');
      console.log(JSON.stringify(res.json || res));
    } catch {
      console.log(JSON.stringify({ ok: true, status: 'NOT_RUNNING' }));
    }
    return;
  }
  console.log('Usage: node mc-shell.js <devices|open|exec|interrupt|close>');
}

main().catch((e) => { console.error(e.message); process.exit(1); });
