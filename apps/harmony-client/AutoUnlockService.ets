/*
 * PiuLink for HarmonyOS - Host Auto-Unlock Credential & Trigger Service
 */

import { common } from '@kit.AbilityKit';
import { preferences } from '@kit.ArkData';
import { HttpClient, HttpClientConfig, HttpResponse } from '../utils/HttpClient';
import { formatAddressForUrl } from '../utils/NetHelper';
import { PreferencesUtil } from '../utils/PreferencesUtil';
import { Logger } from '../common/Logger';

const TAG = 'AutoUnlockService';
const PREFS_NAME = 'piulink_auto_unlock';
const KEY_PREFIX = 'cred_';

export interface AutoUnlockResult {
  ok: boolean;
  message: string;
}

interface AutoUnlockRequest {
  credential: string;
}

interface AutoUnlockWireReply {
  ok?: boolean;
  status?: string;
  message?: string;
  error?: string;
}

export class AutoUnlockService {
  private static keyFor(hostUuid: string): string {
    return `${KEY_PREFIX}${hostUuid.trim().toLowerCase()}`;
  }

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

  private static buildMtlsConfig(serverCert?: string): HttpClientConfig {
    const pinnedCert = AutoUnlockService.normalizePinnedCert(serverCert);
    const filesDir = PreferencesUtil.getFilesDir();
    const headers: Record<string, string> = {
      'Content-Type': 'application/json'
    };
    if (pinnedCert && filesDir) {
      return {
        connectTimeout: 4000,
        transferTimeout: 10000,
        pinnedCert: pinnedCert,
        skipServerValidation: false,
        clientCertPath: `${filesDir}/client_cert.pem`,
        clientKeyPath: `${filesDir}/client_key.pem`,
        headers: headers
      };
    }
    return {
      connectTimeout: 4000,
      transferTimeout: 10000,
      pinnedCert: pinnedCert,
      skipServerValidation: !pinnedCert,
      headers: headers
    };
  }

  static async getCredential(context: common.Context, hostUuid: string): Promise<string> {
    if (!hostUuid || !hostUuid.trim()) {
      return '';
    }
    try {
      const prefs = await preferences.getPreferences(context, PREFS_NAME);
      const val = await prefs.get(AutoUnlockService.keyFor(hostUuid), '');
      return typeof val === 'string' ? val : '';
    } catch (err) {
      Logger.warn(TAG, `getCredential failed: ${(err as Error).message}`);
      return '';
    }
  }

  static async setCredential(context: common.Context, hostUuid: string, credential: string): Promise<void> {
    if (!hostUuid || !hostUuid.trim()) {
      return;
    }
    const prefs = await preferences.getPreferences(context, PREFS_NAME);
    const key = AutoUnlockService.keyFor(hostUuid);
    if (!credential) {
      await prefs.delete(key);
    } else {
      await prefs.put(key, credential);
    }
    await prefs.flush();
  }

  static async hasCredential(context: common.Context, hostUuid: string): Promise<boolean> {
    const cred = await AutoUnlockService.getCredential(context, hostUuid);
    return cred.length > 0;
  }

  private static parseReply(response: HttpResponse): AutoUnlockResult {
    let parsed: AutoUnlockWireReply | null = null;
    if (response.body) {
      try {
        parsed = JSON.parse(response.body) as AutoUnlockWireReply;
      } catch (_e) {
        parsed = null;
      }
    }
    if (response.statusCode >= 200 && response.statusCode < 300) {
      return {
        ok: true,
        message: parsed?.message || parsed?.status || '已发送自动解锁请求'
      };
    }
    if (response.statusCode === 401 || response.statusCode === 403) {
      return {
        ok: false,
        message: parsed?.error || '主机拒绝自动解锁请求（请确认已配对并授权）'
      };
    }
    if (response.statusCode === 404) {
      return {
        ok: false,
        message: '目标主机暂不支持自动解锁'
      };
    }
    return {
      ok: false,
      message: parsed?.error || parsed?.message || `自动解锁失败 (HTTP ${response.statusCode})`
    };
  }

  static async triggerAutoUnlock(
    host: string,
    httpsPort: number,
    companionPort: number,
    credential: string,
    serverCert?: string
  ): Promise<AutoUnlockResult> {
    if (!host || !host.trim()) {
      return { ok: false, message: '主机地址无效' };
    }
    if (!credential) {
      return { ok: false, message: '未配置解锁凭据' };
    }

    const formattedHost = formatAddressForUrl(host.trim());
    const primaryPort = httpsPort > 0 ? httpsPort : 48984;
    const fallbackPort = companionPort > 0 ? companionPort : 48011;
    const payload: AutoUnlockRequest = { credential: credential };
    const body = JSON.stringify(payload);
    const config = AutoUnlockService.buildMtlsConfig(serverCert);

    const primaryUrl = `https://${formattedHost}:${primaryPort}/piulink/auto-unlock`;
    try {
      const response = await HttpClient.requestRaw(primaryUrl, 'POST', body, config);
      if (response.statusCode === 404 && fallbackPort !== primaryPort) {
        Logger.info(TAG, `Primary auto-unlock endpoint returned 404 on port ${primaryPort}, trying companion port ${fallbackPort}`);
        const fallbackUrl = `https://${formattedHost}:${fallbackPort}/piulink/auto-unlock`;
        const fallbackResp = await HttpClient.requestRaw(fallbackUrl, 'POST', body, config);
        return AutoUnlockService.parseReply(fallbackResp);
      }
      return AutoUnlockService.parseReply(response);
    } catch (err) {
      Logger.warn(TAG, `triggerAutoUnlock failed on port ${primaryPort}: ${(err as Error).message}`);
      if (fallbackPort !== primaryPort) {
        try {
          const fallbackUrl = `https://${formattedHost}:${fallbackPort}/piulink/auto-unlock`;
          const fallbackResp = await HttpClient.requestRaw(fallbackUrl, 'POST', body, config);
          return AutoUnlockService.parseReply(fallbackResp);
        } catch (fallbackErr) {
          Logger.warn(TAG, `triggerAutoUnlock fallback failed: ${(fallbackErr as Error).message}`);
          return { ok: false, message: `无法连接主机执行解锁: ${(fallbackErr as Error).message}` };
        }
      }
      return { ok: false, message: `无法连接主机执行解锁: ${(err as Error).message}` };
    }
  }
}
