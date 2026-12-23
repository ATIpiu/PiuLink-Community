/*
 * PiuLink for HarmonyOS - Host Companion Service (port 48011 mTLS)
 * Covers /v1/displays, /v1/displays/select, /v1/displays/session,
 * /v1/displays/lease, /v1/displays/input-status, /v1/displays/clipboard,
 * and /v1/transfer/pair.
 */

import socket from '@ohos.net.socket';
import { fileIo } from '@kit.CoreFileKit';
import { HttpClient, HttpClientConfig, HttpResponse } from '../utils/HttpClient';
import { CryptoUtil } from '../utils/CryptoUtil';
import { formatAddressForUrl } from '../utils/NetHelper';
import { PreferencesUtil } from '../utils/PreferencesUtil';
import { StringUtil } from '../utils/StringUtil';
import { Logger } from '../common/Logger';
import { connectTcp } from './DeviceAccess';

const TAG = 'HostCompanionService';
export const DEFAULT_COMPANION_PORT = 48011;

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
        HostCompanionService.buildMtlsConfig(serverCert, 4000, 15000)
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
        HostCompanionService.buildMtlsConfig(serverCert, 4000, 15000)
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
    let outFile: fileIo.File | undefined = undefined;

    try {
      tcp = await connectTcp(host, port);
      tls = socket.constructTLSSocketInstance(tcp);

      let headerParsed = false;
      let headerBuf = new Uint8Array(0);
      let statusCode = 0;
      let expectedLength = -1;
      let fileName = '';
      let bytesWritten = 0;
      let streamError: string = '';
      let finished = false;
      let resolveDone: (() => void) | undefined = undefined;

      const donePromise = new Promise<void>((resolve) => {
        resolveDone = resolve;
      });

      const finish = (errMsg?: string): void => {
        if (errMsg && !streamError) {
          streamError = errMsg;
        }
        if (!finished) {
          finished = true;
          resolveDone?.();
        }
      };

      const findHeaderEnd = (buf: Uint8Array): number => {
        for (let i = 0; i <= buf.length - 4; i++) {
          if (buf[i] === 13 && buf[i + 1] === 10 && buf[i + 2] === 13 && buf[i + 3] === 10) {
            return i;
          }
        }
        return -1;
      };

      const writeChunk = (data: Uint8Array): void => {
        if (data.length === 0 || !outFile) {
          return;
        }
        const slice = data.byteOffset === 0 && data.byteLength === data.buffer.byteLength
          ? data.buffer
          : data.slice(0).buffer;
        fileIo.writeSync(outFile.fd, slice);
        bytesWritten += data.length;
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
            const combined = new Uint8Array(headerBuf.length + incoming.length);
            combined.set(headerBuf, 0);
            combined.set(incoming, headerBuf.length);
            headerBuf = combined;

            const sepIdx = findHeaderEnd(headerBuf);
            if (sepIdx < 0) {
              if (headerBuf.length > 16384) {
                finish('响应头过大');
              }
              return;
            }

            const headerText = StringUtil.uint8ArrayToString(headerBuf.slice(0, sepIdx));
            const remainder = headerBuf.slice(sepIdx + 4);
            headerBuf = new Uint8Array(0);
            headerParsed = true;

            const lines = headerText.split('\r\n');
            const statusMatch = /^HTTP\/1\.[01]\s+(\d{3})/.exec(lines[0] || '');
            statusCode = statusMatch ? parseInt(statusMatch[1], 10) : 0;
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
              } else if (k === 'x-file-name') {
                try {
                  fileName = decodeURIComponent(v);
                } catch (_e) {
                  fileName = v;
                }
              }
            }

            if (statusCode !== 200) {
              let errDetail = `HTTP ${statusCode}`;
              if (remainder.length > 0) {
                try {
                  const errText = StringUtil.uint8ArrayToString(remainder);
                  const errJson = JSON.parse(errText) as TransferPairResponse;
                  if (errJson?.error) {
                    errDetail = errJson.error;
                  }
                } catch (_e) {
                  // ignore
                }
              }
              finish(errDetail);
              return;
            }

            outFile = fileIo.openSync(
              destPath,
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
          } else if (expectedLength >= 0 && bytesWritten < expectedLength) {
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

      if (pinnedCert) {
        const remote = await tls.getRemoteCertificate();
        const der = remote.encodingFormat === 1
          ? CryptoUtil.pemToDer(StringUtil.uint8ArrayToString(remote.data))
          : remote.data;
        if (CryptoUtil.base64Encode(der) !== pinnedCert) {
          throw new Error('主机证书与配对记录不符');
        }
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

      if (streamError) {
        return { ok: false, error: streamError };
      }
      return {
        ok: true,
        fileName: fileName || remotePath.split(/[\\/]/).pop() || 'download.bin',
        destPath: destPath,
        bytesWritten: bytesWritten
      };
    } catch (err) {
      return {
        ok: false,
        error: (err as Error).message || '下载失败'
      };
    } finally {
      if (outFile) {
        try {
          fileIo.closeSync(outFile);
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

  static async uploadTransferFile(
    host: string,
    companionPort: number,
    fileUri: string,
    fileName: string,
    serverCert?: string,
    onProgress?: (sent: number, total: number) => void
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

    let inFile: fileIo.File | undefined = undefined;
    let tcp: socket.TCPSocket | undefined = undefined;
    let tls: socket.TLSSocket | undefined = undefined;

    try {
      inFile = fileIo.openSync(fileUri, fileIo.OpenMode.READ_ONLY);
      const stat = fileIo.statSync(inFile.fd);
      const totalSize = stat.size;
      if (totalSize < 0) {
        return { ok: false, error: '无法读取有效的本地文件大小' };
      }

      const safeFileName = (fileName || 'upload.bin').trim() || 'upload.bin';
      const encodedFileName = encodeURIComponent(safeFileName);

      tcp = await connectTcp(host, port);
      tls = socket.constructTLSSocketInstance(tcp);

      let headerParsed = false;
      let headerBuf = new Uint8Array(0);
      let respBody = new Uint8Array(0);
      let statusCode = 0;
      let expectedLength = -1;
      let streamError = '';
      let finished = false;
      let resolveDone: (() => void) | undefined = undefined;

      const donePromise = new Promise<void>((resolve) => {
        resolveDone = resolve;
      });

      const finish = (errMsg?: string): void => {
        if (errMsg && !streamError) {
          streamError = errMsg;
        }
        if (!finished) {
          finished = true;
          resolveDone?.();
        }
      };

      const findHeaderEnd = (buf: Uint8Array): number => {
        for (let i = 0; i <= buf.length - 4; i++) {
          if (buf[i] === 13 && buf[i + 1] === 10 && buf[i + 2] === 13 && buf[i + 3] === 10) {
            return i;
          }
        }
        return -1;
      };

      const appendBody = (data: Uint8Array): void => {
        if (data.length > 0) {
          const combined = new Uint8Array(respBody.length + data.length);
          combined.set(respBody, 0);
          combined.set(data, respBody.length);
          respBody = combined;
        }
        if (expectedLength >= 0 && respBody.length >= expectedLength) {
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
            const combined = new Uint8Array(headerBuf.length + incoming.length);
            combined.set(headerBuf, 0);
            combined.set(incoming, headerBuf.length);
            headerBuf = combined;

            const sepIdx = findHeaderEnd(headerBuf);
            if (sepIdx < 0) {
              if (headerBuf.length > 16384) {
                finish('响应头过大');
              }
              return;
            }

            const headerText = StringUtil.uint8ArrayToString(headerBuf.slice(0, sepIdx));
            const remainder = headerBuf.slice(sepIdx + 4);
            headerBuf = new Uint8Array(0);
            headerParsed = true;

            const lines = headerText.split('\r\n');
            const statusMatch = /^HTTP\/1\.[01]\s+(\d{3})/.exec(lines[0] || '');
            statusCode = statusMatch ? parseInt(statusMatch[1], 10) : 0;
            for (let i = 1; i < lines.length; i++) {
              const colon = lines[i].indexOf(':');
              if (colon < 1) {
                continue;
              }
              const k = lines[i].slice(0, colon).trim().toLowerCase();
              const v = lines[i].slice(colon + 1).trim();
              if (k === 'content-length') {
                const parsedLen = parseInt(v, 10);
                if (!isNaN(parsedLen) && parsedLen >= 0) {
                  expectedLength = parsedLen;
                }
              }
            }

            if (expectedLength === 0) {
              finish();
              return;
            }
            appendBody(remainder);
          } else {
            appendBody(incoming);
          }
        } catch (err) {
          finish((err as Error).message || '读取上传响应失败');
        }
      });

      tls.on('close', () => {
        if (!finished) {
          if (!headerParsed) {
            finish('连接在收到响应头前关闭');
          } else if (expectedLength >= 0 && respBody.length < expectedLength) {
            finish(`上传响应未完成 (${respBody.length}/${expectedLength})`);
          } else {
            finish();
          }
        }
      });

      tls.on('error', () => {
        finish('TLS 上传连接异常');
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
      const der = remote.encodingFormat === 1
        ? CryptoUtil.pemToDer(StringUtil.uint8ArrayToString(remote.data))
        : remote.data;
      if (CryptoUtil.base64Encode(der) !== pinnedCert) {
        throw new Error('主机证书与配对记录不符');
      }

      const authority = `${formatAddressForUrl(host)}:${port}`;
      const reqHead =
        `POST /v1/transfer/upload HTTP/1.1\r\n` +
        `Host: ${authority}\r\n` +
        `X-PiuLink-Filename: ${encodedFileName}\r\n` +
        `Content-Type: application/octet-stream\r\n` +
        `Content-Length: ${totalSize}\r\n` +
        `Connection: close\r\n\r\n`;
      const headBytes = StringUtil.stringToUint8Array(reqHead);
      const headBuf = headBytes.byteOffset === 0 && headBytes.byteLength === headBytes.buffer.byteLength
        ? headBytes.buffer
        : headBytes.slice(0).buffer;
      await tls.send(headBuf);

      if (totalSize === 0) {
        onProgress?.(0, 0);
      } else {
        const chunkSize = 65536;
        const readBuf = new ArrayBuffer(chunkSize);
        let sent = 0;
        while (sent < totalSize) {
          if (finished) {
            break;
          }
          const readLen = fileIo.readSync(inFile.fd, readBuf);
          if (readLen <= 0) {
            break;
          }
          const chunkPayload = readBuf.slice(0, readLen);
          try {
            await tls.send(chunkPayload);
          } catch (sendErr) {
            if (finished) {
              break;
            }
            throw sendErr as Error;
          }
          sent += readLen;
          onProgress?.(sent, totalSize);
        }
        if (!finished && sent < totalSize) {
          return {
            ok: false,
            error: `读取本地文件未完成 (${sent}/${totalSize})`
          };
        }
      }

      await donePromise;

      if (streamError && !headerParsed) {
        return { ok: false, error: streamError };
      }

      const bodyText = respBody.length > 0 ? StringUtil.uint8ArrayToString(respBody).trim() : '';
      let parsed: TransferUploadWireReply | null = null;
      if (bodyText.length > 0) {
        try {
          parsed = JSON.parse(bodyText) as TransferUploadWireReply;
        } catch (_parseErr) {
          parsed = null;
        }
      }

      if (statusCode >= 200 && statusCode < 300) {
        if (streamError) {
          return { ok: false, statusCode: statusCode, error: streamError };
        }
        if (parsed && parsed.ok === true) {
          return {
            ok: true,
            fileName: parsed.fileName ?? safeFileName,
            size: parsed.size ?? totalSize,
            savedPath: parsed.savedPath,
            statusCode: statusCode
          };
        }
        if (parsed && parsed.ok === false) {
          return {
            ok: false,
            statusCode: statusCode,
            error: parsed.error || '主机拒绝了文件上传'
          };
        }
        return {
          ok: false,
          statusCode: statusCode,
          error: '上传响应格式无效，未收到主机确认'
        };
      }

      if (statusCode === 401) {
        return {
          ok: false,
          statusCode: statusCode,
          error: parsed?.error || '未授权上传（HTTP 401），请确认已配对并重新验证'
        };
      }
      if (statusCode === 403) {
        return {
          ok: false,
          statusCode: statusCode,
          error: parsed?.error || '主机拒绝上传（HTTP 403），请确认主机已授权文件传输'
        };
      }
      if (statusCode === 413) {
        return {
          ok: false,
          statusCode: statusCode,
          error: parsed?.error || '文件过大，超过主机上传大小限制（HTTP 413）'
        };
      }
      if (statusCode >= 400 && statusCode < 500) {
        return {
          ok: false,
          statusCode: statusCode,
          error: parsed?.error || `上传请求被拒绝（HTTP ${statusCode}）`
        };
      }
      if (statusCode >= 500) {
        return {
          ok: false,
          statusCode: statusCode,
          error: parsed?.error || `主机处理上传失败（HTTP ${statusCode}）`
        };
      }
      return {
        ok: false,
        statusCode: statusCode,
        error: streamError || parsed?.error || `上传失败（HTTP ${statusCode}）`
      };
    } catch (err) {
      return {
        ok: false,
        error: (err as Error).message || '上传失败'
      };
    } finally {
      if (inFile) {
        try {
          fileIo.closeSync(inFile);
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
}
