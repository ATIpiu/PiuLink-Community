/*
 * PiuLink for HarmonyOS - Diagnostics Collection & Upload
 * Matches packages/diagnostics/DiagnosticUpload.cs schema 1.
 */

import { http } from '@kit.NetworkKit';
import { fileIo as fs } from '@kit.CoreFileKit';
import { util } from '@kit.ArkTS';
import { Logger } from '../common/Logger';
import { HttpClient } from '../utils/HttpClient';
import { PreferencesUtil } from '../utils/PreferencesUtil';

const TAG = 'DiagnosticUpload';
const DIAGNOSTIC_ENDPOINT_PREF_KEY = 'piulink.diagnostic.endpoint';
const DEFAULT_ENDPOINTS: string[] = [
  'https://piulink.atipiu.org:8443/piulink/v1/diagnostics',
  'https://atipiu.org:8443/piulink/v1/diagnostics',
  'https://47.93.41.226:8443/piulink/v1/diagnostics'
];
const EVENTS_FILE = 'piulink-diagnostic-events.json';
const MAX_STORED_EVENTS = 64;
const MAX_PAYLOAD_BYTES = 32768;
const MAX_READ_BYTES = 262144;
const MAX_DETAIL_LENGTH = 240;
const RECEIPT_REGEX = /^[a-f0-9]{20}$/;
const VERSION_REGEX = /^[0-9]{1,4}\.[0-9]{1,4}\.[0-9]{1,5}$/;
const SYMBOL_REGEX = /^[A-Za-z_$][A-Za-z0-9_.$]{0,158}$/;
const ALLOWED_LEVELS = new Set<string>(['debug', 'info', 'warning', 'error']);
const ALLOWED_REASONS = new Set<string>([
  'timeout', 'dns', 'refused', 'tls', 'unreachable',
  'rejected', 'offline', 'invalid', 'protocol', 'unknown',
  'cancelled', 'permission', 'busy', 'unsupported', 'codec',
  'display', 'audio', 'service', 'nat', 'proxy', 'crash', 'not_installed'
]);
const ALLOWED_CODES = new Set<string>([
  'app.error', 'app.event', 'app.process_unhandled', 'app.start', 'app.ui_unhandled',
  'connect.resolve', 'connect.host', 'connect.pair', 'connect.signal', 'connect.p2p',
  'connect.probe', 'connect.rtsp', 'connect.control', 'connect.video', 'connect.audio',
  'connect.input', 'connect.stream', 'connect.ended', 'connect.auth', 'connect.frame',
  'connect.applist', 'connect.serverinfo',
  'crash.exception', 'crash.frame', 'crash.native_frame', 'crash.signal',
  'diag.joint_upload', 'diag.snapshot', 'diag.start', 'exit.anr', 'exit.crash', 'exit.memory', 'exit.native',
  'p2p.connected', 'p2p.ice_failed', 'p2p.relay_fallback', 'p2p.stun_failed',
  'pair.completed', 'pair.failed', 'pair.rejected', 'pair.started',
  'stream.decode_failed', 'stream.encode_failed', 'stream.ended', 'stream.error',
  'stream.first_frame', 'stream.hud.detailed_log_started', 'stream.hud.detailed_log_stopped',
  'stream.hud.detailed_stats', 'stream.start'
]);

export interface DiagnosticEvent {
  time: number;
  code: string;
  symbol?: string;
  detail?: string;
  value?: number;
  build?: string;
  reason?: string;
  level?: string;
  port?: number;
  elapsedMs?: number;
  status?: number;
}

export interface DiagnosticUploadResult {
  ok: boolean;
  receiptId?: string;
  error?: string;
}

interface DiagnosticPayload {
  schema: number;
  platform: string;
  version: string;
  events: DiagnosticEvent[];
}

export class DiagnosticUpload {
  private static filesDir: string = '';
  private static configuredEndpoint: string = '';

  static init(filesDir: string): void {
    DiagnosticUpload.filesDir = filesDir;
  }

  static setEndpointOverride(url: string): void {
    const trimmed = (url || '').trim();
    if (!trimmed) {
      DiagnosticUpload.configuredEndpoint = '';
      return;
    }
    if (/^https:\/\/[^\s/?#@\\]+(?::\d{1,5})?\/[^\s]*$/i.test(trimmed)) {
      DiagnosticUpload.configuredEndpoint = trimmed;
    }
  }

  private static async resolveEndpoints(): Promise<string[]> {
    const list: string[] = [];
    const pushUnique = (u: string): void => {
      const clean = (u || '').trim();
      if (clean && /^https:\/\/[^\s/?#@\\]+(?::\d{1,5})?\/[^\s]*$/i.test(clean) && !list.includes(clean)) {
        list.push(clean);
      }
    };
    pushUnique(DiagnosticUpload.configuredEndpoint);
    try {
      const saved = await PreferencesUtil.get<string>(DIAGNOSTIC_ENDPOINT_PREF_KEY, '');
      pushUnique(saved);
    } catch (_e) {
      // ignore prefs lookup failure
    }
    for (const def of DEFAULT_ENDPOINTS) {
      pushUnique(def);
    }
    return list;
  }

  static classifyReason(err: Error | string): string {
    const msg = (typeof err === 'string' ? err : err.message || '').toLowerCase();
    if (msg.includes('timeout') || msg.includes('超时')) return 'timeout';
    if (msg.includes('dns') || msg.includes('resolve') || msg.includes('host not found')) return 'dns';
    if (msg.includes('refused') || msg.includes('拒绝')) return 'refused';
    if (msg.includes('404') || msg.includes('offline') || msg.includes('离线')) return 'offline';
    if (msg.includes('401') || msg.includes('403') || msg.includes('rejected')) return 'rejected';
    if (msg.includes('eof') || msg.includes('reset') || msg.includes('unreachable') || msg.includes('network')) return 'unreachable';
    if (msg.includes('tls') || msg.includes('ssl') || msg.includes('cert')) return 'tls';
    if (msg.includes('http')) return 'protocol';
    if (msg.length > 0) return 'unreachable';
    return 'unknown';
  }

  private static loadEvents(dir: string): DiagnosticEvent[] {
    if (!dir) return [];
    const path = `${dir}/${EVENTS_FILE}`;
    try {
      if (!fs.accessSync(path)) return [];
      const stat = fs.statSync(path);
      if (stat.size <= 0) return [];
      const readSize = Math.min(stat.size, MAX_READ_BYTES);
      const file = fs.openSync(path, fs.OpenMode.READ_ONLY);
      try {
        const buf = new ArrayBuffer(readSize);
        const n = stat.size > MAX_READ_BYTES
          ? fs.readSync(file.fd, buf, { offset: stat.size - readSize })
          : fs.readSync(file.fd, buf);
        const text = new util.TextDecoder('utf-8').decodeToString(new Uint8Array(buf, 0, n));
        const parsed = JSON.parse(text) as DiagnosticEvent[];
        if (!Array.isArray(parsed)) return [];
        if (stat.size > MAX_PAYLOAD_BYTES) {
          Logger.warn(TAG, `Diagnostic events file exceeded ${MAX_PAYLOAD_BYTES} bytes (${stat.size}); trimming oldest events`);
        }
        return DiagnosticUpload.trimPriorityFirst(parsed, MAX_STORED_EVENTS);
      } finally {
        fs.closeSync(file);
      }
    } catch (_e) {
      return [];
    }
  }

  private static normalizeVersion(raw: string): string {
    let v = (raw || '').trim();
    if (v.startsWith('v') || v.startsWith('V')) v = v.substring(1);
    const sep = v.search(/[-+]/);
    if (sep > 0) v = v.substring(0, sep);
    return VERSION_REGEX.test(v) ? v : '0.0.0';
  }

  private static normalizeLevel(raw?: string): string {
    const lower = (raw || '').trim().toLowerCase();
    if (lower === 'err' || lower === 'fatal' || lower === 'severe') return 'error';
    if (lower === 'warn') return 'warning';
    return ALLOWED_LEVELS.has(lower) ? lower : 'info';
  }

  private static normalizeCode(raw: string): string {
    const trimmed = (raw || '').trim();
    return ALLOWED_CODES.has(trimmed) ? trimmed : 'app.event';
  }

  private static sanitizeDetail(raw?: string): string | undefined {
    if (!raw) return undefined;
    let s = raw
      .replace(/(?:https?|piulink|rtsp|ws|wss):\/\/[^\s"'<>]+/gi, '[url]')
      .replace(/\bBearer\s+[A-Za-z0-9._~+/=-]{8,}/gi, 'Bearer [redacted]')
      .replace(/("(?:password|passwd|pwd|secret|secret_key|private_key|token|access_token|refresh_token|permit|pin|authorization|bearer|invite|apikey|api_key|code|session|sig|key|auth|signature)"\s*:\s*")([^"\\]|\\.)*"/gi, '$1[redacted]"')
      .replace(/\b(password|passwd|pwd|secret|secret_key|private_key|token|access_token|refresh_token|permit|pin|authorization|bearer|invite|apikey|api_key|code|session|sig|key|auth|signature)\s*([:=])\s*[^\s,;"'&]+/gi, '$1$2[redacted]')
      .replace(/(?:[A-Za-z]:[/\\]Users[/\\]|\/Users\/|\/home\/|\/data\/storage\/)[^\s"'<>]+/gi, '[path]')
      .replace(/\b(?:\d{1,3}\.){3}\d{1,3}(?::\d{1,5})?\b/g, '[ip]')
      .replace(/\[?(?:[0-9a-f]{0,4}:){2,7}[0-9a-f]{0,4}(?:%[a-z0-9._-]+)?\]?(?::\d{1,5})?/gi, '[ip]')
      .replace(/[\r\n\t]+/g, ' ')
      .replace(/\s+/g, ' ')
      .trim();
    if (!s) return undefined;
    if (s.length > MAX_DETAIL_LENGTH) {
      s = s.substring(0, MAX_DETAIL_LENGTH).trim();
    }
    return s || undefined;
  }

  private static allowsReason(code: string): boolean {
    return code.startsWith('connect.') || code.startsWith('stream.') || code.startsWith('pair.')
      || code.startsWith('p2p.') || code === 'app.error' || code === 'diag.snapshot'
      || code.endsWith('_failed') || code.endsWith('.failed');
  }

  private static isPriorityEvent(ev: DiagnosticEvent): boolean {
    if (ev.level === 'error' || ev.level === 'warning') return true;
    const c = ev.code || '';
    return c === 'diag.snapshot' || c.startsWith('connect.') || c.startsWith('crash.') || c.startsWith('exit.')
      || c.endsWith('.error') || c.endsWith('_failed') || c.endsWith('.failed') || c.endsWith('_unhandled')
      || c === 'pair.rejected';
  }

  private static trimPriorityFirst(events: DiagnosticEvent[], maxCount: number): DiagnosticEvent[] {
    const list = events.slice();
    while (list.length > maxCount) {
      const idx = list.findIndex((e) => !DiagnosticUpload.isPriorityEvent(e));
      list.splice(idx >= 0 ? idx : 0, 1);
    }
    return list;
  }

  private static utf8ByteLength(text: string): number {
    return new util.TextEncoder().encodeInto(text).byteLength;
  }

  private static sanitizeEvent(raw: DiagnosticEvent): DiagnosticEvent {
    const code = DiagnosticUpload.normalizeCode(raw.code);
    const nowSec = Math.floor(Date.now() / 1000);
    const time = (raw.time >= 946684800 && raw.time <= 4102444800) ? Math.floor(raw.time) : nowSec;
    const ev: DiagnosticEvent = {
      time,
      code,
      level: DiagnosticUpload.normalizeLevel(raw.level)
    };
    if (raw.reason && DiagnosticUpload.allowsReason(code)) {
      const normReason = raw.reason.trim().toLowerCase();
      ev.reason = ALLOWED_REASONS.has(normReason) ? normReason : 'unknown';
    }
    if (raw.symbol && SYMBOL_REGEX.test(raw.symbol) && DiagnosticUpload.allowsReason(code)) {
      ev.symbol = raw.symbol;
    }
    const cleanDetail = DiagnosticUpload.sanitizeDetail(raw.detail);
    if (cleanDetail) ev.detail = cleanDetail;
    if (raw.port !== undefined && raw.port > 0 && raw.port <= 65535) ev.port = Math.floor(raw.port);
    if (raw.elapsedMs !== undefined && raw.elapsedMs >= 0 && raw.elapsedMs <= 86400000) ev.elapsedMs = Math.round(raw.elapsedMs);
    if (raw.status !== undefined && raw.status >= 100 && raw.status <= 599) ev.status = Math.floor(raw.status);
    if (raw.value !== undefined && Number.isFinite(raw.value)) {
      const v = Math.floor(raw.value);
      if (code.startsWith('connect.') || (v >= 0 && v <= 1000000)) {
        ev.value = v;
      }
    }
    return ev;
  }

  private static saveEvents(dir: string, events: DiagnosticEvent[]): void {
    if (!dir) return;
    const path = `${dir}/${EVENTS_FILE}`;
    const tmpPath = `${path}.tmp`;
    try {
      const trimmed = DiagnosticUpload.trimPriorityFirst(events, MAX_STORED_EVENTS);
      let data = JSON.stringify(trimmed);
      while (trimmed.length > 1 && DiagnosticUpload.utf8ByteLength(data) > MAX_PAYLOAD_BYTES) {
        const idx = trimmed.findIndex((e) => !DiagnosticUpload.isPriorityEvent(e));
        trimmed.splice(idx >= 0 ? idx : 0, 1);
        data = JSON.stringify(trimmed);
      }
      const bytes = new util.TextEncoder().encodeInto(data);
      const exactBuf = bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength);
      const file = fs.openSync(tmpPath, fs.OpenMode.CREATE | fs.OpenMode.WRITE_ONLY | fs.OpenMode.TRUNC);
      try {
        const written = fs.writeSync(file.fd, exactBuf);
        if (written !== bytes.byteLength) {
          throw new Error(`Short write (${written}/${bytes.byteLength})`);
        }
        try { fs.fsyncSync(file.fd); } catch (_syncErr) {}
      } finally {
        fs.closeSync(file);
      }
      fs.renameSync(tmpPath, path);
    } catch (err) {
      try {
        if (fs.accessSync(tmpPath)) {
          fs.unlinkSync(tmpPath);
        }
      } catch (_cleanupErr) {
        // ignore
      }
      Logger.warn(TAG, `Failed to save diagnostic events: ${(err as Error).message}`);
    }
  }

  static recordEvent(
    code: string,
    level: string = 'info',
    reason?: string,
    port?: number,
    elapsedMs?: number,
    status?: number,
    filesDir?: string,
    detail?: string,
    symbol?: string
  ): void {
    const dir = filesDir || DiagnosticUpload.filesDir;
    if (!dir) return;
    const ev = DiagnosticUpload.sanitizeEvent({
      time: Math.floor(Date.now() / 1000),
      code: code,
      level: level,
      reason: reason,
      port: port,
      elapsedMs: elapsedMs,
      status: status,
      detail: detail,
      symbol: symbol
    });

    const list = DiagnosticUpload.loadEvents(dir);
    list.push(ev);
    DiagnosticUpload.saveEvents(dir, list);
  }

  static recordConnectionFailure(
    stage: string,
    err: Error | string,
    port?: number,
    elapsedMs?: number,
    filesDir?: string
  ): void {
    const rawMsg = typeof err === 'string' ? err : (err.message || err.name || '');
    const sym = typeof err === 'string' ? undefined : (err.name && SYMBOL_REGEX.test(err.name) ? err.name : undefined);
    DiagnosticUpload.recordEvent(
      `connect.${stage}`,
      'error',
      DiagnosticUpload.classifyReason(err),
      port,
      elapsedMs,
      undefined,
      filesDir,
      rawMsg,
      sym
    );
  }

  private static buildBoundedBody(platform: string, version: string, events: DiagnosticEvent[]): string {
    const normVersion = DiagnosticUpload.normalizeVersion(version);
    const sanitized = events.map((e) => DiagnosticUpload.sanitizeEvent(e));
    let priorityCount = 0;
    let lastErr = 'none';
    for (let i = 0; i < sanitized.length; i++) {
      const e = sanitized[i];
      if (DiagnosticUpload.isPriorityEvent(e) && e.code !== 'diag.snapshot') {
        priorityCount++;
        lastErr = `${e.code}${e.reason ? ' reason=' + e.reason : ''}${e.detail ? ' ' + e.detail.substring(0, 100) : ''}`;
      }
    }
    sanitized.push(DiagnosticUpload.sanitizeEvent({
      time: Math.floor(Date.now() / 1000),
      code: 'diag.snapshot',
      level: 'info',
      detail: `events=${sanitized.length} priority=${priorityCount} last_err=(${lastErr})`
    }));
    const trimmed = DiagnosticUpload.trimPriorityFirst(sanitized, MAX_STORED_EVENTS);
    while (trimmed.length > 1) {
      const candidate = JSON.stringify({
        schema: 1,
        platform: platform,
        version: normVersion,
        events: trimmed
      } as DiagnosticPayload);
      if (DiagnosticUpload.utf8ByteLength(candidate) <= MAX_PAYLOAD_BYTES) {
        return candidate;
      }
      const idx = trimmed.findIndex((e) => !DiagnosticUpload.isPriorityEvent(e));
      trimmed.splice(idx >= 0 ? idx : 0, 1);
    }
    return JSON.stringify({
      schema: 1,
      platform: platform,
      version: normVersion,
      events: trimmed
    } as DiagnosticPayload);
  }

  private static async postToEndpoints(body: string): Promise<DiagnosticUploadResult> {
    let lastError = '诊断上传失败';
    let lastHttpError = '';
    const endpoints = await DiagnosticUpload.resolveEndpoints();
    // Direct connection first (bypass broken system proxies), then retry via system proxy on transport/5xx errors.
    const proxyModes: boolean[] = [false, true];
    for (let eIdx = 0; eIdx < endpoints.length; eIdx++) {
      const endpoint = endpoints[eIdx];
      for (let i = 0; i < proxyModes.length; i++) {
        const useProxy = proxyModes[i];
        const client = http.createHttp();
        try {
          const response = await client.request(endpoint, {
            method: http.RequestMethod.POST,
            header: {
              'Content-Type': 'application/json'
            },
            extraData: body,
            expectDataType: http.HttpDataType.STRING,
            usingCache: false,
            usingProxy: useProxy,
            maxRedirects: 0,
            connectTimeout: 8000,
            readTimeout: 15000
          });
          if (response.responseCode === 429) {
            return { ok: false, error: '提交过于频繁，请稍后重试' };
          }
          if (response.responseCode === 201 || response.responseCode === 200) {
            const id = ((response.result as string) || '').trim();
            if (RECEIPT_REGEX.test(id)) {
              return { ok: true, receiptId: id };
            }
            lastError = '服务器回执格式无效';
            return { ok: false, error: lastError };
          }
          if (response.responseCode === 400) {
            const detail = ((response.result as string) || '').trim().substring(0, 200);
            const msg = detail
              ? `服务器拒绝了报告 (HTTP 400: ${detail})`
              : '服务器未确认接收 (HTTP 400)';
            return { ok: false, error: msg };
          }
          lastError = `服务器未确认接收 (HTTP ${response.responseCode})`;
          if (response.responseCode === 502 || response.responseCode === 503 || response.responseCode === 504) {
            lastHttpError = lastError;
          } else {
            return { ok: false, error: lastError };
          }
        } catch (err) {
          const msg = (err as Error).message || '网络请求异常';
          Logger.warn(TAG, `Upload failed on ${endpoint} (proxy=${useProxy}): ${msg}`);
          lastError = lastHttpError ? `${lastHttpError}；${msg}` : msg;
        } finally {
          client.destroy();
        }
      }
    }
    return { ok: false, error: lastError };
  }

  static async upload(events: string[], appVersion: string = '1.0.0'): Promise<DiagnosticUploadResult> {
    const nowSec = Math.floor(Date.now() / 1000);
    const structured: DiagnosticEvent[] = [];
    for (let i = 0; i < events.length; i++) {
      const raw = events[i].trim();
      if (!raw) continue;
      const code = DiagnosticUpload.normalizeCode(raw);
      const isErr = raw.toLowerCase().includes('error') || raw.toLowerCase().includes('fail');
      structured.push({
        time: nowSec,
        code: code,
        level: isErr ? 'error' : 'info',
        detail: code === 'app.event' ? raw : undefined
      });
    }
    if (structured.length === 0) {
      const stored = DiagnosticUpload.loadEvents(DiagnosticUpload.filesDir);
      if (stored.length > 0) {
        for (let i = 0; i < stored.length; i++) {
          structured.push(stored[i]);
        }
      } else {
        structured.push({
          time: nowSec,
          code: 'app.start',
          level: 'info'
        });
      }
    }

    const body = DiagnosticUpload.buildBoundedBody('harmony-client', appVersion || '1.0.0', structured);
    if (DiagnosticUpload.utf8ByteLength(body) > MAX_PAYLOAD_BYTES) {
      return { ok: false, error: '诊断摘要超出 32 KiB 上传限制' };
    }
    return DiagnosticUpload.postToEndpoints(body);
  }

  static async send(version: string, filesDir?: string): Promise<string> {
    const dir = filesDir || DiagnosticUpload.filesDir;
    let events = DiagnosticUpload.loadEvents(dir);
    if (events.length === 0) {
      events = [{
        time: Math.floor(Date.now() / 1000),
        code: 'app.start',
        level: 'info'
      }];
    }
    const body = DiagnosticUpload.buildBoundedBody('harmony-client', version, events);
    if (DiagnosticUpload.utf8ByteLength(body) > MAX_PAYLOAD_BYTES) {
      throw new Error('诊断摘要超出 32 KiB 上传限制');
    }
    const res = await DiagnosticUpload.postToEndpoints(body);
    if (!res.ok || !res.receiptId) {
      throw new Error(res.error || '诊断上传失败');
    }
    return res.receiptId;
  }

  private static normalizePinnedCert(serverCert?: string): string {
    if (!serverCert) return '';
    return serverCert
      .replace(/-----BEGIN CERTIFICATE-----/g, '')
      .replace(/-----END CERTIFICATE-----/g, '')
      .replace(/\s+/g, '');
  }

  /**
   * 联合日志上传：向在线且可通信的被控端主机 Companion 发送轻量信号，
   * 携带相同的 correlationId 触发主机同步上传诊断日志（走已配对 mTLS 凭据）。
   */
  static async triggerJointHostUpload(
    host: string,
    port: number,
    receiptId: string,
    serverCert?: string
  ): Promise<boolean> {
    if (!host || !receiptId) return false;
    const filesDir = DiagnosticUpload.filesDir || PreferencesUtil.getFilesDir();
    const pinnedCert = DiagnosticUpload.normalizePinnedCert(serverCert);
    if (!filesDir || !pinnedCert) {
      Logger.warn(TAG, 'joint host upload skipped: missing mTLS filesDir or pinned host cert');
      return false;
    }
    const clientCertPath = `${filesDir}/client_cert.pem`;
    const clientKeyPath = `${filesDir}/client_key.pem`;
    try {
      if (!fs.accessSync(clientCertPath) || !fs.accessSync(clientKeyPath)) {
        Logger.warn(TAG, 'joint host upload skipped: client mTLS cert/key missing');
        return false;
      }
    } catch (_accessErr) {
      Logger.warn(TAG, 'joint host upload skipped: client mTLS cert/key inaccessible');
      return false;
    }

    try {
      const targetPort = port > 0 && port <= 65535 ? port : 48011;
      const authority = host.includes(':') && !host.startsWith('[') ? `[${host}]` : host;
      const url = `https://${authority}:${targetPort}/v1/diagnostics/upload`;
      const payload = JSON.stringify({
        correlationId: receiptId,
        clientPlatform: 'harmonyos',
        clientReportId: receiptId,
        reason: 'user_diagnostic_upload',
      });
      const resp = await HttpClient.postWithClientCert(
        url,
        payload,
        clientCertPath,
        clientKeyPath,
        {
          pinnedCert: pinnedCert,
          headers: { 'Content-Type': 'application/json' },
          connectTimeout: 3000,
          transferTimeout: 4000
        }
      );
      if (resp.statusCode < 200 || resp.statusCode >= 300) {
        Logger.warn(TAG, `joint host upload rejected: HTTP ${resp.statusCode} on port ${targetPort}`);
        return false;
      }
      return true;
    } catch (e) {
      const msg = (e as Error)?.message || String(e);
      Logger.warn(TAG, `joint host upload failed: ${msg}`);
      return false;
    }
  }
}
