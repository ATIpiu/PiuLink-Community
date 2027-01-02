/*
 * PiuLink for HarmonyOS - Invite Link Parsing & Rendezvous Resolution Service
 */

import { http } from '@kit.NetworkKit';
import { parseAddressAndPort } from '../utils/NetHelper';
import { Logger } from '../common/Logger';
import { MoonBridge } from './streaming/MoonBridge';

const TAG = 'InviteService';
const MAX_INVITE_LENGTH = 2048;
const MAX_RESOLVE_CODE_BODY_BYTES = 16384;
const REMOTE_CODE_REGEX = /^[1-9]\d{8}$/;
const HEX_64_REGEX = /^[0-9a-f]{64}$/i;
const UUID_REGEX = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
const ZERO_ACCESS_SECRET = '0000000000000000000000000000000000000000000000000000000000000000';

const JOIN_2_PART_REGEX =
  /^https:\/\/([^\s\/?#@\\]+)\/piulink\/join#([0-9a-f]{64})\.([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})$/i;

const JOIN_5_PART_REGEX =
  /^https:\/\/([^\s\/?#@\\]+)\/piulink\/join#([0-9a-f]{64})\.([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})\.([0-9a-f]{64})\.([0-9a-f]{64})\.([0-9a-f:.~\[\]]{0,192})$/i;

const PRESENTATION_REGEX =
  /^https:\/\/([^\s\/?#@\\]+)\/piulink\/web#([0-9a-f]{64})\.([0-9a-f]{64})\.present$/i;

export interface ParsedPiuLinkInvite {
  raw: string;
  baseUrl: string;
  roomId: string;
  hostUuid: string;
  hostKey?: string;
  accessSecret?: string;
  lanHints: string[];
  isPresentation: boolean;
}

interface TunnelBindings {
  listenHost?: string;
  tcpPortMap?: Record<string, number>;
  udpPortMap?: Record<string, number>;
}

export interface P2pTunnelSession {
  handle: number;
  localAddress: string;
  fileTransferPort: number;
}

export interface ResolvedRemoteCode {
  code: string;
  room: string;
  hostId: string;
  hostKey: string;
  lanHints: string;
  baseUrl: string;
  inviteUrl: string;
}

interface ResolveV1Response {
  hostId?: string;
  addresses?: string[];
}

interface ResolveCodeV1Response {
  room?: string;
  hostId?: string;
  hostKey?: string;
  lanHints?: string;
}

interface ResolveCodeRequestBody {
  code: string;
}

export class InviteService {
  static readonly DEFAULT_SERVERS: string[] = [
    'https://piulink.atipiu.org:8443/piulink/',
    'https://atipiu.org:8443/piulink/',
    'https://47.93.41.226:8443/piulink/'
  ];

  private static normalizeServerBase(baseUrl: string): string {
    const trimmed = (baseUrl || '').trim();
    if (!trimmed) {
      return '';
    }
    return trimmed.endsWith('/') ? trimmed : `${trimmed}/`;
  }

  static buildResolveServers(baseUrl: string): string[] {
    const primary = InviteService.normalizeServerBase(baseUrl);
    const result: string[] = [];
    if (primary) {
      result.push(primary);
    }
    const lower = primary.toLowerCase();
    const isKnownDefault =
      lower === 'https://47.93.41.226:8443/piulink/' ||
      lower === 'https://atipiu.org:8443/piulink/' ||
      lower === 'https://piulink.atipiu.org:8443/piulink/';
    if (isKnownDefault || result.length === 0) {
      for (let i = 0; i < InviteService.DEFAULT_SERVERS.length; i++) {
        const candidate = InviteService.DEFAULT_SERVERS[i];
        if (!result.includes(candidate)) {
          result.push(candidate);
        }
      }
    }
    return result;
  }

  static isTlsFailure(err: Error): boolean {
    const msg = (err.message || '').toLowerCase();
    if (
      msg.includes('timeout') ||
      msg.includes('超时') ||
      msg.includes('eof') ||
      msg.includes('reset') ||
      msg.includes('refused') ||
      msg.includes('dns') ||
      msg.includes('host not found') ||
      msg.includes('unreachable')
    ) {
      return false;
    }
    return msg.includes('tls') || msg.includes('ssl') || msg.includes('cert') || msg.includes('handshake');
  }

  static isTransientFailure(err: Error): boolean {
    const msg = (err.message || '').toLowerCase();
    return (
      msg.includes('timeout') ||
      msg.includes('超时') ||
      msg.includes('eof') ||
      msg.includes('reset') ||
      msg.includes('refused') ||
      msg.includes('dns') ||
      msg.includes('host not found') ||
      msg.includes('unreachable') ||
      msg.includes('http 500') ||
      msg.includes('http 502') ||
      msg.includes('http 503') ||
      msg.includes('http 504')
    );
  }

  static isOfflineFailure(err: Error): boolean {
    const msg = (err.message || '').toLowerCase();
    return msg.includes('不在线') || msg.includes('offline') || /\bhttp\s+404\b/.test(msg);
  }

  /**
   * Align with Android HostInvite.selectPreferredFailure:
   * offline (404) > transient network/5xx > non-TLS > TLS.
   * Prevents a TLS failure on atipiu.org:8443 from masking a more actionable failure from 47.93.41.226:8443.
   */
  static selectPreferredFailure(failures: Error[]): Error | null {
    let offline: Error | null = null;
    let transientFailure: Error | null = null;
    let nonTlsFailure: Error | null = null;
    let firstFailure: Error | null = null;
    for (let i = 0; i < failures.length; i++) {
      const err = failures[i];
      if (!err) continue;
      if (!firstFailure) firstFailure = err;
      if (!offline && InviteService.isOfflineFailure(err)) {
        offline = err;
      } else if (!transientFailure && InviteService.isTransientFailure(err)) {
        transientFailure = err;
      } else if (!nonTlsFailure && !InviteService.isTlsFailure(err)) {
        nonTlsFailure = err;
      }
    }
    return offline || transientFailure || nonTlsFailure || firstFailure;
  }

  private static isValidLanHint(hint: string): boolean {
    if (!hint || hint.includes('%')) {
      return false;
    }
    const parsed = parseAddressAndPort(hint);
    const h = parsed.host;
    const bracketed = hint.startsWith('[');
    const explicit = bracketed || h !== hint;
    if (explicit) {
      const base = h.includes(':') ? `[${h}]` : h;
      if (!parsed.port || parsed.port < 1024 || parsed.port > 65514 || hint !== `${base}:${parsed.port}`) {
        return false;
      }
    }
    if (h.includes(':')) {
      return /^f[cd][0-9a-f]{2}:[0-9a-f:]+$/i.test(h);
    }
    const parts = h.split('.');
    if (parts.length !== 4) {
      return false;
    }
    const bytes: number[] = [];
    for (let j = 0; j < parts.length; j++) {
      const part = parts[j];
      if (!/^\d{1,3}$/.test(part)) {
        return false;
      }
      const num = Number(part);
      if (num < 0 || num > 255) {
        return false;
      }
      bytes.push(num);
    }
    return (
      bytes[0] === 10 ||
      (bytes[0] === 192 && bytes[1] === 168) ||
      (bytes[0] === 172 && bytes[1] >= 16 && bytes[1] <= 31) ||
      (bytes[0] === 100 && bytes[1] >= 64 && bytes[1] <= 127)
    );
  }

  private static validateLanHints(rawHints: string): string[] {
    const candidates = rawHints.split('~');
    const kept: string[] = [];
    for (let i = 0; i < candidates.length && kept.length < 4; i++) {
      const hint = candidates[i].trim();
      if (!hint || kept.includes(hint)) {
        continue;
      }
      if (InviteService.isValidLanHint(hint)) {
        kept.push(hint);
      }
    }
    return kept;
  }

  static parseInvite(input: string): ParsedPiuLinkInvite | null {
    if (!input) {
      return null;
    }
    const text = input.trim();
    if (!text || text.length > MAX_INVITE_LENGTH || !text.startsWith('https://')) {
      return null;
    }

    // 1. Presentation link: /piulink/web#<room>.<key>.present
    const presentMatch = PRESENTATION_REGEX.exec(text);
    if (presentMatch) {
      const authority = presentMatch[1];
      return {
        raw: text,
        baseUrl: `https://${authority}/piulink/`,
        roomId: presentMatch[2].toLowerCase(),
        hostUuid: '',
        hostKey: presentMatch[3].toUpperCase(),
        lanHints: [],
        isPresentation: true
      };
    }

    // 2. 5-part invite: /piulink/join#<room>.<uuid>.<hostKey>.<accessSecret>.<hints>
    const fiveMatch = JOIN_5_PART_REGEX.exec(text);
    if (fiveMatch) {
      const hints = InviteService.validateLanHints(fiveMatch[6]);
      const authority = fiveMatch[1];
      return {
        raw: text,
        baseUrl: `https://${authority}/piulink/`,
        roomId: fiveMatch[2].toLowerCase(),
        hostUuid: fiveMatch[3].toLowerCase(),
        hostKey: fiveMatch[4].toUpperCase(),
        accessSecret: fiveMatch[5].toUpperCase(),
        lanHints: hints,
        isPresentation: false
      };
    }

    // 3. 2-part invite: /piulink/join#<room>.<uuid>
    const twoMatch = JOIN_2_PART_REGEX.exec(text);
    if (twoMatch) {
      const authority = twoMatch[1];
      return {
        raw: text,
        baseUrl: `https://${authority}/piulink/`,
        roomId: twoMatch[2].toLowerCase(),
        hostUuid: twoMatch[3].toLowerCase(),
        lanHints: [],
        isPresentation: false
      };
    }

    return null;
  }

  private static isUsableResolvedAddress(rawAddr: string): boolean {
    const trimmed = (rawAddr || '').trim();
    if (!trimmed) {
      return false;
    }
    const lower = trimmed.toLowerCase();
    if (lower.includes(':')) {
      const bare = lower.startsWith('[') && lower.endsWith(']') ? lower.slice(1, -1) : lower;
      if (bare === '::' || bare === '::1' || bare.startsWith('fe80:') || bare.startsWith('ff')) {
        return false;
      }
      if (bare.startsWith('::ffff:')) {
        return InviteService.isUsableResolvedAddress(bare.substring(7));
      }
      return true;
    }
    const parts = lower.split('.');
    if (parts.length !== 4) {
      return false;
    }
    const octets: number[] = [];
    for (let i = 0; i < 4; i++) {
      if (!/^\d{1,3}$/.test(parts[i])) {
        return false;
      }
      const n = Number(parts[i]);
      if (n < 0 || n > 255) {
        return false;
      }
      octets.push(n);
    }
    const a = octets[0];
    const b = octets[1];
    // Reject 0.0.0.0/8, loopback 127.0.0.0/8, link-local 169.254.0.0/16,
    // Clash/TUN fake-IP 198.18.0.0/15, and multicast/reserved 224.0.0.0+.
    if (a === 0 || a === 127 || a >= 224) return false;
    if (a === 169 && b === 254) return false;
    if (a === 198 && (b === 18 || b === 19)) return false;
    return true;
  }

  private static async resolveV1FromServer(serverBase: string, invite: ParsedPiuLinkInvite): Promise<string[]> {
    const client = http.createHttp();
    try {
      const response = await client.request(`${serverBase}v1/resolve`, {
        method: http.RequestMethod.POST,
        header: {
          'Authorization': `Bearer ${invite.roomId}`,
          'Content-Type': 'application/json'
        },
        extraData: '',
        expectDataType: http.HttpDataType.STRING,
        usingCache: false,
        usingProxy: false,
        maxRedirects: 0,
        connectTimeout: 5000,
        readTimeout: 9000
      });
      if (response.responseCode === 404) {
        throw new Error('邀请已关闭或 Host 当前不在线 (HTTP 404)');
      }
      if (response.responseCode !== 200) {
        throw new Error(`邀请服务返回 HTTP ${response.responseCode}`);
      }
      const raw = (response.result as string) || '';
      const data = JSON.parse(raw) as ResolveV1Response;
      if (invite.hostUuid && (!data.hostId || data.hostId.toLowerCase() !== invite.hostUuid.toLowerCase())) {
        throw new Error('邀请目标主机标识不匹配');
      }
      const list = data.addresses || [];
      const result: string[] = [];
      for (let i = 0; i < list.length; i++) {
        const trimmed = list[i].trim();
        if (!InviteService.isUsableResolvedAddress(trimmed)) {
          continue;
        }
        result.push(trimmed);
      }
      return result;
    } finally {
      client.destroy();
    }
  }

  private static formatErrorMessage(err: Object | null | undefined): string {
    if (err instanceof Error) {
      return err.message || String(err);
    }
    if (err && typeof err === 'object') {
      const record = err as Record<string, Object | undefined>;
      const msg = record['message'];
      const code = record['code'];
      if (typeof msg === 'string' && msg.length > 0) {
        return code !== undefined ? `${msg} (code=${String(code)})` : msg;
      }
      if (code !== undefined) {
        return `BusinessError code=${String(code)}`;
      }
      try {
        const json = JSON.stringify(err);
        if (json && json !== '{}') {
          return json;
        }
      } catch (_e) {
        // ignore serialization error
      }
    }
    return String(err);
  }

  static async resolveV1(invite: ParsedPiuLinkInvite): Promise<string[]> {
    const servers = InviteService.buildResolveServers(invite.baseUrl);
    const failures: Error[] = [];
    for (let i = 0; i < servers.length; i++) {
      const serverBase = servers[i];
      try {
        return await InviteService.resolveV1FromServer(serverBase, invite);
      } catch (err) {
        const detail = InviteService.formatErrorMessage(err as Object);
        Logger.warn(TAG, `resolveV1 failed on ${serverBase}: ${detail}`);
        failures.push(new Error(`${serverBase}: ${detail}`));
      }
    }
    const preferred = InviteService.selectPreferredFailure(failures);
    if (failures.length > 1 && preferred) {
      throw new Error(failures.map((f: Error) => f.message).join('；'));
    }
    throw preferred || new Error('邀请服务不可用');
  }

  static normalizeRemoteCode(raw: string): string | null {
    if (!raw) {
      return null;
    }
    let digits = '';
    for (let i = 0; i < raw.length; i++) {
      let ch = raw.charCodeAt(i);
      if (
        ch === 0x20 || ch === 0x09 || ch === 0x0a || ch === 0x0d ||
        ch === 0x3000 || ch === 0x2d || ch === 0xff0d || ch === 0x2013 || ch === 0x2014
      ) {
        continue;
      }
      if (ch >= 0xff10 && ch <= 0xff19) {
        ch = 0x30 + (ch - 0xff10);
      }
      if (ch < 0x30 || ch > 0x39) {
        return null;
      }
      digits += String.fromCharCode(ch);
    }
    return REMOTE_CODE_REGEX.test(digits) ? digits : null;
  }

  static formatRemoteCode(code: string): string {
    const normalized = InviteService.normalizeRemoteCode(code);
    if (!normalized) {
      return (code || '').trim();
    }
    return `${normalized.substring(0, 3)} ${normalized.substring(3, 6)} ${normalized.substring(6, 9)}`;
  }

  private static sanitizeResolvedLanHints(rawHints: string): string {
    if (!rawHints) {
      return '';
    }
    return InviteService.validateLanHints(rawHints).join('~');
  }

  private static buildResolveCodeServers(customServers?: string[]): string[] {
    const result: string[] = [];
    if (customServers && customServers.length > 0) {
      for (let i = 0; i < customServers.length; i++) {
        const normalized = InviteService.normalizeServerBase(customServers[i]);
        if (normalized.startsWith('https://') && !result.includes(normalized)) {
          result.push(normalized);
        }
      }
    }
    for (let i = 0; i < InviteService.DEFAULT_SERVERS.length; i++) {
      const candidate = InviteService.DEFAULT_SERVERS[i];
      if (!result.includes(candidate)) {
        result.push(candidate);
      }
    }
    return result;
  }

  private static async resolveRemoteCodeFromServer(serverBase: string, code: string): Promise<ResolvedRemoteCode> {
    const client = http.createHttp();
    try {
      const payload: ResolveCodeRequestBody = { code: code };
      const response = await client.request(`${serverBase}v1/resolve-code`, {
        method: http.RequestMethod.POST,
        header: {
          'Content-Type': 'application/json'
        },
        extraData: JSON.stringify(payload),
        expectDataType: http.HttpDataType.STRING,
        usingCache: false,
        usingProxy: false,
        maxRedirects: 0,
        connectTimeout: 5000,
        readTimeout: 8000
      });
      if (response.responseCode === 404) {
        throw new Error('未找到该 9 位远程代码，请核对对方主机是否在线 (HTTP 404)');
      }
      if (response.responseCode !== 200) {
        throw new Error(`远程代码服务返回 HTTP ${response.responseCode}`);
      }
      const raw = (response.result as string) || '';
      if (raw.length === 0 || raw.length > MAX_RESOLVE_CODE_BODY_BYTES) {
        throw new Error('远程代码响应大小异常');
      }
      const data = JSON.parse(raw) as ResolveCodeV1Response;
      const room = (data.room || '').trim().toLowerCase();
      const hostId = (data.hostId || '').trim().toLowerCase();
      const hostKey = (data.hostKey || '').trim().toUpperCase();
      if (!HEX_64_REGEX.test(room) || !UUID_REGEX.test(hostId)) {
        throw new Error('远程代码响应缺少有效的主机路由信息');
      }
      if (!HEX_64_REGEX.test(hostKey)) {
        throw new Error('远程代码响应缺少有效的主机身份指纹');
      }
      const lanHints = InviteService.sanitizeResolvedLanHints((data.lanHints || '').trim());
      const inviteUrl = `${serverBase}join#${room}.${hostId}.${hostKey}.${ZERO_ACCESS_SECRET}.${lanHints}`;
      return {
        code: code,
        room: room,
        hostId: hostId,
        hostKey: hostKey,
        lanHints: lanHints,
        baseUrl: serverBase,
        inviteUrl: inviteUrl
      };
    } finally {
      client.destroy();
    }
  }

  static async resolveRemoteCode(rawCode: string, customServers?: string[]): Promise<ResolvedRemoteCode> {
    const code = InviteService.normalizeRemoteCode(rawCode);
    if (!code) {
      throw new Error('请输入有效的 9 位远程代码');
    }
    const servers = InviteService.buildResolveCodeServers(customServers);
    const failures: Error[] = [];
    for (let i = 0; i < servers.length; i++) {
      const serverBase = servers[i];
      try {
        return await InviteService.resolveRemoteCodeFromServer(serverBase, code);
      } catch (err) {
        const detail = InviteService.formatErrorMessage(err as Object);
        Logger.warn(TAG, `resolveRemoteCode failed on ${serverBase}: ${detail}`);
        failures.push(new Error(`${serverBase}: ${detail}`));
      }
    }
    const preferred = InviteService.selectPreferredFailure(failures);
    if (preferred && InviteService.isOfflineFailure(preferred)) {
      throw new Error('未找到该 9 位远程代码，请核对对方主机是否在线');
    }
    if (failures.length > 1 && preferred) {
      throw new Error(failures.map((f: Error) => f.message).join('；'));
    }
    throw preferred || new Error('无法解析远程代码，请确认对方已开启主机服务');
  }

  // PeerAddress identifies the remote ICE endpoint. It is never a local
  // listener. Validate the complete binding set before handing it to NvHttp
  // and the fixed-port native streaming client.
  static tunnelListenAddress(handle: number): string {
    try {
      const cfg = JSON.parse(InviteService.getTunnelStats(handle)) as TunnelBindings;
      const host = cfg.listenHost || '';
      const parts = host.split('.');
      if (parts.length !== 4 || parts[0] !== '127' || !cfg.tcpPortMap || !cfg.udpPortMap) {
        return '';
      }
      for (const part of parts) {
        if (!/^(0|[1-9][0-9]{0,2})$/.test(part) || Number(part) > 255) {
          return '';
        }
      }
      const tcp: number[] = [48989, 48984, 48011, 49010];
      const udp: number[] = [48998, 48999, 49000, 49010];
      for (const port of tcp) {
        if (cfg.tcpPortMap[port.toString()] !== port) {
          return '';
        }
      }
      for (const port of udp) {
        if (cfg.udpPortMap[port.toString()] !== port) {
          return '';
        }
      }
      return host;
    } catch (_err) {
      return '';
    }
  }

  private static sessionFromHandle(handle: number): P2pTunnelSession | null {
    try {
      const address = InviteService.tunnelListenAddress(handle);
      if (address) {
        const session: P2pTunnelSession = {
          handle: handle,
          localAddress: address,
          fileTransferPort: MoonBridge.tunnelFileTransferPort(handle)
        };
        return session;
      }
    } catch (_err) {
      Logger.warn(TAG, 'Tunnel bindings unavailable');
    }
    InviteService.stopP2pTunnel(handle);
    return null;
  }

  static async startP2pTunnel(inviteUrl: string, localHttpPort?: number): Promise<P2pTunnelSession | null> {
    const trimmed = inviteUrl ? inviteUrl.trim() : '';
    if (!trimmed) {
      return null;
    }
    try {
      const handle = await MoonBridge.tunnelStartInvite(trimmed, localHttpPort ?? 0);
      if (handle <= 0) {
        Logger.warn(TAG, `startP2pTunnel failed: native handle=${handle}`);
        return null;
      }
      return InviteService.sessionFromHandle(handle);
    } catch (err) {
      Logger.warn(TAG, `startP2pTunnel exception: ${(err as Error).message}`);
      return null;
    }
  }

  static async startP2pTunnelWithIdentity(
    inviteUrl: string,
    certPem: string | Uint8Array,
    keyPem: string | Uint8Array,
    pinnedDer?: Uint8Array
  ): Promise<P2pTunnelSession | null> {
    const trimmed = inviteUrl ? inviteUrl.trim() : '';
    if (!trimmed) {
      return null;
    }
    try {
      const handle = await MoonBridge.tunnelStartInviteWithIdentity(trimmed, certPem, keyPem, pinnedDer);
      if (handle <= 0) {
        Logger.warn(TAG, `startP2pTunnelWithIdentity failed: native handle=${handle}`);
        return null;
      }
      return InviteService.sessionFromHandle(handle);
    } catch (err) {
      Logger.warn(TAG, `startP2pTunnelWithIdentity exception: ${(err as Error).message}`);
      return null;
    }
  }

  static async startP2pTunnelJson(configJson: string): Promise<P2pTunnelSession | null> {
    if (!configJson) {
      return null;
    }
    try {
      const handle = await MoonBridge.tunnelStartJson(configJson);
      if (handle <= 0) {
        Logger.warn(TAG, `startP2pTunnelJson failed: native handle=${handle}`);
        return null;
      }
      return InviteService.sessionFromHandle(handle);
    } catch (err) {
      Logger.warn(TAG, `startP2pTunnelJson exception: ${(err as Error).message}`);
      return null;
    }
  }

  static isTunnelAlive(handle: number): boolean {
    if (handle <= 0) {
      return false;
    }
    try {
      return MoonBridge.tunnelAlive(handle);
    } catch (err) {
      Logger.warn(TAG, `isTunnelAlive exception: ${(err as Error).message}`);
      return false;
    }
  }

  static getTunnelStats(handle: number): string {
    if (handle <= 0) {
      return '{}';
    }
    try {
      return MoonBridge.tunnelStatsJson(handle);
    } catch (err) {
      Logger.warn(TAG, `getTunnelStats exception: ${(err as Error).message}`);
      return '{}';
    }
  }

  static stopP2pTunnel(handle: number): void {
    if (handle <= 0) {
      return;
    }
    try {
      MoonBridge.tunnelStop(handle);
    } catch (err) {
      Logger.warn(TAG, `stopP2pTunnel exception: ${(err as Error).message}`);
    }
  }
}
