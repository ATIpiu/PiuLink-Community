import socket from '@ohos.net.socket';
import { fileIo } from '@kit.CoreFileKit';
import { BusinessError } from '@kit.BasicServicesKit';
import { CryptoUtil } from '../utils/CryptoUtil';
import { HttpClient } from '../utils/HttpClient';
import { StringUtil } from '../utils/StringUtil';
import { connectTcp, extractRemoteCertificateDer, Inbox, verifyDerCertificateValidity } from './DeviceAccess';
import { MicrophoneCapturer, MicrophoneDataCallback } from './microphone/MicrophoneCapturer';

export class MicrophoneLease {
  host: string;
  port: number;
  session: string;
  certificate: string;
  files: string;
  constructor(host: string, port: number, session: string, certificate: string, files: string) {
    this.host = host; this.port = port; this.session = session;
    this.certificate = certificate; this.files = files;
  }
}

interface InputStatus { supported: boolean; backends?: string[] }
const microphoneBackends = new Set<string>(['usbip', 'wasapi', 'auto', 'pipewire', 'pulse', 'pulseaudio', 'coreaudio', 'blackhole']);

export function usbGamepadQuery(selected: boolean, paired: boolean, modes: string): string {
  return selected && paired && modes.split(',').some((mode: string) => mode.trim() === 'ds5') ? '&gamepad=ds5' : '';
}

export function usbUpgradeBackend(text: string): string {
  const lines = text.split('\r\n');
  if (!/^HTTP\/1\.[01] 101(?: |$)/.test(lines[0])) throw new Error('主机未开启虚拟麦克风，请检查音频/USB 驱动和当前会话。');
  const fields = new Map<string,string>();
  for (const line of lines.slice(1)) {
    if (!line) continue;
    const i = line.indexOf(':');
    if (i < 1) throw new Error('主机的麦克风回执无效。');
    const key = line.slice(0,i).trim().toLowerCase();
    if (fields.has(key)) throw new Error('主机的麦克风回执包含重复字段。');
    fields.set(key,line.slice(i+1).trim());
  }
  const backend = (fields.get('x-piulink-microphone-backend') || '').toLowerCase();
  if (fields.get('connection')?.toLowerCase() !== 'upgrade' ||
      fields.get('upgrade') !== 'piulink-microphone-v1' ||
      (backend !== '' && !microphoneBackends.has(backend)))
    throw new Error('主机没有确认虚拟麦克风。');
  return backend || 'default';
}

export function usbUpgradeDevice(text: string): string {
  usbUpgradeBackend(text);
  const lines = text.split('\r\n');
  const fields = new Map<string,string>();
  for (const line of lines.slice(1)) {
    if (!line) continue;
    const i = line.indexOf(':');
    if (i < 1) continue;
    fields.set(line.slice(0,i).trim().toLowerCase(), line.slice(i+1).trim());
  }
  const encoded = fields.get('x-piulink-input') || '';
  if (!/^[A-Za-z0-9+/]+={0,2}$/.test(encoded) || encoded.length > 1368) throw new Error('主机的录音设备名称无效。');
  const name = StringUtil.uint8ArrayToString(CryptoUtil.base64Decode(encoded));
  if (!name.trim() || name.length > 256 || /[\u0000-\u001f\u007f-\u009f\u202a-\u202e\u2066-\u2069]/.test(name)) throw new Error('主机的录音设备名称无效。');
  return name;
}

export class UsbCompanionMicrophone implements MicrophoneDataCallback {
  active: boolean = false;
  closed: boolean = false;
  status: string = '正在连接主机麦克风';
  private tls?: socket.TLSSocket;
  private tcp?: socket.TCPSocket;
  private capture?: MicrophoneCapturer;
  private inbox: Inbox = new Inbox();
  private sending: boolean = false;
  private sent: number = 0;
  private acknowledged: number = 0;
  private queued: ArrayBuffer[] = [];

  private ensureOpen(): void {
    if (this.closed) throw new Error('麦克风已关闭');
  }

  private static normalizeCert(raw: string): string {
    return (raw || '')
      .replace(/-----BEGIN CERTIFICATE-----/g, '')
      .replace(/-----END CERTIFICATE-----/g, '')
      .replace(/\s+/g, '');
  }

  private static classifyStartError(err: Object): string {
    const msg = err instanceof Error ? (err.message || '') : String(err || '');
    const lower = msg.toLowerCase();
    if (msg.includes('证书') || lower.includes('cert') || lower.includes('tls') || lower.includes('ssl')) {
      return msg || '主机证书校验或 TLS 握手失败。';
    }
    if (lower.includes('timeout') || msg.includes('超时')) {
      return msg || '连接主机麦克风超时。';
    }
    if (msg.includes('权限') || lower.includes('permission')) {
      return msg || '麦克风录音权限未获准。';
    }
    return msg || '麦克风连接失败。';
  }

  async start(lease: MicrophoneLease, permission: () => Promise<boolean>): Promise<boolean> {
    let tlsErrorDetail = '';
    try {
      const pinnedCert = UsbCompanionMicrophone.normalizeCert(lease.certificate);
      if (!pinnedCert) {
        throw new Error('缺少主机钉扎证书，无法建立安全的虚拟麦克风连接。');
      }
      const host = lease.host.includes(':') ? '[' + lease.host + ']' : lease.host;
      const authority = host + ':' + lease.port;
      const certPath = lease.files + '/client_cert.pem', keyPath = lease.files + '/client_key.pem';
      if (!fileIo.accessSync(certPath) || !fileIo.accessSync(keyPath)) {
        throw new Error('缺少客户端配对证书或私钥，无法建立虚拟麦克风连接。');
      }
      const reply = await HttpClient.postWithClientCert('https://' + authority + '/v1/displays/input-status',
        JSON.stringify({sessionId:lease.session,action:'virtualMicrophoneUse',capabilitiesOnly:true}),
        certPath,keyPath,{pinnedCert:pinnedCert,headers:{'Content-Type':'application/json'},connectTimeout:4000,transferTimeout:5000});
      this.ensureOpen();
      if (reply.statusCode !== 200) throw new Error(`当前会话无法查询主机麦克风 (HTTP ${reply.statusCode})。`);
      const info = JSON.parse(reply.body) as InputStatus;
      const backends: string[] = [];
      if (Array.isArray(info.backends)) {
        for (const item of info.backends as Object[]) {
          if (typeof item === 'string') {
            const normalized = item.trim().toLowerCase();
            if (microphoneBackends.has(normalized)) {
              backends.push(normalized);
            }
          }
        }
      }
      const preferredBackend = backends.find((b: string) => b === 'wasapi')
        || backends.find((b: string) => b === 'usbip')
        || backends[0];
      // Older hosts may omit backends. An explicit unsupported list must not prompt for recording.
      if (info.supported !== true || (info.backends !== undefined && backends.length === 0))
        throw new Error('主机未提供虚拟麦克风，请检查音频或 USB 驱动。');
      if (!await permission()) throw new Error('麦克风录音权限未获准。');
      this.ensureOpen();
      const tcp = await connectTcp(lease.host,lease.port);
      if (this.closed) { await tcp.close(); this.ensureOpen(); }
      this.tcp = tcp;
      const tls = socket.constructTLSSocketInstance(tcp);
      this.tls = tls;
      tls.on('message',(info: socket.SocketMessageInfo) => this.inbox.append(info.message));
      tls.on('close',() => this.inbox.fail());
      tls.on('error',(err: BusinessError) => {
        if (err && (err.message || err.code !== undefined)) {
          tlsErrorDetail = `TLS 连接错误 (${err.code ?? 'unknown'}): ${err.message || '握手失败'}`;
        }
        this.inbox.fail();
      });
      await tls.connect({address:{address:lease.host,port:lease.port,family:lease.host.includes(':') ? 2 : 1},
        secureOptions:{cert:fileIo.readTextSync(certPath),key:fileIo.readTextSync(keyPath)}, skipRemoteValidation:true,timeout:5000});
      this.ensureOpen();
      const remote = await tls.getRemoteCertificate();
      const der = extractRemoteCertificateDer(remote);
      verifyDerCertificateValidity(der);
      if (CryptoUtil.base64Encode(der) !== pinnedCert) throw new Error('主机证书与配对记录不符。');
      this.ensureOpen();
      const backendHeader = (preferredBackend === 'wasapi' || preferredBackend === 'usbip')
        ? '\r\nX-PiuLink-Microphone-Backend: ' + preferredBackend
        : '';
      await tls.send(StringUtil.stringToUint8Array('GET /v1/microphone HTTP/1.1\r\nHost: ' + authority +
        '\r\nConnection: Upgrade\r\nUpgrade: piulink-microphone-v1\r\nX-PiuLink-Session: ' + lease.session +
        backendHeader + '\r\n\r\n').buffer);
      const until = Date.now()+25000;
      let head = '';
      while (!head.endsWith('\r\n\r\n')) {
        let part: Uint8Array;
        try {
          part = await this.inbox.take(1,until);
        } catch (readErr) {
          throw new Error(tlsErrorDetail || ((readErr as Error).message || '读取主机麦克风回执失败。'));
        }
        if (head.length >= 8192 || (part[0] < 32 && part[0] !== 13 && part[0] !== 10) || part[0] > 126)
          throw new Error('主机的麦克风回执无效。');
        head += String.fromCharCode(part[0]);
      }
      const activeBackend = usbUpgradeBackend(head);
      const device = usbUpgradeDevice(head);
      this.ensureOpen();
      const capture = new MicrophoneCapturer(this,true);
      if (!await capture.start()) throw new Error('无法打开本机麦克风。');
      if (this.closed) { await capture.release(); this.ensureOpen(); }
      this.capture = capture;
      await this.readAck(1);
      this.ensureOpen();
      this.active = true;
      this.status = activeBackend === 'wasapi'
        ? device + '（WASAPI）'
        : (activeBackend === 'usbip'
          ? device + '（USB/IP）'
          : (activeBackend === 'default' ? device : `${device}（${activeBackend}）`));
      this.monitor();
      return true;
    } catch (error) {
      const reason = tlsErrorDetail && !(error instanceof Error && error.message && error.message.includes('证书'))
        ? tlsErrorDetail
        : UsbCompanionMicrophone.classifyStartError(error as Object);
      if (!this.closed) this.stop(reason);
      return false;
    }
  }

  onMicrophoneData(data: ArrayBuffer, length: number): void {
    if (this.closed || length !== 640 || data.byteLength !== 640 || this.queued.length >= 5 ||
        this.sent - this.acknowledged + this.queued.length >= 20) return;
    this.queued.push(data);
    if (!this.sending) this.drain();
  }

  private async drain(): Promise<void> {
    this.sending = true;
    try {
      while (!this.closed && this.tls && this.queued.length) {
        const frame = this.queued.shift();
        if (!frame) break;
        this.sent++;
        await this.tls.send(frame);
      }
    } catch (_) { this.stop('主机麦克风传输已中断。'); }
    finally { this.sending = false; }
  }

  private async readAck(frames: number): Promise<void> {
    const ack = await this.inbox.take(1, Date.now()+5000);
    if (ack[0] !== 1 || this.sent-this.acknowledged < frames) throw new Error('主机未确认收到音频。');
    this.acknowledged += frames;
  }
  private async monitor(): Promise<void> {
    try { while (!this.closed) await this.readAck(5); }
    catch (_) { if (!this.closed) this.stop('主机停止确认麦克风音频。'); }
  }

  stop(reason: string = '麦克风已关闭'): void {
    if (this.closed) return;
    this.closed = true; this.active = false; this.status = reason;
    this.inbox.fail(); this.queued = [];
    const tls = this.tls;
    const tcp = this.tcp;
    this.tls = undefined;
    this.tcp = undefined;
    if (tls) {
      try { tls.off('message'); } catch (_) {}
      try { tls.off('close'); } catch (_) {}
      try { tls.off('error'); } catch (_) {}
      tls.close().catch(() => {});
    } else if (tcp) {
      tcp.close().catch(() => {});
    }
    const capture = this.capture;
    if (capture) capture.release().catch(() => {});
    this.capture = undefined;
  }
}
