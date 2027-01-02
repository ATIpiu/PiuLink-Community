#!/usr/bin/env node
'use strict';

const fs = require('fs');
const os = require('os');
const path = require('path');
const http = require('http');
const net = require('net');
const tls = require('tls');
const crypto = require('crypto');
const zlib = require('zlib');
const readline = require('readline');
const { spawn } = require('child_process');

let WebSocket;
try {
  WebSocket = require('ws');
} catch {
  const fallback = path.join(__dirname, 'node_modules', 'ws');
  WebSocket = require(fallback);
}

function parsePort(raw, name) {
  if (raw === undefined || raw === null || raw === '') return null;
  if (!/^\d+$/.test(String(raw).trim())) {
    throw new Error(`Invalid ${name}: ${raw}`);
  }
  const n = Number(raw);
  if (!Number.isInteger(n) || n < 1 || n > 65535) {
    throw new Error(`${name} out of range (1..65535): ${raw}`);
  }
  return n;
}

const DEFAULT_URL = process.env.PIULINK_MC_URL || 'wss://piulink.atipiu.org';
const DEFAULT_USER = process.env.PIULINK_MC_USER || 'operator';
const PASS_FILE = process.env.PIULINK_MC_PASS_FILE || '';
let DAEMON_PORT = parsePort(process.env.PIULINK_MC_PORT, 'PIULINK_MC_PORT') || 18923;

function daemonTokenPath() {
  return path.join(os.tmpdir(), `piulink-mc-shell-${DAEMON_PORT}.token`);
}

function readDaemonToken() {
  if (process.env.PIULINK_MC_DAEMON_TOKEN) return process.env.PIULINK_MC_DAEMON_TOKEN.trim();
  return fs.readFileSync(daemonTokenPath(), 'utf8').trim();
}

function timingSafeStrEq(a, b) {
  if (typeof a !== 'string' || typeof b !== 'string') return false;
  const ab = Buffer.from(a, 'utf8');
  const bb = Buffer.from(b, 'utf8');
  if (ab.length !== bb.length) return false;
  return crypto.timingSafeEqual(ab, bb);
}

function verifyPinnedPeerCert(cert, pinHex) {
  if (!cert || !cert.raw || cert.raw.length === 0) {
    return new Error('Missing peer certificate for TLS pin verification');
  }
  let x509;
  try {
    x509 = new crypto.X509Certificate(cert.raw);
  } catch (e) {
    return new Error(`Malformed peer X.509 certificate: ${e.message}`);
  }
  const notBefore = Date.parse(x509.validFrom);
  const notAfter = Date.parse(x509.validTo);
  const now = Date.now();
  if (!Number.isFinite(notBefore) || !Number.isFinite(notAfter) || now < notBefore || now > notAfter) {
    return new Error(`Peer certificate outside validity window (${x509.validFrom} .. ${x509.validTo})`);
  }
  if (!x509.publicKey) {
    return new Error('Peer certificate missing valid public key');
  }
  const actual = crypto.createHash('sha256').update(cert.raw).digest('hex');
  if (!timingSafeStrEq(actual, pinHex)) {
    return new Error(`TLS certificate SHA-256 pin mismatch: got ${actual}`);
  }
  return null;
}

function wsTlsOptions(extra = {}) {
  const opts = { ...extra, rejectUnauthorized: true };
  if (process.env.PIULINK_MC_CA_FILE) {
    opts.ca = fs.readFileSync(process.env.PIULINK_MC_CA_FILE);
  }
  const pinHex = (process.env.PIULINK_MC_PIN_SHA256 || '').replace(/[:\s]/g, '').toLowerCase();
  if (pinHex) {
    if (!/^[0-9a-f]{64}$/.test(pinHex)) {
      throw new Error('PIULINK_MC_PIN_SHA256 must be a 64-character hex SHA-256 digest');
    }
    if (opts.ca) {
      opts.checkServerIdentity = (host, cert) => {
        const defaultErr = tls.checkServerIdentity(host, cert);
        if (defaultErr) return defaultErr;
        return verifyPinnedPeerCert(cert, pinHex) || undefined;
      };
    } else {
      // Do NOT rely on checkServerIdentity with rejectUnauthorized: false, because
      // Node.js skips/ignores checkServerIdentity errors when chain verification fails.
      // Instead, verify pin + X.509 validity explicitly inside createConnection on
      // secureConnect before handing the socket back to http.ClientRequest/ws.
      opts.createConnection = (connOpts, oncreate) => {
        const tlsOpts = { ...connOpts, rejectUnauthorized: false };
        delete tlsOpts.createConnection;
        delete tlsOpts.agent;
        tlsOpts.path = undefined;
        if (!tlsOpts.servername && tlsOpts.servername !== '') {
          tlsOpts.servername = net.isIP(tlsOpts.host) ? '' : tlsOpts.host;
        }
        const sock = tls.connect(tlsOpts);
        let settled = false;
        const fail = (err) => {
          if (settled) return;
          settled = true;
          sock.destroy(err);
          if (typeof oncreate === 'function') oncreate(err);
        };
        sock.once('error', fail);
        sock.once('secureConnect', () => {
          if (settled) return;
          const cert = sock.getPeerCertificate(false);
          const err = verifyPinnedPeerCert(cert, pinHex);
          if (err) {
            fail(err);
            return;
          }
          settled = true;
          sock.removeListener('error', fail);
          if (typeof oncreate === 'function') oncreate(null, sock);
        });
        return typeof oncreate === 'function' ? undefined : sock;
      };
    }
  }
  return opts;
}

function getPass() {
  if (process.env.PIULINK_MC_PASS) return process.env.PIULINK_MC_PASS.trim();
  if (!PASS_FILE) {
    throw new Error('Set PIULINK_MC_PASS or PIULINK_MC_PASS_FILE before invoking mc-shell.js');
  }
  return fs.readFileSync(PASS_FILE, 'utf8').trim();
}

function psBase64Utf8(str) {
  if (typeof str !== 'string' || /[\r\n\0]/.test(str)) {
    throw new Error('Invalid control characters in remotePath');
  }
  return `[Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('${Buffer.from(str, 'utf8').toString('base64')}'))`;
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
    const ws = new WebSocket(DEFAULT_URL + '/control.ashx', wsTlsOptions({
      headers: { 'x-meshauth': authHeader() }
    }));
    const timer = setTimeout(() => { ws.close(); reject(new Error('Timeout listing devices')); }, 10000);
    ws.on('open', () => ws.send(JSON.stringify({ action: 'nodes' })));
    ws.on('message', (raw) => {
      let msg;
      try {
        msg = JSON.parse(raw.toString());
      } catch {
        return;
      }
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
    let token;
    try {
      token = readDaemonToken();
    } catch (e) {
      reject(e);
      return;
    }
    const headers = { Authorization: `Bearer ${token}` };
    if (body) headers['Content-Type'] = 'application/json';
    const req = http.request({
      hostname: '127.0.0.1',
      port: DAEMON_PORT,
      path: reqPath,
      method,
      headers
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

function findPiulinkDirectBin() {
  const candidates = [
    process.env.PIULINK_DIRECT_BIN,
    path.resolve(__dirname, '..', 'work', '.rust-target-cache', 'tunnel', 'release', 'piulink-direct.exe'),
    path.resolve(__dirname, '..', 'target', 'release', 'piulink-direct.exe'),
  ].filter(Boolean);
  return candidates.find((p) => fs.existsSync(p)) || null;
}

function p2pHttp(port, token, method, reqPath, bodyBuf, timeoutMs = 15000) {
  return new Promise((resolve, reject) => {
    const headers = { Authorization: `Bearer ${token}` };
    if (bodyBuf) headers['Content-Length'] = Buffer.byteLength(bodyBuf);
    const req = http.request({
      hostname: '127.0.0.1',
      port,
      path: reqPath,
      method,
      headers,
      timeout: timeoutMs,
    }, (res) => {
      const chunks = [];
      res.on('data', (c) => chunks.push(c));
      res.on('end', () => {
        const buf = Buffer.concat(chunks);
        resolve({ status: res.statusCode, headers: res.headers, buf });
      });
    });
    req.on('timeout', () => { req.destroy(new Error('P2P HTTP timeout')); });
    req.on('error', reject);
    if (bodyBuf) req.write(bodyBuf);
    req.end();
  });
}

function sha256File(filePath) {
  const h = crypto.createHash('sha256');
  h.update(fs.readFileSync(filePath));
  return h.digest('hex');
}

function runDaemon(nodeId, shellType) {
  const proto = shellType === 'cmd' ? 1 : 6;
  const MAX_OUTPUT_BUF = 4 * 1024 * 1024;
  let outputBuf = '';
  let outputTruncated = false;
  function appendOutput(chunk) {
    if (!chunk) return;
    if (outputBuf.length >= MAX_OUTPUT_BUF) {
      outputTruncated = true;
      return;
    }
    const remaining = MAX_OUTPUT_BUF - outputBuf.length;
    if (chunk.length > remaining) {
      outputBuf += chunk.slice(0, remaining);
      outputTruncated = true;
    } else {
      outputBuf += chunk;
    }
  }
  function drainOutput() {
    const out = outputTruncated ? `${outputBuf}\n...[output truncated at 4 MiB limit]` : outputBuf;
    outputBuf = '';
    outputTruncated = false;
    return out;
  }
  let tunnelReady = false;
  let tunnelClosed = false;
  let closeReason = '';
  let tws = null;
  let ctrlWs = null;
  let relayQueue = Promise.resolve();

  let p2pReady = false;
  let p2pPort = 0;
  let p2pToken = '';
  let p2pPeer = null;
  let p2pState = 'idle';
  let p2pChild = null;
  let p2pStarted = false;

  function execOverRelay(cmdText, timeoutMs = 15000) {
    const run = () => new Promise(async (resolve, reject) => {
      if (!tunnelReady || tunnelClosed || !tws) {
        return reject(new Error(closeReason || 'Tunnel not ready'));
      }
      const marker = '__PIULINK_DONE_' + crypto.randomBytes(16).toString('hex') + '__';
      drainOutput();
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
          drainOutput();
          return resolve({ ok: true, output: clean, transport: 'relay' });
        }
        await new Promise((r) => setTimeout(r, 120));
      }
      const partial = drainOutput();
      resolve({ ok: !tunnelClosed, timeout: !tunnelClosed, closed: tunnelClosed, output: partial, transport: 'relay' });
    });
    const next = relayQueue.then(run, run);
    relayQueue = next.catch(() => {});
    return next;
  }

  async function startP2pUpgrade() {
    if (p2pStarted || shellType !== 'ps') return;
    p2pStarted = true;
    const directBin = findPiulinkDirectBin();
    if (!directBin) {
      p2pState = 'no-direct-bin';
      return;
    }
    p2pState = 'probing';
    try {
      const probeCmd = `$f = @(Get-ChildItem "$env:ProgramData\\PiuLinkAssist\\session-*\\p2p.json" -ErrorAction SilentlyContinue) | Sort-Object LastWriteTime -Descending | Select-Object -First 1; if ($f) { Get-Content $f.FullName -Raw }`;
      const probeRes = await execOverRelay(probeCmd, 8000);
      const rawJson = (probeRes.output || '').split(/\r?\n/).map((s) => s.trim()).find((s) => s.startsWith('{') && s.endsWith('}'));
      if (!rawJson) {
        p2pState = 'remote-no-p2p-service';
        return;
      }
      const desc = JSON.parse(rawJson);
      const port = desc && typeof desc === 'object' ? desc.port : null;
      const token = desc && typeof desc === 'object' ? desc.token : null;
      if (
        !Number.isInteger(port) ||
        port < 1 ||
        port > 65535 ||
        typeof token !== 'string' ||
        !/^[A-Za-z0-9._-]{8,128}$/.test(token)
      ) {
        p2pState = 'invalid-descriptor';
        return;
      }
      p2pState = 'punching';
      const child = spawn(directBin, ['--assist-p2p'], {
        stdio: ['pipe', 'pipe', 'pipe'],
        windowsHide: true,
      });
      p2pChild = child;
      const rl = readline.createInterface({ input: child.stdout });
      const nextMsg = () => new Promise((resolve, reject) => {
        let settled = false;
        const cleanup = () => {
          clearTimeout(timer);
          rl.removeListener('line', onLine);
          child.removeListener('exit', onExit);
        };
        const onLine = (line) => {
          if (settled) return;
          settled = true;
          cleanup();
          try { resolve(JSON.parse(line)); }
          catch (e) { reject(e); }
        };
        const onExit = (code) => {
          if (settled) return;
          settled = true;
          cleanup();
          reject(new Error(`P2P helper exited (${code})`));
        };
        const timer = setTimeout(() => {
          if (settled) return;
          settled = true;
          cleanup();
          reject(new Error('P2P helper timeout'));
        }, 15000);
        rl.once('line', onLine);
        child.once('exit', onExit);
      });

      const localOffer = await nextMsg();
      if (localOffer.type !== 'offer') {
        throw new Error('Expected local offer');
      }
      const offerPayload = Buffer.from(JSON.stringify({
        candidates: localOffer.candidates,
        fingerprint: localOffer.fingerprint,
        secret: localOffer.secret,
      })).toString('base64');
      if (!/^[A-Za-z0-9+/=]+$/.test(offerPayload)) {
        throw new Error('Invalid offer payload encoding');
      }

      const startCmd = `$f = @(Get-ChildItem "$env:ProgramData\\PiuLinkAssist\\session-*\\p2p.json" -ErrorAction SilentlyContinue) | Sort-Object LastWriteTime -Descending | Select-Object -First 1; if (-not $f) { throw 'Missing p2p.json' }; $d = Get-Content -LiteralPath $f.FullName -Raw | ConvertFrom-Json; $b = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('${offerPayload}')); Invoke-RestMethod -Uri ("http://127.0.0.1:{0}/p2p/start" -f [int]$d.port) -Method Post -Headers @{Authorization=("Bearer " + $d.token)} -ContentType "application/json" -Body $b | ConvertTo-Json -Compress`;
      const startRes = await execOverRelay(startCmd, 12000);
      const replyLine = (startRes.output || '').split(/\r?\n/).map((s) => s.trim()).find((s) => s.startsWith('{') && s.endsWith('}'));
      if (!replyLine) {
        throw new Error('No /p2p/start reply');
      }
      const peerOffer = JSON.parse(replyLine);
      if (!peerOffer.ok) {
        throw new Error(peerOffer.error || 'Remote /p2p/start failed');
      }
      child.stdin.write(JSON.stringify({
        candidates: peerOffer.candidates,
        fingerprint: peerOffer.fingerprint,
        secret: localOffer.secret,
      }) + '\n');

      const readyMsg = await nextMsg();
      if (readyMsg.type !== 'ready' || !readyMsg.localPort) {
        throw new Error('P2P did not become ready');
      }
      const health = await p2pHttp(readyMsg.localPort, token, 'GET', '/health', null, 3000);
      if (health.status !== 200) {
        throw new Error(`P2P health HTTP ${health.status}`);
      }
      p2pPort = readyMsg.localPort;
      p2pToken = token;
      p2pPeer = readyMsg.peer || null;
      p2pReady = true;
      p2pState = 'connected';
      child.on('exit', () => {
        p2pReady = false;
        p2pState = 'disconnected';
      });
    } catch (e) {
      p2pReady = false;
      p2pState = 'fallback-relay: ' + (e && e.message ? e.message : String(e));
      try { if (p2pChild) p2pChild.kill(); } catch {}
      p2pChild = null;
    }
  }

  ctrlWs = new WebSocket(DEFAULT_URL + '/control.ashx', wsTlsOptions({
    headers: { 'x-meshauth': authHeader() }
  }));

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
    let msg;
    try {
      msg = JSON.parse(raw.toString());
    } catch {
      return;
    }
    if (msg.action === 'authcookie') {
      const tid = crypto.randomBytes(6).toString('hex');
      ctrlWs.send(JSON.stringify({
        action: 'msg',
        nodeid: nodeId,
        type: 'tunnel',
        usage: 1,
        value: `*/meshrelay.ashx?p=${proto}&nodeid=${encodeURIComponent(nodeId)}&id=${tid}&rauth=${msg.rcookie}`,
        responseid: 'mc-shell'
      }));
      const tUrl = `${DEFAULT_URL}/meshrelay.ashx?browser=1&p=${proto}&nodeid=${encodeURIComponent(nodeId)}&id=${tid}&auth=${msg.cookie}`;
      tws = new WebSocket(tUrl, wsTlsOptions());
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
              appendOutput(`[consent] ${c.msg}\n`);
            }
          } catch {}
          return;
        }
        const wasReady = tunnelReady;
        tunnelReady = true;
        appendOutput(s);
        if (!wasReady) {
          setTimeout(() => { startP2pUpgrade().catch(() => {}); }, 200);
        }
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

  const daemonToken = (process.env.PIULINK_MC_DAEMON_TOKEN || crypto.randomBytes(32).toString('hex')).trim();
  const tokenFile = daemonTokenPath();
  fs.writeFileSync(tokenFile, daemonToken, { mode: 0o600 });
  const cleanupToken = () => {
    try { fs.unlinkSync(tokenFile); } catch {}
  };
  process.on('exit', cleanupToken);

  let exitTimer = null;
  function scheduleExit(delayMs) {
    if (exitTimer) return;
    exitTimer = setTimeout(() => {
      try { if (p2pChild) p2pChild.kill(); } catch {}
      try { server.close(); } catch {}
      process.exit(0);
    }, delayMs);
    if (typeof exitTimer.unref === 'function') exitTimer.unref();
  }

  const MAX_BODY_BYTES = 4 * 1024 * 1024;
  const server = http.createServer((req, res) => {
    res.setHeader('Content-Type', 'application/json');
    const hostHdr = String(req.headers.host || '').trim().toLowerCase();
    const validHost = hostHdr === `127.0.0.1:${DAEMON_PORT}` || hostHdr === `localhost:${DAEMON_PORT}`;
    const secFetchSite = String(req.headers['sec-fetch-site'] || '').trim().toLowerCase();
    if (!validHost || req.headers.origin || req.headers.referer || (secFetchSite && secFetchSite !== 'none')) {
      res.statusCode = 403;
      res.end(JSON.stringify({ ok: false, error: 'Forbidden cross-origin or invalid Host request' }));
      req.destroy();
      return;
    }
    const authHdr = String(req.headers.authorization || '');
    if (!timingSafeStrEq(authHdr, `Bearer ${daemonToken}`)) {
      res.statusCode = 401;
      res.end(JSON.stringify({ ok: false, error: 'Unauthorized' }));
      req.destroy();
      return;
    }
    let body = '';
    let bodyBytes = 0;
    let bodyTooLarge = false;
    req.on('data', (c) => {
      if (bodyTooLarge) return;
      bodyBytes += Buffer.byteLength(c);
      if (bodyBytes > MAX_BODY_BYTES) {
        bodyTooLarge = true;
        res.statusCode = 413;
        res.setHeader('Content-Type', 'application/json');
        res.end(JSON.stringify({ ok: false, error: 'Request body too large' }));
        req.destroy();
        return;
      }
      body += c;
    });
    req.on('end', async () => {
      if (bodyTooLarge) return;
      res.setHeader('Content-Type', 'application/json');
      if (req.url === '/status') {
        res.end(JSON.stringify({
          ready: tunnelReady,
          closed: tunnelClosed,
          reason: closeReason,
          shell: shellType,
          transport: p2pReady ? 'p2p' : 'relay',
          p2pState,
          p2pPeer
        }));
        return;
      }
      if (req.url === '/close') {
        try { if (p2pChild) p2pChild.kill(); } catch {}
        try { if (tws) tws.close(); } catch {}
        try { if (ctrlWs) ctrlWs.close(); } catch {}
        res.end(JSON.stringify({ ok: true }));
        scheduleExit(100);
        return;
      }
      if (req.url === '/interrupt') {
        if (p2pReady) {
          try {
            await p2pHttp(p2pPort, p2pToken, 'POST', '/interrupt', Buffer.from('{}'), 5000);
            res.end(JSON.stringify({ ok: true, output: '', transport: 'p2p' }));
            return;
          } catch {
            p2pReady = false;
            p2pState = 'fallback-relay';
          }
        }
        if (!tunnelReady || tunnelClosed || !tws) {
          res.statusCode = 409;
          res.end(JSON.stringify({ ok: false, error: closeReason || 'Tunnel not ready' }));
          return;
        }
        tws.send(Buffer.from('\x03'));
        await new Promise((r) => setTimeout(r, 600));
        const out = drainOutput();
        res.end(JSON.stringify({ ok: true, output: out, transport: 'relay' }));
        return;
      }
      if ((req.url === '/push' || req.url === '/pull') && shellType !== 'ps') {
        res.statusCode = 400;
        res.end(JSON.stringify({ error: 'File transfer requires a PowerShell session.' }));
        return;
      }
      if (req.url === '/exec') {
        let parsed;
        try {
          parsed = JSON.parse(body || '{}');
        } catch {
          res.statusCode = 400;
          res.end(JSON.stringify({ ok: false, error: 'Invalid JSON body' }));
          return;
        }
        const cmdText = parsed.command || '';
        const timeoutMs = parsed.timeoutMs || 15000;
        if (p2pReady) {
          try {
            const payload = Buffer.from(JSON.stringify({ command: cmdText, timeout_ms: timeoutMs }));
            const p2pRes = await p2pHttp(p2pPort, p2pToken, 'POST', '/exec', payload, timeoutMs + 3000);
            if (p2pRes.status === 200) {
              const j = JSON.parse(p2pRes.buf.toString('utf8'));
              j.transport = 'p2p';
              res.end(JSON.stringify(j));
              return;
            }
            // A failed response does not prove the remote command never ran.
            res.statusCode = 502;
            res.end(JSON.stringify({ error: 'P2P command failed. Check the remote result before retrying.', status: p2pRes.status }));
            return;
          } catch {
            p2pReady = false;
            p2pState = 'fallback-relay';
            res.statusCode = 502;
            res.end(JSON.stringify({ error: 'P2P command result unknown. No automatic retry.' }));
            return;
          }
        }
        try {
          const r = await execOverRelay(cmdText, timeoutMs);
          res.end(JSON.stringify(r));
        } catch (e) {
          res.statusCode = 409;
          res.end(JSON.stringify({ ok: false, error: e.message }));
        }
        return;
      }
      if (req.url === '/push') {
        let parsed;
        try {
          parsed = JSON.parse(body || '{}');
        } catch {
          res.statusCode = 400;
          res.end(JSON.stringify({ ok: false, error: 'Invalid JSON body' }));
          return;
        }
        const localPath = parsed.localPath;
        const remotePath = parsed.remotePath;
        if (!localPath || !remotePath || !fs.existsSync(localPath)) {
          res.statusCode = 400;
          res.end(JSON.stringify({ ok: false, error: 'Invalid localPath or remotePath' }));
          return;
        }
        const localSha = sha256File(localPath);
        if (p2pReady) {
          try {
            const fileBuf = fs.readFileSync(localPath);
            const upRes = await p2pHttp(
              p2pPort,
              p2pToken,
              'POST',
              `/upload?path=${encodeURIComponent(remotePath)}`,
              fileBuf,
              120000
            );
            const j = JSON.parse(upRes.buf.toString('utf8'));
            if (upRes.status === 200 && j.ok && j.sha256 === localSha) {
              res.end(JSON.stringify({ ok: true, transport: 'p2p', bytes: j.bytes, sha256: j.sha256 }));
              return;
            }
            throw new Error(j.error || `upload status ${upRes.status}`);
          } catch {
            p2pReady = false;
            p2pState = 'fallback-relay';
          }
        }
        try {
          const gz = zlib.gzipSync(fs.readFileSync(localPath));
          const b64 = gz.toString('base64');
          const tmpB64 = `$env:TEMP\\pl_push_${crypto.randomBytes(4).toString('hex')}.gz.b64`;
          const rpExpr = psBase64Utf8(remotePath);
          await execOverRelay(`$rp = ${rpExpr}; $d = Split-Path -Parent $rp; if ($d) { New-Item -ItemType Directory -Force -Path $d | Out-Null }; Set-Content -NoNewline -Path "${tmpB64}" -Value ""`, 10000);
          for (let i = 0; i < b64.length; i += 6000) {
            const chunk = b64.slice(i, i + 6000);
            await execOverRelay(`Add-Content -NoNewline -Path "${tmpB64}" -Value '${chunk}'`, 15000);
          }
          const finishCmd = `$rp = ${rpExpr}; $raw = [Convert]::FromBase64String((Get-Content -Raw "${tmpB64}")); Remove-Item -Force "${tmpB64}" -ErrorAction SilentlyContinue; $ms = New-Object IO.MemoryStream(,$raw); $gz = New-Object IO.Compression.GzipStream($ms,[IO.Compression.CompressionMode]::Decompress); $fs = [IO.File]::Create($rp); $gz.CopyTo($fs); $fs.Close(); $gz.Close(); $ms.Close(); (Get-FileHash -LiteralPath $rp -Algorithm SHA256).Hash.ToLowerInvariant()`;
          const fRes = await execOverRelay(finishCmd, 30000);
          const remoteSha = (fRes.output || '').trim().split(/\r?\n/).pop().trim();
          res.end(JSON.stringify({ ok: remoteSha === localSha, transport: 'relay', bytes: fs.statSync(localPath).size, sha256: remoteSha }));
        } catch (e) {
          res.statusCode = 500;
          res.end(JSON.stringify({ ok: false, error: e.message }));
        }
        return;
      }
      if (req.url === '/pull') {
        let parsed;
        try {
          parsed = JSON.parse(body || '{}');
        } catch {
          res.statusCode = 400;
          res.end(JSON.stringify({ ok: false, error: 'Invalid JSON body' }));
          return;
        }
        const remotePath = parsed.remotePath;
        const localPath = parsed.localPath;
        if (!remotePath || !localPath) {
          res.statusCode = 400;
          res.end(JSON.stringify({ ok: false, error: 'Missing remotePath or localPath' }));
          return;
        }
        if (p2pReady) {
          try {
            const dlRes = await p2pHttp(
              p2pPort,
              p2pToken,
              'GET',
              `/download?path=${encodeURIComponent(remotePath)}`,
              null,
              120000
            );
            if (dlRes.status === 200) {
              const remoteSha = String(dlRes.headers['x-sha256'] || '').trim().toLowerCase();
              if (!/^[0-9a-f]{64}$/.test(remoteSha)) {
                throw new Error('Missing or invalid x-sha256 digest from peer');
              }
              const actualSha = crypto.createHash('sha256').update(dlRes.buf).digest('hex');
              if (!timingSafeStrEq(remoteSha, actualSha)) {
                throw new Error(`P2P download SHA-256 mismatch (expected ${remoteSha}, got ${actualSha})`);
              }
              fs.mkdirSync(path.dirname(path.resolve(localPath)), { recursive: true });
              fs.writeFileSync(localPath, dlRes.buf);
              res.end(JSON.stringify({ ok: true, transport: 'p2p', bytes: dlRes.buf.length, sha256: actualSha }));
              return;
            }
          } catch {
            p2pReady = false;
            p2pState = 'fallback-relay';
          }
        }
        try {
          const rpExpr = psBase64Utf8(remotePath);
          const pullCmd = `$rp = ${rpExpr}; $b = [IO.File]::ReadAllBytes($rp); $ms = New-Object IO.MemoryStream; $gz = New-Object IO.Compression.GzipStream($ms,[IO.Compression.CompressionMode]::Compress,$true); $gz.Write($b,0,$b.Length); $gz.Close(); [Convert]::ToBase64String($ms.ToArray())`;
          const pRes = await execOverRelay(pullCmd, 60000);
          const b64 = (pRes.output || '').replace(/\s+/g, '');
          const raw = zlib.gunzipSync(Buffer.from(b64, 'base64'), { maxOutputLength: 64 * 1024 * 1024 });
          fs.mkdirSync(path.dirname(path.resolve(localPath)), { recursive: true });
          fs.writeFileSync(localPath, raw);
          res.end(JSON.stringify({ ok: true, transport: 'relay', bytes: raw.length, sha256: sha256File(localPath) }));
        } catch (e) {
          res.statusCode = 500;
          res.end(JSON.stringify({ ok: false, error: e.message }));
        }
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
  const closePoll = setInterval(() => {
    if (tunnelClosed) {
      clearInterval(closePoll);
      scheduleExit(5000);
    }
  }, 1000);
  if (typeof closePoll.unref === 'function') closePoll.unref();
}

async function main() {
  const { cmd, opts } = parseArgs(process.argv);
  if (opts.port) DAEMON_PORT = parsePort(opts.port, '--port');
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
          console.log(JSON.stringify({
            ok: true,
            shell: st.json.shell,
            status: 'OPENED',
            transport: st.json.transport || 'relay',
            p2pState: st.json.p2pState,
            p2pPeer: st.json.p2pPeer || null
          }));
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
    const child = spawn(process.execPath, [__filename, '__daemon', '--id', nodeId, '--shell', shell, '--port', String(DAEMON_PORT)], {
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
  if (cmd === 'status') {
    const st = await httpRequest('GET', '/status');
    console.log(JSON.stringify(st.json || st));
    return;
  }
  if (cmd === 'push') {
    const localPath = opts._[0] || opts.local;
    const remotePath = opts._[1] || opts.remote;
    if (!localPath || !remotePath) { console.error('Usage: node mc-shell.js push <local> <remote>'); process.exit(1); }
    const res = await httpRequest('POST', '/push', { localPath, remotePath });
    console.log(JSON.stringify(res.json || res));
    if (!res.json || !res.json.ok) process.exit(1);
    return;
  }
  if (cmd === 'pull') {
    const remotePath = opts._[0] || opts.remote;
    const localPath = opts._[1] || opts.local;
    if (!remotePath || !localPath) { console.error('Usage: node mc-shell.js pull <remote> <local>'); process.exit(1); }
    const res = await httpRequest('POST', '/pull', { remotePath, localPath });
    console.log(JSON.stringify(res.json || res));
    if (!res.json || !res.json.ok) process.exit(1);
    return;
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
  console.log('Usage: node mc-shell.js <devices|open|status|exec|push|pull|interrupt|close>');
}

if (require.main === module) {
  main().catch((e) => { console.error(e.message); process.exit(1); });
} else {
  module.exports = { wsTlsOptions, verifyPinnedPeerCert, timingSafeStrEq };
}
