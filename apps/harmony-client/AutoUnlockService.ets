/*
 * PiuLink for HarmonyOS - Host Auto-Unlock Credential & Trigger Service
 */

import { common } from '@kit.AbilityKit';
import { preferences } from '@kit.ArkData';
import { huks } from '@kit.UniversalKeystoreKit';
import { cryptoFramework } from '@kit.CryptoArchitectureKit';
import { BusinessError } from '@kit.BasicServicesKit';
import { HttpClient, HttpClientConfig, HttpResponse } from '../utils/HttpClient';
import { formatAddressForUrl } from '../utils/NetHelper';
import { PreferencesUtil } from '../utils/PreferencesUtil';
import { CryptoUtil } from '../utils/CryptoUtil';
import { StringUtil } from '../utils/StringUtil';
import { Logger } from '../common/Logger';

const TAG = 'AutoUnlockService';
const PREFS_NAME = 'piulink_auto_unlock';
const KEY_PREFIX = 'cred_';
const HUKS_AES_ALIAS = 'PiuLinkAutoUnlockAesV1';
const HUKS_ITEM_NOT_EXIST = 12000011;
const ENC_PREFIX = 'huks-aesgcm-v1:';
const GCM_NONCE_BYTES = 12;
const GCM_TAG_BYTES = 16;

export type AutoUnlockCredentialState = 'ok' | 'empty' | 'decrypt_error';

export interface AutoUnlockCredentialReadResult {
  state: AutoUnlockCredentialState;
  credential: string;
  error?: string;
}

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

  private static buildMtlsConfig(serverCert?: string): HttpClientConfig | null {
    const pinnedCert = AutoUnlockService.normalizePinnedCert(serverCert);
    const filesDir = PreferencesUtil.getFilesDir();
    if (!pinnedCert || !filesDir) {
      return null;
    }
    const headers: Record<string, string> = {
      'Content-Type': 'application/json'
    };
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

  private static async ensureHuksAesKey(): Promise<void> {
    let keyExists = false;
    try {
      keyExists = await huks.isKeyItemExist(HUKS_AES_ALIAS, { properties: [] });
    } catch (error) {
      const keyError = error as BusinessError;
      if (keyError.code !== HUKS_ITEM_NOT_EXIST) {
        throw new Error(`HUKS key check failed (${keyError.code}): ${keyError.message}`);
      }
    }
    if (!keyExists) {
      const genProps: huks.HuksParam[] = [
        { tag: huks.HuksTag.HUKS_TAG_ALGORITHM, value: huks.HuksKeyAlg.HUKS_ALG_AES },
        { tag: huks.HuksTag.HUKS_TAG_KEY_SIZE, value: huks.HuksKeySize.HUKS_AES_KEY_SIZE_256 },
        {
          tag: huks.HuksTag.HUKS_TAG_PURPOSE,
          value: huks.HuksKeyPurpose.HUKS_KEY_PURPOSE_ENCRYPT | huks.HuksKeyPurpose.HUKS_KEY_PURPOSE_DECRYPT
        },
        { tag: huks.HuksTag.HUKS_TAG_BLOCK_MODE, value: huks.HuksCipherMode.HUKS_MODE_GCM },
        { tag: huks.HuksTag.HUKS_TAG_PADDING, value: huks.HuksKeyPadding.HUKS_PADDING_NONE }
      ];
      await huks.generateKeyItem(HUKS_AES_ALIAS, { properties: genProps });
    }
  }

  private static async encryptCredential(hostUuid: string, plaintext: string): Promise<string> {
    await AutoUnlockService.ensureHuksAesKey();
    const random = cryptoFramework.createRandom();
    const nonceBlob = await random.generateRandom(GCM_NONCE_BYTES);
    const nonce = nonceBlob.data;
    const aad = StringUtil.stringToUint8Array(`auto-unlock:${hostUuid.trim().toLowerCase()}`);
    const encProps: huks.HuksParam[] = [
      { tag: huks.HuksTag.HUKS_TAG_ALGORITHM, value: huks.HuksKeyAlg.HUKS_ALG_AES },
      { tag: huks.HuksTag.HUKS_TAG_KEY_SIZE, value: huks.HuksKeySize.HUKS_AES_KEY_SIZE_256 },
      { tag: huks.HuksTag.HUKS_TAG_PURPOSE, value: huks.HuksKeyPurpose.HUKS_KEY_PURPOSE_ENCRYPT },
      { tag: huks.HuksTag.HUKS_TAG_BLOCK_MODE, value: huks.HuksCipherMode.HUKS_MODE_GCM },
      { tag: huks.HuksTag.HUKS_TAG_PADDING, value: huks.HuksKeyPadding.HUKS_PADDING_NONE },
      { tag: huks.HuksTag.HUKS_TAG_NONCE, value: nonce },
      { tag: huks.HuksTag.HUKS_TAG_ASSOCIATED_DATA, value: aad }
    ];
    const session = await huks.initSession(HUKS_AES_ALIAS, { properties: encProps });
    try {
      const result = await huks.finishSession(session.handle, {
        properties: encProps,
        inData: StringUtil.stringToUint8Array(plaintext)
      });
      if (!result.outData || result.outData.length <= GCM_TAG_BYTES) {
        throw new Error('HUKS encrypt returned empty ciphertext');
      }
      return `${ENC_PREFIX}${CryptoUtil.base64Encode(nonce)}:${CryptoUtil.base64Encode(result.outData)}`;
    } catch (error) {
      await huks.abortSession(session.handle, { properties: [] }).catch(() => {});
      throw error as Error;
    }
  }

  private static async decryptCredential(hostUuid: string, encoded: string): Promise<string> {
    const body = encoded.substring(ENC_PREFIX.length);
    const sep = body.indexOf(':');
    if (sep <= 0) {
      throw new Error('malformed encrypted credential payload');
    }
    const nonce = CryptoUtil.base64Decode(body.substring(0, sep));
    const combined = CryptoUtil.base64Decode(body.substring(sep + 1));
    if (nonce.length !== GCM_NONCE_BYTES || combined.length <= GCM_TAG_BYTES) {
      throw new Error('corrupted encrypted credential nonce or auth tag');
    }
    const cipherBytes = combined.slice(0, combined.length - GCM_TAG_BYTES);
    const aeTag = combined.slice(combined.length - GCM_TAG_BYTES);
    const aad = StringUtil.stringToUint8Array(`auto-unlock:${hostUuid.trim().toLowerCase()}`);
    const decProps: huks.HuksParam[] = [
      { tag: huks.HuksTag.HUKS_TAG_ALGORITHM, value: huks.HuksKeyAlg.HUKS_ALG_AES },
      { tag: huks.HuksTag.HUKS_TAG_KEY_SIZE, value: huks.HuksKeySize.HUKS_AES_KEY_SIZE_256 },
      { tag: huks.HuksTag.HUKS_TAG_PURPOSE, value: huks.HuksKeyPurpose.HUKS_KEY_PURPOSE_DECRYPT },
      { tag: huks.HuksTag.HUKS_TAG_BLOCK_MODE, value: huks.HuksCipherMode.HUKS_MODE_GCM },
      { tag: huks.HuksTag.HUKS_TAG_PADDING, value: huks.HuksKeyPadding.HUKS_PADDING_NONE },
      { tag: huks.HuksTag.HUKS_TAG_NONCE, value: nonce },
      { tag: huks.HuksTag.HUKS_TAG_ASSOCIATED_DATA, value: aad },
      { tag: huks.HuksTag.HUKS_TAG_AE_TAG, value: aeTag }
    ];
    let session: huks.HuksSessionHandle;
    try {
      session = await huks.initSession(HUKS_AES_ALIAS, { properties: decProps });
    } catch (error) {
      const bizErr = error as BusinessError;
      if (bizErr.code === HUKS_ITEM_NOT_EXIST) {
        throw new Error(`HUKS key missing (${bizErr.code}): credential must be re-saved`);
      }
      throw new Error(`HUKS initSession failed (${bizErr.code ?? 'unknown'}): ${bizErr.message ?? error}`);
    }
    try {
      const result = await huks.finishSession(session.handle, {
        properties: decProps,
        inData: cipherBytes
      });
      if (!result.outData || result.outData.length === 0) {
        throw new Error('HUKS decrypt returned empty plaintext');
      }
      return StringUtil.uint8ArrayToString(result.outData);
    } catch (error) {
      await huks.abortSession(session.handle, { properties: [] }).catch(() => {});
      const bizErr = error as BusinessError;
      throw new Error(`HUKS decrypt failed (${bizErr.code ?? 'unknown'}): ${bizErr.message ?? error}`);
    }
  }

  static async readCredentialResult(
    context: common.Context,
    hostUuid: string
  ): Promise<AutoUnlockCredentialReadResult> {
    if (!hostUuid || !hostUuid.trim()) {
      return { state: 'empty', credential: '' };
    }
    try {
      const prefs = await preferences.getPreferences(context, PREFS_NAME);
      const key = AutoUnlockService.keyFor(hostUuid);
      const val = await prefs.get(key, '');
      if (typeof val !== 'string' || val.length === 0) {
        return { state: 'empty', credential: '' };
      }
      if (val.startsWith(ENC_PREFIX)) {
        try {
          const plaintext = await AutoUnlockService.decryptCredential(hostUuid, val);
          return plaintext.length > 0
            ? { state: 'ok', credential: plaintext }
            : { state: 'decrypt_error', credential: '', error: 'empty decrypted credential' };
        } catch (decErr) {
          const msg = (decErr as Error).message || String(decErr);
          Logger.warn(TAG, `decryptCredential failed for ${hostUuid}: ${msg}`);
          return { state: 'decrypt_error', credential: '', error: msg };
        }
      }
      // Seamless migration of legacy plaintext entry to HUKS AES-256-GCM.
      try {
        const encrypted = await AutoUnlockService.encryptCredential(hostUuid, val);
        await prefs.put(key, encrypted);
        await prefs.flush();
      } catch (migrateErr) {
        Logger.warn(TAG, `legacy credential HUKS migration deferred: ${(migrateErr as Error).message}`);
      }
      return { state: 'ok', credential: val };
    } catch (err) {
      const msg = (err as Error).message || String(err);
      Logger.warn(TAG, `readCredentialResult failed: ${msg}`);
      return { state: 'decrypt_error', credential: '', error: msg };
    }
  }

  static async getCredential(context: common.Context, hostUuid: string): Promise<string> {
    const res = await AutoUnlockService.readCredentialResult(context, hostUuid);
    return res.state === 'ok' ? res.credential : '';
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
      const encrypted = await AutoUnlockService.encryptCredential(hostUuid, credential);
      await prefs.put(key, encrypted);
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
        const trimmed = response.body.trim();
        const inferredContentType = trimmed.startsWith('<') ? 'text/html' : 'text/plain';
        Logger.warn(
          TAG,
          `parseReply JSON parse failed: status=${response.statusCode}, contentType=${inferredContentType}, bodyLen=${response.body.length}`
        );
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
    if (!config) {
      return { ok: false, message: '缺少主机证书或客户端身份文件，请重新配对后再使用自动解锁' };
    }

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
