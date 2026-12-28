import connection from '@ohos.net.connection';
import socket from '@ohos.net.socket';
import { fileIo } from '@kit.CoreFileKit';
import { huks } from '@kit.UniversalKeystoreKit';
import { cryptoFramework } from '@kit.CryptoArchitectureKit';
import { BusinessError, deviceInfo } from '@kit.BasicServicesKit';
import { common } from '@kit.AbilityKit';
import { UI } from '../common/UI';
import { StringUtil } from '../utils/StringUtil';
import { CryptoUtil } from '../utils/CryptoUtil';
import { PreferencesUtil } from '../utils/PreferencesUtil';
import { parseAddressAndPort } from '../utils/NetHelper';
import { HttpClient } from '../utils/HttpClient';
import { Logger } from '../common/Logger';
import { chooseAccess, consumePendingAccessPassword } from '../components/AccessPrompt';

interface AccessReply { status: string; launchPermit?: string; method?: string; }
interface Challenge { nonce: string; }
interface Proof {
  key: string; signature: string; name: string; password?: string; invitation?: string;
  requestApproval: boolean; directAddress: boolean;
}
interface ReadyReply { status: string; requestId: string; }
export class Grant {
  permit: string;
  cert: string;
  method: string;
  companionPort: number;
  constructor(permit: string, cert: string, method: string, companionPort: number) {
    this.companionPort = companionPort;
    this.permit = permit;
    this.cert = cert;
    this.method = method;
  }
}
function isPin(text: string): boolean { return /^[0-9A-F]{64}$/.test(text); }
async function digest(bytes: Uint8Array): Promise<string> { return CryptoUtil.bytesToHex(await CryptoUtil.sha256(bytes)).toUpperCase(); }

class DerSlice {
  tag: number;
  start: number;
  end: number;
  constructor(tag: number, start: number, end: number) {
    this.tag = tag;
    this.start = start;
    this.end = end;
  }
}

class DerCursor {
  bytes: Uint8Array;
  pos: number;
  limit: number;
  constructor(bytes: Uint8Array, pos: number = 0, limit?: number) {
    this.bytes = bytes;
    this.pos = pos;
    this.limit = limit !== undefined ? limit : bytes.length;
  }
  peekTag(): number {
    if (this.pos >= this.limit) throw new Error('主机证书格式无效。');
    return this.bytes[this.pos];
  }
  readElement(expectedTag?: number): DerSlice {
    if (this.pos >= this.limit) throw new Error('主机证书格式无效。');
    const tag = this.bytes[this.pos++];
    if (expectedTag !== undefined && tag !== expectedTag) {
      throw new Error('主机证书格式无效。');
    }
    if (this.pos >= this.limit) throw new Error('主机证书格式无效。');
    const first = this.bytes[this.pos++];
    let len = 0;
    if ((first & 0x80) === 0) {
      len = first;
    } else {
      const count = first & 0x7f;
      if (count === 0 || count > 4 || this.pos + count > this.limit) {
        throw new Error('主机证书格式无效。');
      }
      for (let i = 0; i < count; i++) {
        len = (len * 256) + this.bytes[this.pos++];
      }
    }
    const start = this.pos;
    const end = start + len;
    if (len < 0 || end > this.limit) {
      throw new Error('主机证书格式无效。');
    }
    this.pos = end;
    return new DerSlice(tag, start, end);
  }
}

function parseDerTimeMs(bytes: Uint8Array, slice: DerSlice): number {
  let raw = '';
  for (let i = slice.start; i < slice.end; i++) {
    raw += String.fromCharCode(bytes[i]);
  }
  if (slice.tag === 0x17) {
    const m = /^(\d{2})(\d{2})(\d{2})(\d{2})(\d{2})(\d{2})?Z$/.exec(raw);
    if (!m) throw new Error('主机证书有效期格式无效。');
    const yy = Number(m[1]);
    const year = yy >= 50 ? 1900 + yy : 2000 + yy;
    const month = Number(m[2]);
    const day = Number(m[3]);
    const hour = Number(m[4]);
    const minute = Number(m[5]);
    const second = m[6] ? Number(m[6]) : 0;
    if (month < 1 || month > 12 || day < 1 || day > 31 || hour > 23 || minute > 59 || second > 59) {
      throw new Error('主机证书有效期数值无效。');
    }
    return Date.UTC(year, month - 1, day, hour, minute, second);
  }
  if (slice.tag === 0x18) {
    const m = /^(\d{4})(\d{2})(\d{2})(\d{2})(\d{2})(\d{2})(?:\.\d+)?Z$/.exec(raw);
    if (!m) throw new Error('主机证书有效期格式无效。');
    const year = Number(m[1]);
    const month = Number(m[2]);
    const day = Number(m[3]);
    const hour = Number(m[4]);
    const minute = Number(m[5]);
    const second = Number(m[6]);
    if (month < 1 || month > 12 || day < 1 || day > 31 || hour > 23 || minute > 59 || second > 59) {
      throw new Error('主机证书有效期数值无效。');
    }
    return Date.UTC(year, month - 1, day, hour, minute, second);
  }
  throw new Error('主机证书有效期类型无效。');
}

export function extractRemoteCertificateDer(remote: socket.X509CertRawData | null | undefined): Uint8Array {
  if (!remote || !remote.data || remote.data.byteLength === 0) {
    throw new Error('主机未返回有效证书。');
  }
  const der = remote.encodingFormat === 1
    ? CryptoUtil.pemToDer(StringUtil.uint8ArrayToString(remote.data))
    : remote.data;
  if (!der || der.byteLength === 0) {
    throw new Error('主机证书格式无效。');
  }
  return der;
}

export function verifyDerCertificateValidity(der: Uint8Array, nowMs: number = Date.now()): void {
  if (!der || der.byteLength < 16) {
    throw new Error('主机证书长度无效。');
  }
  const root = new DerCursor(der);
  const certSeq = root.readElement(0x30);
  const certInner = new DerCursor(der, certSeq.start, certSeq.end);
  const tbsSeq = certInner.readElement(0x30);
  const tbs = new DerCursor(der, tbsSeq.start, tbsSeq.end);
  if (tbs.peekTag() === 0xa0) {
    tbs.readElement(0xa0);
  }
  tbs.readElement(0x02); // serialNumber
  tbs.readElement(0x30); // signature
  tbs.readElement(0x30); // issuer
  const validitySeq = tbs.readElement(0x30);
  const validity = new DerCursor(der, validitySeq.start, validitySeq.end);
  const notBeforeSlice = validity.readElement();
  const notAfterSlice = validity.readElement();
  const notBeforeMs = parseDerTimeMs(der, notBeforeSlice);
  const notAfterMs = parseDerTimeMs(der, notAfterSlice);
  if (nowMs < notBeforeMs) {
    throw new Error('主机证书尚未生效。');
  }
  if (nowMs > notAfterMs) {
    throw new Error('主机证书已过期。');
  }
}

async function certPin(der: Uint8Array): Promise<string> {
  const pub = CryptoUtil.extractSubjectPublicKeyInfo(der);
  if (!pub) throw new Error('主机证书无法读取。');
  return await digest(pub);
}
function addressOf(host: string, port: number): socket.NetAddress {
  return { address: host, port: port, family: host.includes(':') ? 2 : 1 };
}

// A TLS record can split either the length or the payload of an access message.
export class Inbox {
  data: Uint8Array = new Uint8Array(0);
  error: boolean = false;
  wake?: () => void;
  private closeTimer: number = -1;
  append(part: ArrayBuffer): void {
    if (this.data.length + part.byteLength > 8200) { this.fail(); return; }
    const next = new Uint8Array(this.data.length + part.byteLength);
    next.set(this.data); next.set(new Uint8Array(part), this.data.length); this.data = next;
    this.wake?.();
  }
  // HarmonyOS TLSSocket may emit 'close' before already-queued 'message' callbacks drain.
  markClosed(): void {
    if (this.error || this.closeTimer !== -1) return;
    this.closeTimer = setTimeout(() => {
      this.closeTimer = -1;
      this.fail();
    }, 150);
  }
  fail(): void {
    if (this.closeTimer !== -1) { clearTimeout(this.closeTimer); this.closeTimer = -1; }
    this.error = true; this.wake?.();
  }
  async take(length: number, deadline: number): Promise<Uint8Array> {
    while (this.data.length < length) {
      if (this.error || Date.now() >= deadline) throw new Error('主机授权连接已关闭或超时。');
      await new Promise<void>((resolve) => {
        const timer = setTimeout(resolve, Math.max(1, deadline - Date.now()));
        this.wake = () => { clearTimeout(timer); resolve(); };
      });
      this.wake = undefined;
    }
    const value = this.data.slice(0, length); this.data = this.data.slice(length); return value;
  }
  async message(deadline: number): Promise<string> {
    const head = await this.take(4, deadline);
    const len = new DataView(head.buffer).getUint32(0);
    if (!len || len > 4096) throw new Error('主机授权消息无效。');
    return StringUtil.uint8ArrayToString(await this.take(len, deadline));
  }
}

function lanAddress(text: string): number {
  const parts = text.split('.');
  if (parts.length !== 4) return -1;
  let value = 0;
  const octets: number[] = [];
  for (const part of parts) {
    const octet = Number(part);
    if (!Number.isInteger(octet) || octet < 0 || octet > 255 || String(octet) !== part) return -1;
    octets.push(octet);
    value = value * 256 + octet;
  }
  const isPrivate = octets[0] === 10 ||
    (octets[0] === 172 && octets[1] >= 16 && octets[1] <= 31) ||
    (octets[0] === 192 && octets[1] === 168);
  return isPrivate ? value : -1;
}

async function localApprovalRoute(tcp: socket.TCPSocket): Promise<boolean> {
  try {
    const local = (await tcp.getLocalAddress()).address;
    const source = lanAddress(local);
    const target = lanAddress((await tcp.getRemoteAddress()).address);
    if (source < 0 || target < 0) return false;
    for (const net of await connection.getAllNets()) {
      const properties = await connection.getConnectionProperties(net);
      for (const link of properties.linkAddresses) {
        if (link.address.address !== local || link.prefixLength <= 0 || link.prefixLength > 32) continue;
        const size = Math.pow(2, 32 - link.prefixLength);
        if (Math.floor(source / size) === Math.floor(target / size)) return true;
      }
    }
  } catch (_) { return false; }
  return false;
}

export async function connectTcp(host: string, port: number): Promise<socket.TCPSocket> {
  const tcp = socket.constructTCPSocketInstance();
  try {
    await tcp.bind({ address: host.includes(':') ? '::' : '0.0.0.0', family: host.includes(':') ? 2 : 1, port: 0 });
    await tcp.connect({ address: addressOf(host, port), timeout: 4000 });
    return tcp;
  } catch (error) { await tcp.close().catch(() => {}); throw error as Error; }
}
async function firstContact(host: string, port: number): Promise<string> {
  const tcp = await connectTcp(host, port);
  const queue = new Inbox();
  try {
    tcp.on('message', (info: socket.SocketMessageInfo) => queue.append(info.message));
    tcp.on('close', () => queue.fail()); tcp.on('error', () => queue.fail());
    await tcp.send({ data: new Uint8Array([2]).buffer });
    const pin = StringUtil.uint8ArrayToString(await queue.take(64, Date.now() + 4000));
    if (!isPin(pin)) throw new Error('主机标识无效。');
    const answer = await UI.get().getPromptAction().showDialog({
      title: '首次使用 IP 连接', message: host + '\n请与对方电脑首页核对主机标识 ' + pin.substring(0,16),
      buttons: [{ text: '取消', color: '#666666' }, { text: '标识一致', color: '#1F8AFF' }]
    });
    if (answer.index !== 1) throw new Error('已取消连接。');
    return pin;
  } finally { await tcp.close().catch(() => {}); }
}

const alias = 'PiuLinkDeviceAccessV1';
const PIN_AES_ALIAS = 'PiuLinkAccessPinAesV1';
const PIN_ENC_PREFIX = 'huks-aesgcm-v1:';
const ACCESS_PIN_AAD_PREFIX = 'access-pin:';
const REMEMBERED_PWD_AAD_PREFIX = 'remembered-pwd:';
const REMEMBERED_PWD_PREF_PREFIX = 'PiuLink.RememberedPwd.';
const PIN_GCM_NONCE_BYTES = 12;
const PIN_GCM_TAG_BYTES = 16;
const HUKS_ITEM_NOT_EXIST = 12000011;

async function ensurePinAesKey(): Promise<void> {
  let keyExists = false;
  try {
    keyExists = await huks.isKeyItemExist(PIN_AES_ALIAS, { properties: [] });
  } catch (error) {
    const keyError = error as BusinessError;
    if (keyError.code !== HUKS_ITEM_NOT_EXIST) {
      throw new Error(`检查访问密钥失败 (${keyError.code}): ${keyError.message}`);
    }
  }
  if (!keyExists) {
    const props: huks.HuksParam[] = [
      { tag: huks.HuksTag.HUKS_TAG_ALGORITHM, value: huks.HuksKeyAlg.HUKS_ALG_AES },
      { tag: huks.HuksTag.HUKS_TAG_KEY_SIZE, value: huks.HuksKeySize.HUKS_AES_KEY_SIZE_256 },
      {
        tag: huks.HuksTag.HUKS_TAG_PURPOSE,
        value: huks.HuksKeyPurpose.HUKS_KEY_PURPOSE_ENCRYPT | huks.HuksKeyPurpose.HUKS_KEY_PURPOSE_DECRYPT
      },
      { tag: huks.HuksTag.HUKS_TAG_BLOCK_MODE, value: huks.HuksCipherMode.HUKS_MODE_GCM },
      { tag: huks.HuksTag.HUKS_TAG_PADDING, value: huks.HuksKeyPadding.HUKS_PADDING_NONE }
    ];
    await huks.generateKeyItem(PIN_AES_ALIAS, { properties: props });
  }
}

async function encryptAccessSecret(aadPrefix: string, lowerUuid: string, plaintext: string): Promise<string> {
  await ensurePinAesKey();
  const nonce = (await cryptoFramework.createRandom().generateRandom(PIN_GCM_NONCE_BYTES)).data;
  const aad = StringUtil.stringToUint8Array(aadPrefix + lowerUuid);
  const props: huks.HuksParam[] = [
    { tag: huks.HuksTag.HUKS_TAG_ALGORITHM, value: huks.HuksKeyAlg.HUKS_ALG_AES },
    { tag: huks.HuksTag.HUKS_TAG_KEY_SIZE, value: huks.HuksKeySize.HUKS_AES_KEY_SIZE_256 },
    { tag: huks.HuksTag.HUKS_TAG_PURPOSE, value: huks.HuksKeyPurpose.HUKS_KEY_PURPOSE_ENCRYPT },
    { tag: huks.HuksTag.HUKS_TAG_BLOCK_MODE, value: huks.HuksCipherMode.HUKS_MODE_GCM },
    { tag: huks.HuksTag.HUKS_TAG_PADDING, value: huks.HuksKeyPadding.HUKS_PADDING_NONE },
    { tag: huks.HuksTag.HUKS_TAG_NONCE, value: nonce },
    { tag: huks.HuksTag.HUKS_TAG_ASSOCIATED_DATA, value: aad }
  ];
  const session = await huks.initSession(PIN_AES_ALIAS, { properties: props });
  try {
    const out = (await huks.finishSession(session.handle, {
      properties: props,
      inData: StringUtil.stringToUint8Array(plaintext)
    })).outData;
    if (!out || out.length <= PIN_GCM_TAG_BYTES) throw new Error('加密访问凭据失败。');
    return PIN_ENC_PREFIX + CryptoUtil.base64Encode(nonce) + ':' + CryptoUtil.base64Encode(out);
  } catch (error) {
    await huks.abortSession(session.handle, { properties: [] }).catch(() => {});
    throw error as Error;
  }
}

async function decryptAccessSecret(aadPrefix: string, lowerUuid: string, encoded: string): Promise<string> {
  const body = encoded.substring(PIN_ENC_PREFIX.length);
  const sep = body.indexOf(':');
  if (sep <= 0) return '';
  const nonce = CryptoUtil.base64Decode(body.substring(0, sep));
  const combined = CryptoUtil.base64Decode(body.substring(sep + 1));
  if (nonce.length !== PIN_GCM_NONCE_BYTES || combined.length <= PIN_GCM_TAG_BYTES) return '';
  const cipherBytes = combined.slice(0, combined.length - PIN_GCM_TAG_BYTES);
  const aeTag = combined.slice(combined.length - PIN_GCM_TAG_BYTES);
  const aad = StringUtil.stringToUint8Array(aadPrefix + lowerUuid);
  const props: huks.HuksParam[] = [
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
    session = await huks.initSession(PIN_AES_ALIAS, { properties: props });
  } catch (error) {
    Logger.warn('DeviceAccess', `decryptAccessSecret(${aadPrefix}) initSession failed: ${(error as Error).message}`);
    return '';
  }
  try {
    const out = (await huks.finishSession(session.handle, {
      properties: props,
      inData: cipherBytes
    })).outData;
    return out ? StringUtil.uint8ArrayToString(out) : '';
  } catch (error) {
    await huks.abortSession(session.handle, { properties: [] }).catch(() => {});
    Logger.warn('DeviceAccess', `decryptAccessSecret(${aadPrefix}) failed: ${(error as Error).message}`);
    return '';
  }
}

async function encryptAccessPin(lowerUuid: string, pin: string): Promise<string> {
  return await encryptAccessSecret(ACCESS_PIN_AAD_PREFIX, lowerUuid, pin);
}

async function decryptAccessPin(lowerUuid: string, encoded: string): Promise<string> {
  return await decryptAccessSecret(ACCESS_PIN_AAD_PREFIX, lowerUuid, encoded);
}

async function loadSavedAccessPin(uuid: string): Promise<string> {
  const lower = uuid.toLowerCase();
  const pinKey = 'PiuLink.AccessPin.' + lower;
  let raw = await PreferencesUtil.get<string>(pinKey, '');
  let fromMixedCase = false;
  if (!raw && lower !== uuid) {
    raw = await PreferencesUtil.get<string>('PiuLink.AccessPin.' + uuid, '');
    fromMixedCase = raw.length > 0;
  }
  if (!raw) return '';
  if (raw.startsWith(PIN_ENC_PREFIX)) {
    return await decryptAccessPin(lower, raw);
  }
  // Seamless migration from legacy plaintext AccessPin to HUKS AES-256-GCM.
  try {
    const encrypted = await encryptAccessPin(lower, raw);
    await PreferencesUtil.put(pinKey, encrypted);
    if (fromMixedCase) {
      await PreferencesUtil.put('PiuLink.AccessPin.' + uuid, '').catch(() => {});
    }
  } catch (error) {
    Logger.warn('DeviceAccess', `AccessPin HUKS migration deferred: ${(error as Error).message}`);
  }
  return raw;
}

async function saveEncryptedAccessPin(uuid: string, pin: string): Promise<void> {
  const lower = uuid.toLowerCase();
  const encrypted = await encryptAccessPin(lower, pin);
  await PreferencesUtil.put('PiuLink.AccessPin.' + lower, encrypted);
  if (lower !== uuid) {
    await PreferencesUtil.put('PiuLink.AccessPin.' + uuid, '').catch(() => {});
  }
}

async function clearRememberedPassword(uuid: string): Promise<void> {
  if (!uuid) return;
  const lower = uuid.toLowerCase();
  await PreferencesUtil.put(REMEMBERED_PWD_PREF_PREFIX + lower, '').catch(() => {});
  if (lower !== uuid) {
    await PreferencesUtil.put(REMEMBERED_PWD_PREF_PREFIX + uuid, '').catch(() => {});
  }
}

async function loadRememberedPassword(uuid: string): Promise<string> {
  if (!uuid) return '';
  const lower = uuid.toLowerCase();
  const pwdKey = REMEMBERED_PWD_PREF_PREFIX + lower;
  let raw = (await PreferencesUtil.get<string>(pwdKey, '').catch(() => '')) || '';
  let fromMixedCase = false;
  if (!raw && lower !== uuid) {
    raw = (await PreferencesUtil.get<string>(REMEMBERED_PWD_PREF_PREFIX + uuid, '').catch(() => '')) || '';
    fromMixedCase = raw.length > 0;
  }
  if (!raw) return '';
  if (raw.startsWith(PIN_ENC_PREFIX)) {
    const decrypted = (await decryptAccessSecret(REMEMBERED_PWD_AAD_PREFIX, lower, raw)).trim();
    if (decrypted.length > 0 && fromMixedCase) {
      await PreferencesUtil.put(pwdKey, raw).catch(() => {});
      await PreferencesUtil.put(REMEMBERED_PWD_PREF_PREFIX + uuid, '').catch(() => {});
    }
    return decrypted;
  }
  // Seamless migration from legacy plaintext RememberedPwd to HUKS AES-256-GCM.
  const plain = raw.trim();
  if (!plain) {
    await clearRememberedPassword(uuid);
    return '';
  }
  try {
    const encrypted = await encryptAccessSecret(REMEMBERED_PWD_AAD_PREFIX, lower, plain);
    await PreferencesUtil.put(pwdKey, encrypted);
    if (fromMixedCase) {
      await PreferencesUtil.put(REMEMBERED_PWD_PREF_PREFIX + uuid, '').catch(() => {});
    }
  } catch (error) {
    Logger.warn('DeviceAccess', `RememberedPwd HUKS migration deferred: ${(error as Error).message}`);
  }
  return plain;
}

async function saveEncryptedRememberedPassword(uuid: string, password: string): Promise<void> {
  if (!uuid) return;
  const trimmed = password.trim();
  if (!trimmed) {
    await clearRememberedPassword(uuid);
    return;
  }
  const lower = uuid.toLowerCase();
  const encrypted = await encryptAccessSecret(REMEMBERED_PWD_AAD_PREFIX, lower, trimmed);
  await PreferencesUtil.put(REMEMBERED_PWD_PREF_PREFIX + lower, encrypted);
  if (lower !== uuid) {
    await PreferencesUtil.put(REMEMBERED_PWD_PREF_PREFIX + uuid, '').catch(() => {});
  }
}
async function signProof(hostKey: string, nonce: string, streamPin: string): Promise<Proof> {
  const props: huks.HuksParam[] = [
    { tag: huks.HuksTag.HUKS_TAG_ALGORITHM, value: huks.HuksKeyAlg.HUKS_ALG_ECC },
    { tag: huks.HuksTag.HUKS_TAG_KEY_SIZE, value: huks.HuksKeySize.HUKS_ECC_KEY_SIZE_256 },
    { tag: huks.HuksTag.HUKS_TAG_PURPOSE, value: huks.HuksKeyPurpose.HUKS_KEY_PURPOSE_SIGN },
    { tag: huks.HuksTag.HUKS_TAG_DIGEST, value: huks.HuksKeyDigest.HUKS_DIGEST_SHA256 }
  ];
  let keyExists = false;
  try {
    keyExists = await huks.isKeyItemExist(alias, { properties: [] });
  } catch (error) {
    const keyError = error as BusinessError;
    if (keyError.code !== HUKS_ITEM_NOT_EXIST) {
      throw new Error(`检查设备密钥失败 (${keyError.code}): ${keyError.message}`);
    }
  }
  if (!keyExists) await huks.generateKeyItem(alias, { properties: props });
  const pub = (await huks.exportKeyItem(alias, { properties: [] })).outData;
  if (!pub || pub.length !== 91) throw new Error('设备公钥格式无效。');
  const session = await huks.initSession(alias, { properties: props });
  const text = 'piulink-device-access-v1\n' + hostKey + '\n' + nonce + '\n' + streamPin;
  let sig: Uint8Array | undefined = undefined;
  try { sig = (await huks.finishSession(session.handle, { properties: props, inData: StringUtil.stringToUint8Array(text) })).outData; }
  catch (error) { await huks.abortSession(session.handle, { properties: [] }).catch(() => {}); throw error as Error; }
  if (!sig || sig[0] !== 0x30) throw new Error('设备签名格式无效。');
  return { key: CryptoUtil.base64Encode(pub), signature: CryptoUtil.base64Encode(sig), name: deviceInfo.marketName || deviceInfo.productModel,
    requestApproval: false, directAddress: true };
}

export class LocalAccessInvite {
  uuid: string;
  pin: string;
  secret: string;
  hints: string[];
  constructor(uuid: string, pin: string, secret: string, hints: string[]) {
    this.uuid = uuid;
    this.pin = pin;
    this.secret = secret;
    this.hints = hints;
  }
}
export type DeviceAccessPromptStatus =
  'PasswordRequired' |
  'PasswordRejected' |
  'ApprovalTimedOut' |
  'ApprovalInterrupted' |
  'ProofRejected' |
  'Denied';

export interface DeviceAccessPromptContext {
  status: DeviceAccessPromptStatus;
  host: string;
  pinPrefix: string;
  message: string;
}

export class DeviceAccess {
  private static invites: Map<string, LocalAccessInvite> = new Map();
  private static cachedGrant: Grant | null = null;
  private static cachedTarget: string = '';
  private static cachedAt: number = 0;
  private static lastPromptStatus: DeviceAccessPromptContext | null = null;

  static getLastPromptStatus(): DeviceAccessPromptContext | null {
    return DeviceAccess.lastPromptStatus;
  }

  static describePromptStatus(
    status: DeviceAccessPromptStatus,
    host: string,
    pinPrefix: string
  ): DeviceAccessPromptContext {
    let prefix = '';
    if (status === 'ApprovalTimedOut') {
      prefix = '等待主机授权超时 · ';
    } else if (status === 'ApprovalInterrupted') {
      prefix = '未收到主机授权 · ';
    } else if (status === 'PasswordRejected') {
      prefix = '密码不正确 · ';
    } else if (status === 'ProofRejected') {
      prefix = '设备凭据已更新，请验证连接密码或请求电脑主人确认 · ';
    } else if (status === 'Denied') {
      prefix = '主机拒绝了本次连接 · ';
    }
    return {
      status: status,
      host: host,
      pinPrefix: pinPrefix,
      message: `${prefix}${host} · ${pinPrefix}`
    };
  }
  static rememberGrant(uuid: string, host: string, grant: Grant): void {
    DeviceAccess.cachedGrant = grant;
    DeviceAccess.cachedTarget = uuid + '/' + host;
    DeviceAccess.cachedAt = Date.now();
  }
  static takeGrant(uuid: string, host: string): Grant | null {
    const grant = DeviceAccess.cachedGrant;
    DeviceAccess.cachedGrant = null;
    return DeviceAccess.cachedTarget === uuid + '/' + host && Date.now() - DeviceAccess.cachedAt >= 0 &&
      Date.now() - DeviceAccess.cachedAt < 25000 ? grant : null;
  }
  static parseInvite(input: string): LocalAccessInvite | null {
    const parts = /^https:\/\/[^\s\/?#@\\]+\/piulink\/join#[0-9a-f]{64}\.([0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12})\.([A-F0-9]{64})\.([A-F0-9]{64})\.([0-9a-fA-F:.~\[\]]{0,192})$/.exec(input);
    if (!parts) return null;
    const hints = parts[4].split('~').filter((h: string) => h.length > 0);
    if (hints.length > 4) return null;
    for (const hint of hints) {
      const parsed = parseAddressAndPort(hint);
      const h = parsed.host;
      const bracketed = hint.startsWith('[');
      const explicit = bracketed || h !== hint;
      if (explicit) {
        const base = h.includes(':') ? '[' + h + ']' : h;
        if (!parsed.port || hint !== base + ':' + parsed.port) return null;
      }
      if (h.includes(':')) {
        if (!/^f[cd][0-9a-f]{2}:[0-9a-f:]+$/i.test(h)) return null;
      } else {
        const bytes = h.split('.').map((n: string) => /^\d{1,3}$/.test(n) ? Number(n) : -1);
        if (bytes.length !== 4 || bytes.some((n: number) => n < 0 || n > 255) ||
            !(bytes[0] === 10 || (bytes[0] === 192 && bytes[1] === 168) ||
              (bytes[0] === 172 && bytes[1] >= 16 && bytes[1] <= 31) ||
              (bytes[0] === 100 && bytes[1] >= 64 && bytes[1] <= 127))) return null;
      }
    }
    return new LocalAccessInvite(parts[1].toLowerCase(), parts[2], parts[3], hints);
  }
  static isPresentationLink(input: string): boolean {
    return input.length <= 2048 && /^https:\/\/[^\s\/?#@\\]+\/piulink\/web#[0-9a-f]{64}\.[0-9a-f]{64}\.present$/.test(input);
  }
  static rememberInvite(invite: LocalAccessInvite): void { DeviceAccess.invites.set(invite.uuid, invite); }

  static async forget(uuid: string): Promise<void> {
    if (!uuid) return;
    const lower = uuid.toLowerCase();
    DeviceAccess.invites.delete(lower);
    if (DeviceAccess.cachedTarget.startsWith(uuid + '/') || DeviceAccess.cachedTarget.startsWith(lower + '/')) {
      DeviceAccess.cachedGrant = null;
      DeviceAccess.cachedTarget = '';
      DeviceAccess.cachedAt = 0;
    }
    await PreferencesUtil.put('PiuLink.AccessPin.' + lower, '').catch(() => {});
    if (lower !== uuid) {
      await PreferencesUtil.put('PiuLink.AccessPin.' + uuid, '').catch(() => {});
    }
    await clearRememberedPassword(uuid);
  }

  static async enabled(uuid: string): Promise<boolean> {
    const lower = uuid.toLowerCase();
    if (DeviceAccess.invites.has(lower)) return true;
    const saved = await loadSavedAccessPin(uuid);
    return saved.length > 0;
  }
  static async authorize(host: string, uuid: string, knownCert: string, context: common.UIAbilityContext,
    companionPort: number = 48011): Promise<Grant> {
    if (!Number.isInteger(companionPort) || companionPort < 1 || companionPort > 65535) throw new Error('主机辅助服务端口无效。');
    const saved = await loadSavedAccessPin(uuid);
    const pinned = knownCert ? await certPin(CryptoUtil.base64Decode(knownCert)) : '';
    if (saved && pinned && saved !== pinned) throw new Error('主机身份已改变。');
    const invite = DeviceAccess.invites.get(uuid.toLowerCase());
    const invitationPin = invite?.pin || '';
    if (invitationPin && ((saved && saved !== invitationPin) || (pinned && pinned !== invitationPin))) throw new Error('邀请与原配对身份不符。');
    const pin = saved || pinned || invitationPin || await firstContact(host, companionPort);
    const secret = invite?.secret || '';
    const cert = fileIo.readTextSync(context.filesDir + '/client_cert.pem');
    const key = fileIo.readTextSync(context.filesDir + '/client_key.pem');
    const streamPin = await digest(CryptoUtil.pemToDer(cert));
    const pendingPwd = consumePendingAccessPassword(uuid) ?? '';
    let savedPwd = '';
    if (!pendingPwd) {
      savedPwd = await loadRememberedPassword(uuid);
    }
    let password: string = pendingPwd || savedPwd;
    let usingRememberedPwd: boolean = !pendingPwd && savedPwd.length > 0;
    let rememberOnSuccess: boolean | null = null;
    let once: boolean = false;
    let proofRetried: boolean = false;
    while (true) {
      const tcp = await connectTcp(host, companionPort);
      let tls: socket.TLSSocket | undefined = undefined;
      let reply: AccessReply = { status: '' };
      try {
        const requestApproval = once || (!password && await localApprovalRoute(tcp));
        await tcp.send({ data: new Uint8Array([1]).buffer });
        tls = socket.constructTLSSocketInstance(tcp);
        const queue = new Inbox();
        tls.on('message', (info: socket.SocketMessageInfo) => {
          queue.append(info.message);
        });
        tls.on('close', () => {
          queue.markClosed();
        });
        tls.on('error', (err: BusinessError) => {
          Logger.warn('DeviceAccess', `tls error code=${err?.code} msg=${err?.message} buffered=${queue.data.length}`);
          queue.fail();
        });
        await tls.connect({ address: addressOf(host, companionPort), secureOptions: { cert: cert, key: key }, skipRemoteValidation: true });
        // Self-signed Host. Check the confirmed SPKI and validity before sending any proof or password.
        const remote = await tls.getRemoteCertificate();
        const der = extractRemoteCertificateDer(remote);
        verifyDerCertificateValidity(der);
        const encodedCert = CryptoUtil.base64Encode(der);
        if (await certPin(der) !== pin || (knownCert && encodedCert !== knownCert)) throw new Error('目标电脑身份不符。');
        const challenge = JSON.parse(await queue.message(Date.now() + 8000)) as Challenge;
        if (!challenge.nonce || !isPin(challenge.nonce)) throw new Error('主机暂未开放设备授权。');
        const proof = await signProof(pin, challenge.nonce, streamPin);
        proof.requestApproval = requestApproval; proof.directAddress = !secret;
        if (password) proof.password = password;
        if (secret) proof.invitation = CryptoUtil.base64Encode(CryptoUtil.hexToBytes(secret));
        const payload = StringUtil.stringToUint8Array(JSON.stringify(proof));
        const frame = new Uint8Array(4 + payload.length);
        if (payload.length > 4096) throw new Error('连接信息过长。');
        new DataView(frame.buffer).setUint32(0, payload.length); frame.set(payload, 4);
        Logger.info('DeviceAccess', `sending proof hasPwd=${password.length > 0} reqApproval=${requestApproval} len=${payload.length}`);
        await tls.send(frame.buffer);
        const waitStart = Date.now();
        try {
          reply = JSON.parse(await queue.message(waitStart + (requestApproval ? 70000 : 8000))) as AccessReply;
          Logger.info('DeviceAccess', `reply status=${reply.status} method=${reply.method || ''}`);
        } catch (error) {
          if (!requestApproval || (error as Error).message !== '主机授权连接已关闭或超时。') throw error as Error;
          reply = { status: Date.now() - waitStart >= 60000 ? 'ApprovalTimedOut' : 'ApprovalInterrupted' };
        }
        if (reply.status === 'Authorized' && reply.launchPermit && isPin(reply.launchPermit)) {
          await saveEncryptedAccessPin(uuid, pin);
          if (rememberOnSuccess === true && password.trim().length > 0) {
            try {
              await saveEncryptedRememberedPassword(uuid, password);
            } catch (error) {
              Logger.warn('DeviceAccess', `RememberedPwd HUKS save failed: ${(error as Error).message}`);
            }
          } else if (rememberOnSuccess === false) {
            await clearRememberedPassword(uuid);
          }
          DeviceAccess.invites.delete(uuid.toLowerCase());
          DeviceAccess.lastPromptStatus = null;
          return new Grant(reply.launchPermit, encodedCert, reply.method || '', companionPort);
        }
      } finally {
        if (tls) await tls.close().catch(() => {}); else await tcp.close().catch(() => {});
      }
      const proofDrift = reply.status === 'ProofRejected' && !proofRetried;
      let promptStatus: DeviceAccessPromptStatus;
      if (proofDrift) {
        proofRetried = true;
        promptStatus = 'ProofRejected';
      } else if (reply.status === 'ApprovalTimedOut') {
        promptStatus = 'ApprovalTimedOut';
      } else if (reply.status === 'ApprovalInterrupted') {
        promptStatus = 'ApprovalInterrupted';
      } else if (reply.status === 'PasswordRequired') {
        promptStatus = 'PasswordRequired';
      } else if (reply.status === 'PasswordRejected') {
        await clearRememberedPassword(uuid);
        usingRememberedPwd = false;
        promptStatus = 'PasswordRejected';
      } else {
        DeviceAccess.lastPromptStatus = DeviceAccess.describePromptStatus('Denied', host, pin.substring(0, 16));
        throw new Error('主机未允许本次连接。');
      }
      const promptCtx = DeviceAccess.describePromptStatus(promptStatus, host, pin.substring(0, 16));
      DeviceAccess.lastPromptStatus = promptCtx;
      const choice = await chooseAccess(promptCtx.message);
      if (!choice) throw new Error('已取消连接。');
      once = choice.once;
      password = choice.password;
      usingRememberedPwd = false;
      rememberOnSuccess = choice.once ? null : choice.remember;
    }
  }
  static async prepare(host: string, grant: Grant, context: common.UIAbilityContext): Promise<string> {
    const id = StringUtil.generateUUID();
    const urlHost = host.includes(':') ? '[' + host + ']' : host;
    const response = await HttpClient.postWithClientCert('https://' + urlHost + ':' + grant.companionPort + '/v1/displays/select',
      JSON.stringify({ exclusive: false, requestId: id, accessPermit: grant.permit }),
      context.filesDir + '/client_cert.pem', context.filesDir + '/client_key.pem',
      { pinnedCert: grant.cert, headers: { 'Content-Type': 'application/json' } });
    if (response.statusCode !== 200) throw new Error('主机未准备好本次桌面。');
    const ready = JSON.parse(response.body) as ReadyReply;
    if (ready.status !== 'ready' || !ready.requestId || ready.requestId.toLowerCase() !== id.toLowerCase()) throw new Error('桌面请求未得到主机确认。');
    return id;
  }
}
