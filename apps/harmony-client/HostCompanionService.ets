/*
 * PiuLink for HarmonyOS - Host Companion Service (port 48011 mTLS)
 * Covers /v1/displays, /v1/displays/select, /v1/displays/session,
 * /v1/displays/lease, /v1/displays/input-status, /v1/displays/clipboard,
 * and /v1/transfer/pair.
 */

import socket from '@ohos.net.socket';
import { buffer } from '@kit.ArkTS';
import { deviceInfo } from '@kit.BasicServicesKit';
import { fileIo, statfs } from '@kit.CoreFileKit';
import { HttpClient, HttpClientConfig, HttpResponse } from '../utils/HttpClient';
import { CryptoUtil } from '../utils/CryptoUtil';
import { formatAddressForUrl } from '../utils/NetHelper';
import { PreferencesUtil } from '../utils/PreferencesUtil';
import { StringUtil } from '../utils/StringUtil';
import { Logger } from '../common/Logger';
import { connectTcp, extractRemoteCertificateDer, verifyDerCertificateValidity } from './DeviceAccess';
import { MoonBridge } from './streaming/MoonBridge';

const TAG = 'HostCompanionService';
export const DEFAULT_COMPANION_PORT = 48011;
const MAX_PEM_READ_BYTES = 64 * 1024;
const MAX_UPLOAD_BYTES = 2 * 1024 * 1024 * 1024;
const MAX_HEADER_BYTES = 16384;
const INITIAL_HEADER_BUF_BYTES = 8192;
const MAX_ERROR_BODY_BYTES = 16384;
const STALE_STAGE_MAX_AGE_MS = 3600 * 1000;

export interface CompanionDisplayInfo {
  captureIndex: number;
  deviceId: string;
  name: string;
  windowsName?: string;
  sessionOutputKey?: string;
  isPrimary: boolean;
  isVirtual: boolean;
  width: number;
  height: number;
  refreshRate: number;
  scalePercent?: number;
  scaleOptions?: number[];
  isSelected?: boolean;
}

export interface ManagedVirtualDisplayInfo {
  deviceId: string;
  enabled: boolean;
}

export interface CompanionDisplaysResponse {
  exclusiveDisplay?: boolean;
  supportsSessionDisplays?: boolean;
  supportsVirtualDesktopResize?: boolean;
  managedVirtualDisplay?: ManagedVirtualDisplayInfo;
  displays: CompanionDisplayInfo[];
}

export interface SessionOutputInfo {
  key: string;
  name: string;
  virtual: boolean;
  active: boolean;
  capture: boolean;
  captureAllowed?: boolean;
}

export interface EncodedVideoInfo {
  width: number;
  height: number;
  fps: number;
}

export interface DisplaySessionResponse {
  outputs: SessionOutputInfo[];
  encodedVideo?: EncodedVideoInfo;
}

export interface ClipboardSyncResponse {
  sequence: number;
  text?: string | null;
  applied?: boolean;
}

export interface TransferPairResponse {
  token?: string;
  status?: string;
  error?: string;
}

export interface TransferRootEntry {
  label: string;
  path: string;
  kind: string;
}

export interface TransferFileEntry {
  name: string;
  path: string;
  isDir: boolean;
  size: number;
  modifiedMs: number;
}

export interface TransferListResponse {
  path: string;
  parent?: string | null;
  entries: TransferFileEntry[];
  truncated: boolean;
  error?: string;
}

export interface TransferDownloadResult {
  ok: boolean;
  fileName?: string;
  destPath?: string;
  bytesWritten?: number;
  error?: string;
}

export interface TransferUploadResult {
  ok: boolean;
  fileName?: string;
  size?: number;
  savedPath?: string;
  statusCode?: number;
  error?: string;
}

interface TransferUploadWireReply {
  ok?: boolean;
  fileName?: string;
  size?: number;
  savedPath?: string;
  error?: string;
}

interface TransferRootsWireReply {
  roots?: TransferRootEntry[];
  error?: string;
}

interface TransferPathPayload {
  path: string;
}

export interface SelectDisplayPayload {
  deviceId?: string | null;
  exclusive: boolean;
  width?: number;
  height?: number;
  fps?: number;
  scalePercent?: number;
  gatherWindows?: boolean;
  requestId: string;
  accessPermit?: string;
}

export interface SelectDisplayResult {
  ok: boolean;
  requestId?: string;
  error?: string;
  statusCode?: number;
}

export interface DisplaySessionPayload {
  sessionId: string;
  action: string;
  key?: string;
  width?: number;
  height?: number;
  fps?: number;
  expectedCount?: number;
}

interface SelectDisplayWireReply {
  status?: string;
  requestId?: string;
  error?: string;
}

interface LeasePayload {
  requestId: string;
  action: string;
}

interface InputStatusPayload {
  sessionId: string;
  action: string;
}

interface ClipboardPayload {
  sessionId: string;
  sequence?: number;
  text?: string;
}

interface TransferPairPayload {
  transport: string;
  deviceId: string;
  deviceName: string;
  token?: string;
  refreshOnly?: boolean;
}

export class HostCompanionService {
  private static normalizePinnedCert(serverCert?: string): string | undefined {
    if (!serverCert) {
      return undefined;
    }
    const cleaned = serverCert
      .replace(/-----BEGIN CERTIFICATE-----/g, '')
      .replace(/-----END CERTIFICATE-----/g, '')
      .replace(/\s+/g, '');
    return cleaned.length > 0 ? cleaned : undefined;
  }

  private static buildUrl(host: string, companionPort: number, path: string): string {
    const port = companionPort > 0 ? companionPort : DEFAULT_COMPANION_PORT;
    return `https://${formatAddressForUrl(host)}:${port}${path}`;
  }

  private static buildMtlsConfig(
    serverCert?: string,
    connectTimeout: number = 4000,
    transferTimeout: number = 8000
  ): HttpClientConfig {
    const pinnedCert = HostCompanionService.normalizePinnedCert(serverCert);
    const filesDir = PreferencesUtil.getFilesDir();
    const headers: Record<string, string> = {
      'Content-Type': 'application/json'
    };
    if (!pinnedCert) {
      throw new Error('缺少主机钉扎证书，已拒绝不安全的 Companion 连接');
    }
    if (!filesDir) {
      throw new Error('缺少客户端证书目录，无法建立 mTLS Companion 连接');
    }
    const clientCertPath = `${filesDir}/client_cert.pem`;
    const clientKeyPath = `${filesDir}/client_key.pem`;
    try {
      if (!fileIo.accessSync(clientCertPath) || !fileIo.accessSync(clientKeyPath)) {
        throw new Error('缺少客户端证书或私钥，已拒绝 Companion 连接');
      }
    } catch (err) {
      const msg = (err as Error).message || '缺少客户端证书或私钥';
      throw new Error(msg.includes('客户端证书') ? msg : '缺少客户端证书或私钥，已拒绝 Companion 连接');
    }
    return {
      connectTimeout: connectTimeout,
      transferTimeout: transferTimeout,
      pinnedCert: pinnedCert,
      skipServerValidation: false,
      clientCertPath: clientCertPath,
      clientKeyPath: clientKeyPath,
      headers: headers
    };
  }

  static async listDisplays(
    host: string,
    companionPort: number,
    serverCert?: string
  ): Promise<CompanionDisplaysResponse | null> {
    const url = HostCompanionService.buildUrl(host, companionPort, '/v1/displays');
    try {
      const response: HttpResponse = await HttpClient.requestRaw(
        url,
        'GET',
        undefined,
        HostCompanionService.buildMtlsConfig(serverCert, 4000, 7000)
      );
      if (response.statusCode !== 200 || !response.body) {
        Logger.warn(TAG, `listDisplays HTTP ${response.statusCode}`);
        return null;
      }
      const parsed = JSON.parse(response.body) as CompanionDisplaysResponse;
      if (!parsed || !Array.isArray(parsed.displays)) {
        return null;
      }
      return parsed;
    } catch (err) {
      Logger.warn(TAG, `listDisplays failed: ${(err as Error).message}`);
      return null;
    }
  }

  static async selectDisplay(
    host: string,
    companionPort: number,
    payload: SelectDisplayPayload,
    serverCert?: string
  ): Promise<SelectDisplayResult> {
    const url = HostCompanionService.buildUrl(host, companionPort, '/v1/displays/select');
    try {
      const response: HttpResponse = await HttpClient.requestRaw(
        url,
        'POST',
        JSON.stringify(payload),
        HostCompanionService.buildMtlsConfig(serverCert, 4000, 25000)
      );
      let parsed: SelectDisplayWireReply | null = null;
      if (response.body) {
        try {
          parsed = JSON.parse(response.body) as SelectDisplayWireReply;
        } catch (_parseErr) {
          parsed = null;
        }
      }
      if (response.statusCode >= 200 && response.statusCode < 300) {
        const result: SelectDisplayResult = {
          ok: true,
          requestId: parsed?.requestId ?? payload.requestId,
          statusCode: response.statusCode
        };
        return result;
      }
      const failResult: SelectDisplayResult = {
        ok: false,
        requestId: parsed?.requestId,
        error: parsed?.error ?? `HTTP ${response.statusCode}`,
        statusCode: response.statusCode
      };
      return failResult;
    } catch (err) {
      const errorResult: SelectDisplayResult = {
        ok: false,
        error: (err as Error).message
      };
      return errorResult;
    }
  }

  static async displaySessionAction(
    host: string,
    companionPort: number,
    payload: DisplaySessionPayload,
    serverCert?: string
  ): Promise<DisplaySessionResponse | null> {
    const url = HostCompanionService.buildUrl(host, companionPort, '/v1/displays/session');
    try {
      const response: HttpResponse = await HttpClient.requestRaw(
        url,
        'POST',
        JSON.stringify(payload),
        HostCompanionService.buildMtlsConfig(serverCert, 4000, 25000)
      );
      if (response.statusCode !== 200 || !response.body) {
        Logger.warn(TAG, `displaySessionAction(${payload.action}) HTTP ${response.statusCode}`);
        return null;
      }
      const parsed = JSON.parse(response.body) as DisplaySessionResponse;
      if (!parsed || !Array.isArray(parsed.outputs)) {
        return null;
      }
      return parsed;
    } catch (err) {
      Logger.warn(TAG, `displaySessionAction(${payload.action}) failed: ${(err as Error).message}`);
      return null;
    }
  }

  static async releaseDisplayLease(
    host: string,
    companionPort: number,
    requestId: string,
    action: 'switch' | 'abort',
    serverCert?: string
  ): Promise<boolean> {
    const url = HostCompanionService.buildUrl(host, companionPort, '/v1/displays/lease');
    const body: LeasePayload = {
      requestId: requestId,
      action: action
    };
    try {
      const response: HttpResponse = await HttpClient.requestRaw(
        url,
        'POST',
        JSON.stringify(body),
        HostCompanionService.buildMtlsConfig(serverCert, 4000, 7000)
      );
      return response.statusCode >= 200 && response.statusCode < 300;
    } catch (err) {
      Logger.warn(TAG, `releaseDisplayLease(${action}) failed: ${(err as Error).message}`);
      return false;
    }
  }

  static async queryInputStatus(
    host: string,
    companionPort: number,
    sessionId: string,
    action: string,
    serverCert?: string
  ): Promise<Record<string, Object> | null> {
    const url = HostCompanionService.buildUrl(host, companionPort, '/v1/displays/input-status');
    const body: InputStatusPayload = {
      sessionId: sessionId,
      action: action
    };
    try {
      const response: HttpResponse = await HttpClient.requestRaw(
        url,
        'POST',
        JSON.stringify(body),
        HostCompanionService.buildMtlsConfig(serverCert, 3000, 5000)
      );
      if (response.statusCode !== 200 || !response.body) {
        return null;
      }
      return JSON.parse(response.body) as Record<string, Object>;
    } catch (err) {
      Logger.debug(TAG, `queryInputStatus(${action}) failed: ${(err as Error).message}`);
      return null;
    }
  }

  static async syncClipboard(
    host: string,
    companionPort: number,
    sessionId: string,
    sequence?: number,
    text?: string,
    serverCert?: string
  ): Promise<ClipboardSyncResponse | null> {
    const url = HostCompanionService.buildUrl(host, companionPort, '/v1/displays/clipboard');
    const body: ClipboardPayload = {
      sessionId: sessionId
    };
    if (sequence !== undefined) {
      body.sequence = sequence;
    }
    if (text !== undefined) {
      body.text = text;
    }
    try {
      const response: HttpResponse = await HttpClient.requestRaw(
        url,
        'POST',
        JSON.stringify(body),
        HostCompanionService.buildMtlsConfig(serverCert, 3000, 6000)
      );
      if (response.statusCode !== 200 || !response.body) {
        return null;
      }
      return JSON.parse(response.body) as ClipboardSyncResponse;
    } catch (err) {
      Logger.debug(TAG, `syncClipboard failed: ${(err as Error).message}`);
      return null;
    }
  }

  static async pairFileTransfer(
    host: string,
    companionPort: number,
    deviceId: string,
    deviceName: string,
    token?: string,
    refreshOnly?: boolean,
    serverCert?: string
  ): Promise<TransferPairResponse> {
    const url = HostCompanionService.buildUrl(host, companionPort, '/v1/transfer/pair');
    const body: TransferPairPayload = {
      transport: 'tls-v2',
      deviceId: deviceId,
      deviceName: deviceName
    };
    if (token !== undefined && token.length > 0) {
      body.token = token;
    }
    if (refreshOnly !== undefined) {
      body.refreshOnly = refreshOnly;
    }
    try {
      const response: HttpResponse = await HttpClient.requestRaw(
        url,
        'POST',
        JSON.stringify(body),
        HostCompanionService.buildMtlsConfig(serverCert, 4000, 12000)
      );
      if (response.body) {
        try {
          const parsed = JSON.parse(response.body) as TransferPairResponse;
          if (response.statusCode >= 200 && response.statusCode < 300) {
            return {
              token: parsed.token,
              status: parsed.status ?? 'ok',
              error: parsed.error
            };
          }
          return {
            token: parsed.token,
            status: parsed.status ?? `http_${response.statusCode}`,
            error: parsed.error ?? `HTTP ${response.statusCode}`
          };
        } catch (_parseErr) {
          // fall through to status-based response
        }
      }
      if (response.statusCode >= 200 && response.statusCode < 300) {
        return { status: 'ok' };
      }
      return {
        status: `http_${response.statusCode}`,
        error: `HTTP ${response.statusCode}`
      };
    } catch (err) {
      return {
        status: 'error',
        error: (err as Error).message
      };
    }
  }

  static async listTransferRoots(
    host: string,
    companionPort: number,
    serverCert?: string
  ): Promise<TransferRootEntry[]> {
    const url = HostCompanionService.buildUrl(host, companionPort, '/v1/transfer/roots');
    try {
      const response: HttpResponse = await HttpClient.requestRaw(
        url,
        'GET',
        undefined,
        HostCompanionService.buildMtlsConfig(serverCert, 4000, 10000)
      );
      if (response.statusCode !== 200 || !response.body) {
        Logger.warn(TAG, `listTransferRoots HTTP ${response.statusCode}`);
        return [];
      }
      const parsed = JSON.parse(response.body) as TransferRootsWireReply;
      return Array.isArray(parsed?.roots) ? parsed.roots : [];
    } catch (err) {
      Logger.warn(TAG, `listTransferRoots failed: ${(err as Error).message}`);
      return [];
    }
  }

  static async listTransferDirectory(
    host: string,
    companionPort: number,
    remotePath: string,
    serverCert?: string
  ): Promise<TransferListResponse | null> {
    const url = HostCompanionService.buildUrl(host, companionPort, '/v1/transfer/list');
    const body: TransferPathPayload = { path: remotePath };
    try {
      const response: HttpResponse = await HttpClient.requestRaw(
        url,
        'POST',
        JSON.stringify(body),
        HostCompanionService.buildMtlsConfig(serverCert, 4000, 12000)
      );
      if (response.statusCode !== 200 || !response.body) {
        let errorMsg = `HTTP ${response.statusCode}`;
        if (response.body) {
          try {
            const errObj = JSON.parse(response.body) as TransferListResponse;
            if (errObj?.error) {
              errorMsg = errObj.error;
            }
          } catch (_e) {
            // ignore
          }
        }
        return {
          path: remotePath,
          parent: null,
          entries: [],
          truncated: false,
          error: errorMsg
        };
      }
      const parsed = JSON.parse(response.body) as TransferListResponse;
      if (!parsed || !Array.isArray(parsed.entries)) {
        return null;
      }
      return parsed;
    } catch (err) {
      Logger.warn(TAG, `listTransferDirectory failed: ${(err as Error).message}`);
      return {
        path: remotePath,
        parent: null,
        entries: [],
        truncated: false,
        error: (err as Error).message
      };
    }
  }

  static sanitizeTransferFileName(rawName: string, fallback: string = 'upload.bin'): string {
    const cleaned = (rawName || '')
      .replace(/[\u0000-\u001f\u007f]/g, '')
      .replace(/[\\/:*?"<>|]/g, '_')
      .trim();
    if (!cleaned || cleaned === '.' || cleaned === '..') {
      return fallback;
    }
    return cleaned;
  }

  static resolveUniquePath(dir: string, safeName: string): string {
    const cleanName = HostCompanionService.sanitizeTransferFileName(safeName, 'download.bin');
    const dotIdx = cleanName.lastIndexOf('.');
    const base = dotIdx > 0 ? cleanName.substring(0, dotIdx) : cleanName;
    const ext = dotIdx > 0 ? cleanName.substring(dotIdx) : '';
    let candidate = `${dir}/${cleanName}`;
    for (let idx = 1; idx < 1000; idx++) {
      let exists = false;
      try {
        exists = fileIo.accessSync(candidate);
      } catch (_e) {
        exists = false;
      }
      if (!exists) {
        return candidate;
      }
      candidate = `${dir}/${base} (${idx})${ext}`;
    }
    return `${dir}/${base}_${Date.now()}${ext}`;
  }

  static cleanupStaleUploadStaging(cacheDir?: string, maxAgeMs: number = STALE_STAGE_MAX_AGE_MS): void {
    const filesDir = PreferencesUtil.getFilesDir();
    const dirs: string[] = [];
    if (cacheDir) dirs.push(`${cacheDir}/piulink_upload_tmp`);
    if (filesDir && `${filesDir}/piulink_upload_tmp` !== `${cacheDir}/piulink_upload_tmp`) {
      dirs.push(`${filesDir}/piulink_upload_tmp`);
    }
    const nowMs = Date.now();
    for (const dir of dirs) {
      try {
        if (!fileIo.accessSync(dir)) continue;
        const entries = fileIo.listFileSync(dir);
        for (const name of entries) {
          const full = `${dir}/${name}`;
          try {
            const st = fileIo.statSync(full);
            const mtimeMs = (st.mtime || 0) * 1000;
            if (maxAgeMs <= 0 || mtimeMs <= 0 || (nowMs - mtimeMs) >= maxAgeMs) {
              fileIo.unlinkSync(full);
            }
          } catch (_entryErr) {
            // ignore single-entry cleanup error
          }
        }
      } catch (_dirErr) {
        // ignore missing staging dir
      }
    }
  }

  private static readSmallBytes(path: string, maxBytes: number = MAX_PEM_READ_BYTES): Uint8Array {
    const st = fileIo.statSync(path);
    if (st.size <= 0 || st.size > maxBytes) {
      throw new Error(`凭据文件大小异常 (${st.size} 字节)`);
    }
    const out = new Uint8Array(st.size);
    const chunkBuf = new ArrayBuffer(Math.min(16384, st.size));
    const chunkView = new Uint8Array(chunkBuf);
    const f = fileIo.openSync(path, fileIo.OpenMode.READ_ONLY);
    try {
      let totalRead = 0;
      while (totalRead < st.size) {
        const remaining = st.size - totalRead;
        const readLen = fileIo.readSync(f.fd, chunkBuf, {
          offset: totalRead,
          length: Math.min(chunkBuf.byteLength, remaining)
        });
        if (readLen <= 0) {
          throw new Error(`读取凭据文件不完整 (${totalRead}/${st.size})`);
        }
        out.set(chunkView.subarray(0, readLen), totalRead);
        totalRead += readLen;
      }
    } finally {
      fileIo.closeSync(f);
    }
    return out;
  }

  static async downloadTransferFile(
    host: string,
    companionPort: number,
    remotePath: string,
    destPath: string,
    serverCert?: string,
    onProgress?: (received: number, total: number) => void
  ): Promise<TransferDownloadResult> {
    const port = companionPort > 0 ? companionPort : DEFAULT_COMPANION_PORT;
    const filesDir = PreferencesUtil.getFilesDir();
    if (!filesDir) {
      return { ok: false, error: '未找到客户端证书目录' };
    }
    const certPath = `${filesDir}/client_cert.pem`;
    const keyPath = `${filesDir}/client_key.pem`;
    const pinnedCert = HostCompanionService.normalizePinnedCert(serverCert);
    if (!pinnedCert) {
      return { ok: false, error: '缺少主机钉扎证书，已拒绝下载连接' };
    }
    try {
      if (!fileIo.accessSync(certPath) || !fileIo.accessSync(keyPath)) {
        return { ok: false, error: '缺少客户端证书或私钥，无法建立下载连接' };
      }
    } catch (_err) {
      return { ok: false, error: '缺少客户端证书或私钥，无法建立下载连接' };
    }

    let tcp: socket.TCPSocket | undefined = undefined;
    let tls: socket.TLSSocket | undefined = undefined;
    const incomingFile = new IncomingFileState();
    const tmpPath = `${destPath}.${Date.now()}_${Math.floor(Math.random() * 100000)}.part`;

    try {
      tcp = await connectTcp(host, port);
      tls = socket.constructTLSSocketInstance(tcp);

      let headerParsed = false;
      let headerBuf = new Uint8Array(INITIAL_HEADER_BUF_BYTES);
      let headerLen = 0;
      let statusCode = 0;
      let expectedLength = -1;
      let fileName = '';
      let bytesWritten = 0;
      let streamError: string = '';
      let finished = false;
      let isErrorBody = false;
      const errorChunks: Uint8Array[] = [];
      let errorBodyBytes = 0;
      let resolveDone: (() => void) | undefined = undefined;

      const donePromise = new Promise<void>((resolve) => {
        resolveDone = resolve;
      });

      const parseErrorMessage = (): string => {
        let errDetail = `HTTP ${statusCode}`;
        if (errorBodyBytes <= 0) {
          return errDetail;
        }
        try {
          const combined = new Uint8Array(errorBodyBytes);
          let off = 0;
          for (const chunk of errorChunks) {
            combined.set(chunk, off);
            off += chunk.length;
          }
          const errText = StringUtil.uint8ArrayToString(combined);
          const errJson = JSON.parse(errText) as TransferPairResponse;
          if (errJson?.error) {
            errDetail = errJson.error;
          }
        } catch (_e) {
          // ignore non-JSON error body
        }
        return errDetail;
      };

      const finish = (errMsg?: string): void => {
        if (errMsg && !streamError) {
          streamError = errMsg;
        }
        if (!finished) {
          finished = true;
          resolveDone?.();
        }
      };

      const findHeaderEnd = (buf: Uint8Array, len: number): number => {
        for (let i = 0; i <= len - 4; i++) {
          if (buf[i] === 13 && buf[i + 1] === 10 && buf[i + 2] === 13 && buf[i + 3] === 10) {
            return i;
          }
        }
        return -1;
      };

      const appendErrorChunk = (data: Uint8Array): void => {
        if (data.length === 0) return;
        const limit = expectedLength >= 0 ? Math.min(expectedLength, MAX_ERROR_BODY_BYTES) : MAX_ERROR_BODY_BYTES;
        const room = limit - errorBodyBytes;
        if (room > 0) {
          const piece = data.length > room ? data.slice(0, room) : data.slice(0);
          errorChunks.push(piece);
          errorBodyBytes += piece.length;
        }
        if (errorBodyBytes >= limit) {
          finish(parseErrorMessage());
        }
      };

      const writeChunk = (data: Uint8Array): void => {
        if (data.length === 0 || !incomingFile.file) {
          return;
        }
        let effective = data;
        if (expectedLength >= 0) {
          const remaining = expectedLength - bytesWritten;
          if (remaining <= 0) {
            finish();
            return;
          }
          if (effective.length > remaining) {
            effective = effective.subarray(0, remaining);
          }
        }
        const slice = effective.byteOffset === 0 && effective.byteLength === effective.buffer.byteLength
          ? effective.buffer
          : effective.slice(0).buffer;
        fileIo.writeSync(incomingFile.file.fd, slice);
        bytesWritten += effective.length;
        onProgress?.(bytesWritten, expectedLength);
        if (expectedLength >= 0 && bytesWritten >= expectedLength) {
          finish();
        }
      };

      tls.on('message', (info: socket.SocketMessageInfo) => {
        if (finished) {
          return;
        }
        try {
          const incoming = new Uint8Array(info.message);
          if (!headerParsed) {
            if (headerLen + incoming.length > MAX_HEADER_BYTES) {
              finish('响应头过大');
              return;
            }
            if (headerLen + incoming.length > headerBuf.length) {
              const grown = new Uint8Array(MAX_HEADER_BYTES);
              grown.set(headerBuf.subarray(0, headerLen), 0);
              headerBuf = grown;
            }
            headerBuf.set(incoming, headerLen);
            headerLen += incoming.length;

            const sepIdx = findHeaderEnd(headerBuf, headerLen);
            if (sepIdx < 0) {
              return;
            }

            const headerText = StringUtil.uint8ArrayToString(headerBuf.subarray(0, sepIdx));
            const remainder = headerBuf.slice(sepIdx + 4, headerLen);
            headerBuf = new Uint8Array(0);
            headerLen = 0;
            headerParsed = true;

            const lines = headerText.split('\r\n');
            const statusMatch = /^HTTP\/1\.[01]\s+(\d{3})/.exec(lines[0] || '');
            statusCode = statusMatch ? parseInt(statusMatch[1], 10) : 0;
            let transferEncoding = '';
            for (let i = 1; i < lines.length; i++) {
              const colon = lines[i].indexOf(':');
              if (colon < 1) continue;
              const k = lines[i].slice(0, colon).trim().toLowerCase();
              const v = lines[i].slice(colon + 1).trim();
              if (k === 'content-length') {
                const parsedLen = parseInt(v, 10);
                if (!isNaN(parsedLen) && parsedLen >= 0) {
                  expectedLength = parsedLen;
                }
              } else if (k === 'transfer-encoding') {
                transferEncoding = v.toLowerCase();
              } else if (k === 'x-file-name') {
                let decoded = v;
                try {
                  decoded = decodeURIComponent(v);
                } catch (_e) {
                  decoded = v;
                }
                fileName = HostCompanionService.sanitizeTransferFileName(decoded, 'download.bin');
              }
            }

            if (statusCode !== 200) {
              isErrorBody = true;
              if (expectedLength === 0) {
                finish(parseErrorMessage());
              } else if (remainder.length > 0) {
                appendErrorChunk(remainder);
              }
              return;
            }

            if (transferEncoding.includes('chunked')) {
              finish('不支持分块传输编码 (Transfer-Encoding: chunked)');
              return;
            }
            if (expectedLength < 0) {
              finish('响应缺少 Content-Length，无法校验下载完整性');
              return;
            }

            incomingFile.file = fileIo.openSync(
              tmpPath,
              fileIo.OpenMode.CREATE | fileIo.OpenMode.WRITE_ONLY | fileIo.OpenMode.TRUNC
            );
            if (expectedLength === 0) {
              onProgress?.(0, 0);
              finish();
              return;
            }
            if (remainder.length > 0) {
              writeChunk(remainder);
            }
          } else if (isErrorBody) {
            appendErrorChunk(incoming);
          } else {
            writeChunk(incoming);
          }
        } catch (err) {
          finish((err as Error).message || '写入文件失败');
        }
      });

      tls.on('close', () => {
        if (!finished) {
          if (!headerParsed) {
            finish('连接在收到响应头前关闭');
          } else if (isErrorBody) {
            finish(parseErrorMessage());
          } else if (expectedLength < 0) {
            finish('连接关闭且响应缺少 Content-Length，无法确认下载完整');
          } else if (bytesWritten < expectedLength) {
            finish(`下载未完成 (${bytesWritten}/${expectedLength})`);
          } else {
            finish();
          }
        }
      });

      tls.on('error', () => {
        finish('TLS 下载连接异常');
      });

      await tls.connect({
        address: { address: host, port: port, family: host.includes(':') ? 2 : 1 },
        secureOptions: {
          cert: fileIo.readTextSync(certPath),
          key: fileIo.readTextSync(keyPath)
        },
        skipRemoteValidation: true,
        timeout: 8000
      });

      const remote = await tls.getRemoteCertificate();
      const der = extractRemoteCertificateDer(remote);
      verifyDerCertificateValidity(der);
      if (CryptoUtil.base64Encode(der) !== pinnedCert) {
        throw new Error('主机证书与配对记录不符');
      }

      const payload: TransferPathPayload = { path: remotePath };
      const bodyStr = JSON.stringify(payload);
      const bodyBytes = StringUtil.stringToUint8Array(bodyStr);
      const authority = `${formatAddressForUrl(host)}:${port}`;
      const reqHead =
        `POST /v1/transfer/download HTTP/1.1\r\n` +
        `Host: ${authority}\r\n` +
        `Content-Type: application/json\r\n` +
        `Content-Length: ${bodyBytes.byteLength}\r\n` +
        `Connection: close\r\n\r\n`;
      const headBytes = StringUtil.stringToUint8Array(reqHead);
      const fullReq = new Uint8Array(headBytes.byteLength + bodyBytes.byteLength);
      fullReq.set(headBytes, 0);
      fullReq.set(bodyBytes, headBytes.byteLength);
      await tls.send(fullReq.buffer);

      await donePromise;

      if (incomingFile.file) {
        try {
          try { fileIo.fsyncSync(incomingFile.file.fd); } catch (_syncErr) {}
          fileIo.closeSync(incomingFile.file);
        } catch (_e) {
          // ignore
        }
        incomingFile.file = undefined;
      }

      if (streamError) {
        try {
          fileIo.unlinkSync(tmpPath);
        } catch (_e) {
          // ignore
        }
        return { ok: false, error: streamError };
      }

      const slashIdx = destPath.lastIndexOf('/');
      const destDir = slashIdx > 0 ? destPath.substring(0, slashIdx) : '.';
      const baseName = slashIdx >= 0 ? destPath.substring(slashIdx + 1) : destPath;
      const finalDestPath = HostCompanionService.resolveUniquePath(destDir, baseName);
      fileIo.renameSync(tmpPath, finalDestPath);
      const fallbackName = HostCompanionService.sanitizeTransferFileName(
        remotePath.split(/[\\/]/).pop() || 'download.bin',
        'download.bin'
      );
      return {
        ok: true,
        fileName: fileName || fallbackName,
        destPath: finalDestPath,
        bytesWritten: bytesWritten
      };
    } catch (err) {
      try {
        if (fileIo.accessSync(tmpPath)) {
          fileIo.unlinkSync(tmpPath);
        }
      } catch (_cleanupErr) {
        // ignore
      }
      return {
        ok: false,
        error: (err as Error).message || '下载失败'
      };
    } finally {
      if (incomingFile.file) {
        try {
          fileIo.closeSync(incomingFile.file);
        } catch (_e) {
          // ignore
        }
      }
      if (tls) {
        tls.close().catch(() => {});
      } else if (tcp) {
        tcp.close().catch(() => {});
      }
    }
  }

  private static cancelledUploadTaskIds: Set<number> = new Set<number>();

  static cancelTransferUpload(taskId: number): boolean {
    if (taskId <= 0) {
      return false;
    }
    HostCompanionService.cancelledUploadTaskIds.add(taskId);
    return MoonBridge.mobileCancelSendFile(taskId);
  }

  static async uploadTransferFile(
    host: string,
    companionPort: number,
    fileUri: string,
    fileName: string,
    serverCert?: string,
    onProgress?: (sent: number, total: number) => void,
    tunnelFilePort: number = 0,
    taskId: number = 0,
    cacheDir?: string
  ): Promise<TransferUploadResult> {
    if (!host || !host.trim()) {
      return { ok: false, error: '缺少有效的主机地址' };
    }
    if (!fileUri || !fileUri.trim()) {
      return { ok: false, error: '缺少待上传的文件 URI' };
    }
    const port = companionPort > 0 ? companionPort : DEFAULT_COMPANION_PORT;
    const filesDir = PreferencesUtil.getFilesDir();
    if (!filesDir) {
      return { ok: false, error: '未找到客户端证书目录' };
    }
    const certPath = `${filesDir}/client_cert.pem`;
    const keyPath = `${filesDir}/client_key.pem`;
    const pinnedCert = HostCompanionService.normalizePinnedCert(serverCert);
    if (!pinnedCert) {
      return { ok: false, error: '缺少主机钉扎证书，已拒绝上传连接' };
    }
    try {
      if (!fileIo.accessSync(certPath) || !fileIo.accessSync(keyPath)) {
        return { ok: false, error: '缺少客户端证书或私钥，无法建立上传连接' };
      }
    } catch (_err) {
      return { ok: false, error: '缺少客户端证书或私钥，无法建立上传连接' };
    }

    const safeFileName = HostCompanionService.sanitizeTransferFileName(fileName, 'upload.bin');
    const stageBaseDir = `${cacheDir || filesDir}/piulink_upload_tmp`;
    HostCompanionService.cleanupStaleUploadStaging(cacheDir);
    let stagedPath = '';
    let stagedDir = '';
    let inFile: fileIo.File | undefined = undefined;
    let outFile: fileIo.File | undefined = undefined;

    try {
      const clientCertPem = HostCompanionService.readSmallBytes(certPath);
      const clientKeyPem = HostCompanionService.readSmallBytes(keyPath);
      const rawHostCert = buffer.from(pinnedCert, 'base64');
      const hostCertDer = new Uint8Array(rawHostCert.buffer, rawHostCert.byteOffset, rawHostCert.length);

      inFile = fileIo.openSync(fileUri, fileIo.OpenMode.READ_ONLY);
      const stat = fileIo.statSync(inFile.fd);
      const totalSize = stat.size;
      if (totalSize < 0 || totalSize > MAX_UPLOAD_BYTES) {
        return { ok: false, error: '请选择不超过 2 GiB 的单个文件' };
      }

      let uploadFilePath = '';
      const trimmedUri = fileUri.trim();
      const uriBase = trimmedUri.split(/[\\/]/).pop() || '';
      if (!trimmedUri.includes('://') && uriBase === safeFileName) {
        try {
          if (fileIo.accessSync(trimmedUri)) {
            uploadFilePath = trimmedUri;
          }
        } catch (_directErr) {
          uploadFilePath = '';
        }
      }

      if (!uploadFilePath) {
        try {
          fileIo.mkdirSync(stageBaseDir, true);
        } catch (_mkdirErr) {
          // already exists
        }
        try {
          const freeBytes = await statfs.getFreeSize(stageBaseDir);
          if (freeBytes >= 0 && totalSize > 0 && freeBytes < totalSize + 1024 * 1024) {
            return { ok: false, error: '设备可用存储空间不足，无法暂存待上传文件' };
          }
        } catch (_spaceErr) {
          // ignore if statvfs is unavailable on this path
        }
        // The native sender uses the basename as the remote display name.
        const uniqueDir = `${stageBaseDir}/${Date.now()}_${Math.floor(Math.random() * 100000)}`;
        fileIo.mkdirSync(uniqueDir);
        stagedDir = uniqueDir;
        stagedPath = `${stagedDir}/${safeFileName}`;
        outFile = fileIo.openSync(
          stagedPath,
          fileIo.OpenMode.CREATE | fileIo.OpenMode.WRITE_ONLY | fileIo.OpenMode.TRUNC
        );
        if (totalSize > 0) {
          await fileIo.copyFile(inFile.fd, outFile.fd);
          const stagedStat = fileIo.statSync(outFile.fd);
          if (stagedStat.size !== totalSize) {
            return { ok: false, error: `暂存本地文件未完成 (${stagedStat.size}/${totalSize})` };
          }
        }
        fileIo.closeSync(outFile);
        outFile = undefined;
        uploadFilePath = stagedPath;
      }
      fileIo.closeSync(inFile);
      inFile = undefined;

      if (taskId > 0 && HostCompanionService.cancelledUploadTaskIds.has(taskId)) {
        HostCompanionService.cancelledUploadTaskIds.delete(taskId);
        return { ok: false, error: '已取消文件上传' };
      }

      const normalizedHost = host.trim().replace(/^\[/, '').replace(/\]$/, '');
      const deviceName = deviceInfo.marketName || deviceInfo.productModel || 'HarmonyOS';
      const nativeRes = await MoonBridge.mobileSendFile(
        normalizedHost,
        port,
        tunnelFilePort > 0 ? tunnelFilePort : 0,
        hostCertDer,
        clientCertPem,
        clientKeyPem,
        deviceName,
        uploadFilePath,
        taskId > 0 ? taskId : 0,
        onProgress
      );
      if (taskId > 0) {
        HostCompanionService.cancelledUploadTaskIds.delete(taskId);
      }

      if (!nativeRes || typeof nativeRes.code !== 'number') {
        return { ok: false, error: '底层文件传输返回值格式无效' };
      }
      if (nativeRes.code === 0) {
        return {
          ok: true,
          fileName: safeFileName,
          size: totalSize,
          statusCode: 200
        };
      }
      if (nativeRes.code === -2) {
        return {
          ok: false,
          error: nativeRes.error || '主机未确认保存，重试前请检查电脑的下载文件夹'
        };
      }
      return {
        ok: false,
        error: nativeRes.error || '上传文件失败'
      };
    } catch (err) {
      return {
        ok: false,
        error: (err as Error).message || '上传失败'
      };
    } finally {
      if (outFile) {
        try {
          fileIo.closeSync(outFile);
        } catch (_e) {
          // ignore
        }
      }
      if (inFile) {
        try {
          fileIo.closeSync(inFile);
        } catch (_e) {
          // ignore
        }
      }
      if (stagedPath) {
        try {
          fileIo.unlinkSync(stagedPath);
        } catch (unlinkErr) {
          Logger.warn(TAG, `Failed to remove staged upload file: ${(unlinkErr as Error).message || String(unlinkErr)}`);
        }
      }
      if (stagedDir) {
        try {
          fileIo.rmdirSync(stagedDir);
        } catch (_ignored) {
          Logger.warn(TAG, 'Failed to remove staged upload directory');
        }
      }
    }
  }
}


// Created by the receive callback and closed by the request completion path.
class IncomingFileState {
  file?: fileIo.File;
}
