#!/usr/bin/env node
'use strict';

const assert = require('assert');
const crypto = require('crypto');
const https = require('https');
const WebSocket = require('./node_modules/ws');
const { wsTlsOptions } = require('./mc-shell.js');

function derLen(len) {
  if (len < 128) return Buffer.from([len]);
  const bytes = [];
  let n = len;
  while (n > 0) {
    bytes.unshift(n & 0xff);
    n >>= 8;
  }
  return Buffer.from([0x80 | bytes.length, ...bytes]);
}

function derTag(tag, content) {
  const buf = Buffer.isBuffer(content) ? content : Buffer.concat(content);
  return Buffer.concat([Buffer.from([tag]), derLen(buf.length), buf]);
}

function derOid(oidNums) {
  const out = [oidNums[0] * 40 + oidNums[1]];
  for (let i = 2; i < oidNums.length; i++) {
    let val = oidNums[i];
    const parts = [val & 0x7f];
    val >>= 7;
    while (val > 0) {
      parts.unshift(0x80 | (val & 0x7f));
      val >>= 7;
    }
    out.push(...parts);
  }
  return derTag(0x06, Buffer.from(out));
}

function derUtcTime(date) {
  const pad = (n) => String(n).padStart(2, '0');
  const yy = pad(date.getUTCFullYear() % 100);
  const mm = pad(date.getUTCMonth() + 1);
  const dd = pad(date.getUTCDate());
  const hh = pad(date.getUTCHours());
  const mi = pad(date.getUTCMinutes());
  const ss = pad(date.getUTCSeconds());
  return derTag(0x17, Buffer.from(`${yy}${mm}${dd}${hh}${mi}${ss}Z`, 'ascii'));
}

function derBitString(buf) {
  return derTag(0x03, Buffer.concat([Buffer.from([0x00]), buf]));
}

function makeSelfSignedCert(notBefore, notAfter) {
  const { publicKey, privateKey } = crypto.generateKeyPairSync('ec', {
    namedCurve: 'prime256v1',
  });
  const spki = publicKey.export({ type: 'spki', format: 'der' });
  const keyPem = privateKey.export({ type: 'pkcs8', format: 'pem' });

  // ecdsa-with-SHA256 OID: 1.2.840.10045.4.3.2
  const sigAlg = derTag(0x30, [derOid([1, 2, 840, 10045, 4, 3, 2])]);
  // CN=127.0.0.1
  const cnAttr = derTag(0x30, [
    derOid([2, 5, 4, 3]),
    derTag(0x0c, Buffer.from('127.0.0.1', 'utf8')),
  ]);
  const name = derTag(0x30, [derTag(0x31, [cnAttr])]);
  const validity = derTag(0x30, [derUtcTime(notBefore), derUtcTime(notAfter)]);
  const version = derTag(0xa0, [derTag(0x02, Buffer.from([0x02]))]);
  const serial = derTag(0x02, Buffer.from([0x01]));

  // BasicConstraints CA:FALSE + SAN IP 127.0.0.1
  const extBasic = derTag(0x30, [
    derOid([2, 5, 29, 19]),
    derTag(0x04, derTag(0x30, [])),
  ]);
  const extSan = derTag(0x30, [
    derOid([2, 5, 29, 17]),
    derTag(0x04, derTag(0x30, [derTag(0x87, Buffer.from([127, 0, 0, 1]))])),
  ]);
  const extensions = derTag(0xa3, [derTag(0x30, [extBasic, extSan])]);

  const tbs = derTag(0x30, [version, serial, sigAlg, name, validity, name, spki, extensions]);
  const sig = crypto.sign('sha256', tbs, privateKey);
  const certDer = derTag(0x30, [tbs, sigAlg, derBitString(sig)]);
  const b64 = certDer.toString('base64').match(/.{1,64}/g).join('\n');
  const certPem = `-----BEGIN CERTIFICATE-----\n${b64}\n-----END CERTIFICATE-----\n`;
  const sha256 = crypto.createHash('sha256').update(certDer).digest('hex');
  return { certPem, keyPem, sha256, certDer };
}

function startWssServer(certPem, keyPem) {
  let receivedUpgradeRequests = 0;
  const server = https.createServer({ cert: certPem, key: keyPem });
  const wss = new WebSocket.Server({ noServer: true });
  server.on('upgrade', (req, socket, head) => {
    receivedUpgradeRequests++;
    wss.handleUpgrade(req, socket, head, (ws) => {
      ws.on('message', (msg) => ws.send(msg));
    });
  });
  return new Promise((resolve) => {
    server.listen(0, '127.0.0.1', () => {
      resolve({
        port: server.address().port,
        getUpgradeCount: () => receivedUpgradeRequests,
        close: () => new Promise((r) => {
          wss.close();
          server.close(() => r());
        }),
      });
    });
  });
}

function connectExpectSuccess(url, pinHex) {
  return new Promise((resolve, reject) => {
    process.env.PIULINK_MC_PIN_SHA256 = pinHex;
    delete process.env.PIULINK_MC_CA_FILE;
    const ws = new WebSocket(url, wsTlsOptions({
      headers: { 'x-meshauth': 'secret-must-only-go-after-pin' },
    }));
    const timer = setTimeout(() => {
      ws.terminate();
      reject(new Error('timeout waiting for valid pinned ws connection'));
    }, 5000);
    ws.on('open', () => ws.send('ping-ok'));
    ws.on('message', (m) => {
      clearTimeout(timer);
      ws.close();
      resolve(m.toString());
    });
    ws.on('error', (err) => {
      clearTimeout(timer);
      reject(err);
    });
  });
}

function connectExpectReject(url, pinHex) {
  return new Promise((resolve, reject) => {
    if (pinHex) {
      process.env.PIULINK_MC_PIN_SHA256 = pinHex;
    } else {
      delete process.env.PIULINK_MC_PIN_SHA256;
    }
    delete process.env.PIULINK_MC_CA_FILE;
    const ws = new WebSocket(url, wsTlsOptions({
      headers: { 'x-meshauth': 'secret-must-never-be-sent' },
    }));
    const timer = setTimeout(() => {
      ws.terminate();
      reject(new Error('expected TLS rejection but timed out'));
    }, 5000);
    ws.on('open', () => {
      clearTimeout(timer);
      ws.terminate();
      reject(new Error('SECURITY REGRESSION: untrusted/mismatched/expired TLS cert was accepted!'));
    });
    ws.on('error', (err) => {
      clearTimeout(timer);
      resolve(err);
    });
  });
}

async function run() {
  const now = Date.now();
  const valid = makeSelfSignedCert(new Date(now - 60_000), new Date(now + 3600_000));
  const expired = makeSelfSignedCert(new Date(Date.UTC(2020, 0, 1)), new Date(Date.UTC(2020, 0, 2)));

  // Verify X509Certificate parses our generated certs cleanly
  assert.doesNotThrow(() => new crypto.X509Certificate(valid.certDer));
  assert.doesNotThrow(() => new crypto.X509Certificate(expired.certDer));

  // 1. Valid self-signed cert + matching pin -> succeeds
  const srvValid = await startWssServer(valid.certPem, valid.keyPem);
  try {
    const url = `wss://127.0.0.1:${srvValid.port}/control.ashx`;
    const echo = await connectExpectSuccess(url, valid.sha256);
    assert.strictEqual(echo, 'ping-ok');
    assert.strictEqual(srvValid.getUpgradeCount(), 1);

    // 2. Valid self-signed cert + mismatched pin -> MUST reject BEFORE HTTP upgrade / auth header
    const wrongPin = '0'.repeat(64);
    const errMismatch = await connectExpectReject(url, wrongPin);
    assert.match(errMismatch.message, /pin mismatch/i);
    assert.strictEqual(srvValid.getUpgradeCount(), 1, 'HTTP Upgrade/auth headers must not be sent on pin mismatch');

    // 3. Valid self-signed cert + NO pin & NO CA -> MUST reject by rejectUnauthorized: true
    const errNoPin = await connectExpectReject(url, '');
    assert.ok(errNoPin instanceof Error);
    assert.strictEqual(srvValid.getUpgradeCount(), 1, 'HTTP Upgrade/auth headers must not be sent without trust');
  } finally {
    await srvValid.close();
  }

  // 4. Expired cert + matching pin -> MUST reject BEFORE HTTP upgrade / auth header
  const srvExpired = await startWssServer(expired.certPem, expired.keyPem);
  try {
    const url = `wss://127.0.0.1:${srvExpired.port}/control.ashx`;
    const errExpired = await connectExpectReject(url, expired.sha256);
    assert.match(errExpired.message, /outside validity window/i);
    assert.strictEqual(srvExpired.getUpgradeCount(), 0, 'HTTP Upgrade/auth headers must not be sent on expired cert');
  } finally {
    await srvExpired.close();
  }

  console.log('test-mc-shell-tls: ALL 4 TLS pinning & expiry regression checks passed');
}

run().catch((err) => {
  console.error(err);
  process.exit(1);
});
