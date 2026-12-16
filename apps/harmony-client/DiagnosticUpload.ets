/*
 * PiuLink for HarmonyOS - Diagnostics Collection & Upload
 * Matches packages/diagnostics/DiagnosticUpload.cs schema 1.
 */

import { http } from '@kit.NetworkKit';
import { fileIo as fs } from '@kit.CoreFileKit';
import { util } from '@kit.ArkTS';
import { Logger } from '../common/Logger';

const TAG = 'DiagnosticUpload';
const PRIMARY_ENDPOINT = 'https://47.93.41.226:8443/piulink/v1/diagnostics';
const EVENTS_FILE = 'piulink-diagnostic-events.json';
const MAX_STORED_EVENTS = 48;
const MAX_PAYLOAD_BYTES = 16384;
const RECEIPT_REGEX = /^[a-f0-9]{20}$/;

export interface DiagnosticEvent {
  time: number;
  code: string;
  symbol?: string;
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

  static init(filesDir: string): void {
    DiagnosticUpload.filesDir = filesDir;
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
      if (stat.size <= 0 || stat.size > MAX_PAYLOAD_BYTES) return [];
      const file = fs.openSync(path, fs.OpenMode.READ_ONLY);
      try {
        const buf = new ArrayBuffer(stat.size);
        const n = fs.readSync(file.fd, buf);
        const text = new util.TextDecoder('utf-8').decodeToString(new Uint8Array(buf, 0, n));
        const parsed = JSON.parse(text) as DiagnosticEvent[];
        return Array.isArray(parsed) ? parsed : [];
      } finally {
        fs.closeSync(file);
      }
    } catch (_e) {
      return [];
    }
  }

  private static saveEvents(dir: string, events: DiagnosticEvent[]): void {
    if (!dir) return;
    const path = `${dir}/${EVENTS_FILE}`;
    try {
      const trimmed = events.slice(-MAX_STORED_EVENTS);
      const data = JSON.stringify(trimmed);
      const file = fs.openSync(path, fs.OpenMode.CREATE | fs.OpenMode.WRITE_ONLY | fs.OpenMode.TRUNC);
      try {
        fs.writeSync(file.fd, data);
      } finally {
        fs.closeSync(file);
      }
    } catch (err) {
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
    filesDir?: string
  ): void {
    const dir = filesDir || DiagnosticUpload.filesDir;
    if (!dir) return;
    const ev: DiagnosticEvent = {
      time: Math.floor(Date.now() / 1000),
      code: code,
      level: level
    };
    if (reason) ev.reason = reason;
    if (port !== undefined && port > 0 && port <= 65535) ev.port = port;
    if (elapsedMs !== undefined && elapsedMs >= 0 && elapsedMs <= 86400000) ev.elapsedMs = Math.round(elapsedMs);
    if (status !== undefined && status >= 100 && status <= 599) ev.status = status;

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
    DiagnosticUpload.recordEvent(
      `connect.${stage}`,
      'error',
      DiagnosticUpload.classifyReason(err),
      port,
      elapsedMs,
      undefined,
      filesDir
    );
  }

  private static buildBoundedBody(platform: string, version: string, events: DiagnosticEvent[]): string {
    const trimmed = events.slice(-MAX_STORED_EVENTS);
    while (trimmed.length > 1) {
      const candidate = JSON.stringify({
        schema: 1,
        platform: platform,
        version: version,
        events: trimmed
      } as DiagnosticPayload);
      if (candidate.length <= MAX_PAYLOAD_BYTES) {
        return candidate;
      }
      trimmed.shift();
    }
    return JSON.stringify({
      schema: 1,
      platform: platform,
      version: version,
      events: trimmed
    } as DiagnosticPayload);
  }

  private static async postToEndpoints(body: string): Promise<DiagnosticUploadResult> {
    let lastError = '诊断上传失败';
    // Direct connection first (bypass broken system proxies), then retry via system proxy on transport/5xx errors.
    const proxyModes: boolean[] = [false, true];
    for (let i = 0; i < proxyModes.length; i++) {
      const useProxy = proxyModes[i];
      const client = http.createHttp();
      try {
        const response = await client.request(PRIMARY_ENDPOINT, {
          method: http.RequestMethod.POST,
          header: {
            'Content-Type': 'application/json'
          },
          extraData: body,
          expectDataType: http.HttpDataType.STRING,
          usingCache: false,
          usingProxy: useProxy,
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
        lastError = `服务器未确认接收 (HTTP ${response.responseCode})`;
        if (response.responseCode !== 502 && response.responseCode !== 503 && response.responseCode !== 504) {
          return { ok: false, error: lastError };
        }
      } catch (err) {
        const msg = (err as Error).message || '网络请求异常';
        Logger.warn(TAG, `Upload failed on ${PRIMARY_ENDPOINT} (proxy=${useProxy}): ${msg}`);
        lastError = msg;
      } finally {
        client.destroy();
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
      structured.push({
        time: nowSec,
        code: raw.length > 64 ? raw.substring(0, 64) : raw,
        level: 'info'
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
    if (body.length > MAX_PAYLOAD_BYTES) {
      return { ok: false, error: '诊断摘要超出 16 KiB 上传限制' };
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
    if (body.length > MAX_PAYLOAD_BYTES) {
      throw new Error('诊断摘要超出 16 KiB 上传限制');
    }
    const res = await DiagnosticUpload.postToEndpoints(body);
    if (!res.ok || !res.receiptId) {
      throw new Error(res.error || '诊断上传失败');
    }
    return res.receiptId;
  }
}
