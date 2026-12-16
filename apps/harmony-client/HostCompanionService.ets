/*
 * PiuLink for HarmonyOS - Host Companion Service (port 48011 mTLS)
 * Covers /v1/displays, /v1/displays/select, /v1/displays/session,
 * /v1/displays/lease, /v1/displays/input-status, /v1/displays/clipboard,
 * and /v1/transfer/pair.
 */

import { HttpClient, HttpClientConfig, HttpResponse } from '../utils/HttpClient';
import { formatAddressForUrl } from '../utils/NetHelper';
import { PreferencesUtil } from '../utils/PreferencesUtil';
import { Logger } from '../common/Logger';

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
    if (pinnedCert && filesDir) {
      return {
        connectTimeout: connectTimeout,
        transferTimeout: transferTimeout,
        pinnedCert: pinnedCert,
        skipServerValidation: false,
        clientCertPath: `${filesDir}/client_cert.pem`,
        clientKeyPath: `${filesDir}/client_key.pem`,
        headers: headers
      };
    }
    return {
      connectTimeout: connectTimeout,
      transferTimeout: transferTimeout,
      pinnedCert: pinnedCert,
      skipServerValidation: !pinnedCert,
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
}
