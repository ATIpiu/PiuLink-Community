import { http } from '@kit.NetworkKit';
import { fileIo as fs } from '@kit.CoreFileKit';
import fileHash from '@ohos.file.hash';
import { cryptoFramework } from '@kit.CryptoArchitectureKit';
import { util } from '@kit.ArkTS';
import { zlib } from '@kit.BasicServicesKit';

const official = 'https://piulink.atipiu.org:8443/updates/';
const officialIp = 'https://47.93.41.226:8443/updates/';
const raw = 'https://raw.githubusercontent.com/ATIpiu/PiuLink-Community/main/updates/';
const assets = 'https://github.com/ATIpiu/PiuLink-Community/releases/download/';
const cdn = 'https://gh-proxy.org/';
const maxBlock = 256 * 1024;
const maxHapBytes = 1024 * 1024 * 1024;
const maxRedirects = 5;
const hashPattern = /^[a-f0-9]{64}$/;
const sigPattern = /^[a-f0-9]{128}$/;
const allowedRedirectHosts: string[] = [
  'piulink.atipiu.org',
  'blog.atipiu.org',
  'atipiu.github.io',
  '47.93.41.226',
  'raw.githubusercontent.com',
  'github.com',
  'objects.githubusercontent.com',
  'release-assets.githubusercontent.com',
  'gh-proxy.org'
];
// Offline Ed25519 public key (must match engines/rust/tunnel/src/updates.rs).
const catalogPublicKeyHex = '28efaf4b602229c16a1396184a14a0dbfd0c4913301260020cf6d3796bb987c1';
// ASN.1 SPKI prefix for Ed25519 (OID 1.3.101.112) + 32-byte public key.
const ed25519SpkiPrefixHex = '302a300506032b6570032100';
const catalogSignatureDomain = 'piulink-update-catalog-v1\n';

function hexToBytes(hex: string): Uint8Array {
  const out = new Uint8Array(hex.length / 2);
  for (let i = 0; i < out.length; i++) {
    out[i] = parseInt(hex.slice(i * 2, i * 2 + 2), 16);
  }
  return out;
}

async function verifyCatalogSignature(catalogBytes: Uint8Array, sigBytes: Uint8Array): Promise<void> {
  const sigText = decode(sigBytes.buffer.slice(sigBytes.byteOffset, sigBytes.byteOffset + sigBytes.byteLength)).trim();
  if (!sigPattern.test(sigText)) throw new Error('更新目录签名格式无效');
  const spki = hexToBytes(ed25519SpkiPrefixHex + catalogPublicKeyHex);
  const keyPair = await cryptoFramework.createAsyKeyGenerator('Ed25519').convertKey({ data: spki }, null);
  const domainBytes = new util.TextEncoder().encodeInto(catalogSignatureDomain);
  const message = new Uint8Array(domainBytes.length + catalogBytes.length);
  message.set(domainBytes, 0);
  message.set(catalogBytes, domainBytes.length);
  const verifier = cryptoFramework.createVerify('Ed25519');
  await verifier.init(keyPair.pubKey);
  const ok = await verifier.verify({ data: message }, { data: hexToBytes(sigText) });
  if (!ok) throw new Error('更新目录签名校验失败');
}
function isPlainObject(value: Object | null | undefined): boolean {
  return value !== null && value !== undefined && typeof value === 'object' && !Array.isArray(value);
}

export interface HapRelease { version: string; name: string; tag: string; bytes: number; sha256: string; mapSha256: string; cdnUrl?: string }
interface Block { n: number; h: string }
interface Span { start: number; end: number }
export interface HapResult { path: string; downloaded: number; reused: number }
interface StreamRangeResult { fullReplaced: boolean; bytesWritten: number; fullTmpPath: string }

function isAllowedHttpsUrl(target: string): boolean {
  const match = /^https:\/\/([^\/?#@\\:]+)(?::\d{1,5})?(?:[\/?#]|$)/i.exec(target);
  if (!match) return false;
  const host = match[1].toLowerCase();
  return allowedRedirectHosts.includes(host);
}

function resolveRedirectUrl(baseUrl: string, location: string): string {
  const trimmed = (location || '').trim();
  if (!trimmed) throw new Error('更新源重定向缺少目标地址');
  if (trimmed.startsWith('https://')) return trimmed;
  if (trimmed.startsWith('/')) {
    const originMatch = /^(https:\/\/[^\/?#@\\]+)\//.exec(baseUrl);
    if (!originMatch) throw new Error('无法解析更新源重定向地址');
    return originMatch[1] + trimmed;
  }
  throw new Error('更新源返回了非 HTTPS 重定向地址');
}

async function get(
  url: string,
  limit: number,
  range: string = '',
  connectTimeout: number = 20000,
  readTimeout: number = 60000
): Promise<http.HttpResponse> {
  let currentUrl = url;
  for (let hop = 0; hop <= maxRedirects; hop++) {
    if (!isAllowedHttpsUrl(currentUrl)) {
      throw new Error('更新源跳转至不允许的地址');
    }
    const client = http.createHttp();
    const headers: Record<string, string> = { 'Accept-Encoding': 'identity' };
    if (range) headers['Range'] = range;
    let res: http.HttpResponse;
    try {
      res = await client.request(currentUrl, {
        expectDataType: http.HttpDataType.ARRAY_BUFFER,
        header: headers,
        usingCache: false,
        maxLimit: limit,
        maxRedirects: 0,
        connectTimeout: connectTimeout,
        readTimeout: readTimeout
      });
    } finally { client.destroy(); }
    if (res.responseCode === 301 || res.responseCode === 302 || res.responseCode === 303 ||
        res.responseCode === 307 || res.responseCode === 308) {
      if (hop >= maxRedirects) throw new Error('更新源重定向次数过多');
      const nextUrl = resolveRedirectUrl(currentUrl, header(res.header, 'location'));
      if (!isAllowedHttpsUrl(nextUrl)) {
        throw new Error('更新源重定向地址不受信任');
      }
      currentUrl = nextUrl;
      continue;
    }
    return res;
  }
  throw new Error('更新源重定向次数过多');
}

function decode(data: ArrayBuffer): string {
  return new util.TextDecoder('utf-8').decodeToString(new Uint8Array(data));
}

export interface AnnouncementItem {
  id: string;
  title: string;
  body: string;
}

const announcementUrls = [
  'https://atipiu.github.io/PiuLink-Community/announcements.json',
  'https://blog.atipiu.org/piulink/announcements.json',
];

export function announcementId(title: string, body: string): string {
  let h = 2166136261;
  const s = `${title}\n${body}`;
  for (let i = 0; i < s.length; i++) {
    h ^= s.charCodeAt(i);
    h = Math.imul(h, 16777619);
  }
  return (h >>> 0).toString(16);
}

export async function fetchAnnouncements(lang: string = 'zh-CN'): Promise<AnnouncementItem[]> {
  const norm = (lang || 'zh-CN').trim().toLowerCase().replace(/_/g, '-');
  const isZh = norm.length === 0 || norm.startsWith('zh');
  const isZhTw = norm.includes('hant') || norm.startsWith('zh-tw') || norm.startsWith('zh-hk') || norm.startsWith('zh-mo');
  for (const url of announcementUrls) {
    try {
      const res = await get(url, 16 * 1024, '', 5000, 5000);
      if (res.responseCode < 200 || res.responseCode >= 300) continue;
      const parsedRoot = JSON.parse(decode(res.result as ArrayBuffer)) as Object;
      if (!isPlainObject(parsedRoot)) continue;
      const root = parsedRoot as Record<string, Object>;
      if (root['version'] !== 1 || !Array.isArray(root['items'])) continue;
      const items: AnnouncementItem[] = [];
      for (const raw of (root['items'] as Array<Record<string, Object>>).slice(0, 3)) {
        if (!isPlainObject(raw)) continue;
        const locales = isPlainObject(raw['locales'] as Object)
          ? (raw['locales'] as Record<string, Record<string, Object>>)
          : undefined;
        let chosenTitle = String(raw['title'] || '').trim();
        let chosenBody = String(raw['body'] || '').trim();
        if (locales && typeof locales === 'object') {
          const keys = Object.keys(locales);
          let matchedKey = '';
          if (isZhTw) {
            matchedKey = keys.find((k) => {
              const kl = k.toLowerCase().replace(/_/g, '-');
              return kl === 'zh-tw' || kl === 'zh-hk' || kl === 'zh-hant';
            }) || '';
          } else if (!isZh) {
            const base = norm.split('-')[0];
            matchedKey = keys.find((k) => {
              const kl = k.toLowerCase().replace(/_/g, '-');
              return kl === norm || kl === base;
            }) || keys.find((k) => k.toLowerCase() === 'en') || '';
          }
          if (matchedKey && locales[matchedKey]) {
            const locTitle = String(locales[matchedKey]['title'] || '').trim();
            const locBody = String(locales[matchedKey]['body'] || '').trim();
            if (locTitle.length > 0 && locBody.length > 0) {
              chosenTitle = locTitle;
              chosenBody = locBody;
            }
          }
        }
        if (chosenTitle.length > 0 && chosenBody.length > 0) {
          const explicitId = typeof raw['id'] === 'string' ? raw['id'].trim() : '';
          const id = (explicitId.length > 0 && explicitId.length <= 64)
            ? explicitId
            : announcementId(chosenTitle, chosenBody);
          items.push({ id, title: chosenTitle, body: chosenBody });
        }
      }
      return items;
    } catch (_) {
    }
  }
  return [];
}

export async function checkRelease(installed: string): Promise<HapRelease | undefined> {
  const origins = [official, officialIp, raw];
  const errors: string[] = [];
  for (const origin of origins) {
    try {
      return await checkCatalog(origin, installed);
    } catch (err) {
      errors.push(origin + ': ' + ((err as Error).message || String(err)));
    }
  }
  throw new Error(errors.join('；'));
}

async function checkCatalog(origin: string, installed: string): Promise<HapRelease | undefined> {
  const res = await get(origin + 'channels.json', 256 * 1024, '', 10000, 10000);
  if (res.responseCode !== 200) throw new Error('无法读取更新目录 (HTTP ' + res.responseCode + ')');
  const sigRes = await get(origin + 'channels.json.sig', 256, '', 10000, 10000);
  if (sigRes.responseCode !== 200) throw new Error('无法读取更新目录签名 (HTTP ' + sigRes.responseCode + ')');
  const catalogBuf = res.result as ArrayBuffer;
  const sigBuf = sigRes.result as ArrayBuffer;
  await verifyCatalogSignature(new Uint8Array(catalogBuf), new Uint8Array(sigBuf));
  const parsedCatalog = JSON.parse(decode(catalogBuf)) as Object;
  if (!isPlainObject(parsedCatalog)) throw new Error('鸿蒙更新目录格式无效');
  const catalog = parsedCatalog as Record<string, HapRelease>;
  const r = catalog['harmony-client'];
  const version = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/;
  if (!isPlainObject(r as Object) || !version.test(r.version) || !version.test(installed) ||
      (r.name !== 'PiuLink-HarmonyOS-' + r.version + '-unsigned.hap' &&
       r.name !== 'PiuLink-v' + r.version + '-harmonyos-unsigned.hap') ||
      (r.tag !== 'harmony-' + r.version && r.tag !== 'v' + r.version) ||
      !hashPattern.test(r.sha256) || !hashPattern.test(r.mapSha256) ||
      !Number.isSafeInteger(r.bytes) || r.bytes < 1 || r.bytes > maxHapBytes ||
      (r.cdnUrl !== undefined && r.cdnUrl !== cdn + assets + r.tag + '/' + r.name)) {
    throw new Error('鸿蒙更新目录数据有误');
  }
  const a = r.version.split('.');
  const b = installed.split('.');
  for (let i = 0; i < 3; i++) {
    if (Number(a[i]) !== Number(b[i])) return Number(a[i]) > Number(b[i]) ? r : undefined;
  }
  return undefined;
}

async function sha(bytes: Uint8Array): Promise<string> {
  const md = cryptoFramework.createMd('SHA256');
  await md.update({ data: bytes });
  const result = await md.digest();
  let hex = '';
  for (const value of result.data) hex += value.toString(16).padStart(2, '0');
  return hex;
}

async function blocks(r: HapRelease): Promise<Block[]> {
  const origins = [official, officialIp, raw];
  const errors: string[] = [];
  for (const origin of origins) {
    try {
      return await readBlocks(origin, r);
    } catch (err) {
      errors.push(origin + ': ' + ((err as Error).message || String(err)));
    }
  }
  throw new Error(errors.join('；'));
}

async function readBlocks(origin: string, r: HapRelease): Promise<Block[]> {
  const response = await get(origin + 'maps/' + r.mapSha256 + '.gz', 2 * 1024 * 1024, '', 10000, 10000);
  const packed = response.result as ArrayBuffer;
  if (response.responseCode !== 200 || await sha(new Uint8Array(packed)) !== r.mapSha256) {
    throw new Error('分块索引校验失败');
  }
  const output = new ArrayBuffer(4 * 1024 * 1024);
  const zip = zlib.createZipSync();
  const stream: zlib.ZStream = {};
  await zip.inflateInit2(stream, 31);
  try {
    stream.nextIn = packed;
    stream.availableIn = packed.byteLength;
    stream.nextOut = output;
    stream.availableOut = output.byteLength;
    if (await zip.inflate(stream, zlib.CompressFlushMode.FINISH) !== zlib.ReturnStatus.STREAM_END) {
      throw new Error('分块索引解压失败');
    }
    const result = await zip.getZStream();
    const length = result.totalOut;
    if (length === undefined || length < 1 || length > output.byteLength) throw new Error('分块索引长度有误');
    const parsedBlocks = JSON.parse(decode(output.slice(0, length))) as Object;
    if (!Array.isArray(parsedBlocks)) throw new Error('分块索引格式无效');
    const data = parsedBlocks as Block[];
    let size = 0;
    for (const b of data) {
      if (!isPlainObject(b as Object) || !Number.isInteger(b.n) || b.n < 1 || b.n > maxBlock || !hashPattern.test(b.h)) {
        throw new Error('分块数据有误');
      }
      size += b.n;
    }
    if (size !== r.bytes) throw new Error('索引与包大小不符');
    return data;
  } finally { await zip.inflateEnd(stream); }
}

// Identical low 16 bits and cut points to packages/direct-tunnel/updates/blocks.go.
function gearTable(): number[] {
  let x = BigInt('0x6a09e667f3bcc909');
  const table: number[] = [];
  for (let i = 0; i < 256; i++) {
    x = BigInt.asUintN(64, x ^ (x << BigInt(13)));
    x ^= x >> BigInt(7);
    x = BigInt.asUintN(64, x ^ (x << BigInt(17)));
    table.push(Number(x & BigInt(65535)));
  }
  return table;
}

async function indexBase(fd: number, size: number): Promise<Map<string, number>> {
  const found = new Map<string, number>();
  const gear = gearTable();
  const input = new ArrayBuffer(512 * 1024);
  const buffer = new Uint8Array(input);
  const chunk = new Uint8Array(maxBlock);
  let pos = 0;
  let length = 0;
  let roll = 0;
  while (pos < size) {
    const count = fs.readSync(fd, input);
    if (count <= 0) throw new Error('旧 HAP 读取中断');
    for (let i = 0; i < count; i++) {
      const value = buffer[i];
      chunk[length++] = value;
      roll = ((roll << 1) + gear[value]) & 65535;
      if (length === maxBlock || (length >= 16 * 1024 && roll === 0)) {
        found.set(await sha(chunk.subarray(0, length)), pos + i + 1 - length);
        length = 0;
        roll = 0;
      }
    }
    pos += count;
    await new Promise<void>((done) => { setTimeout(done, 0); });
  }
  if (length) found.set(await sha(chunk.subarray(0, length)), pos - length);
  return found;
}

function write(fd: number, bytes: ArrayBuffer): void {
  if (fs.writeSync(fd, bytes) !== bytes.byteLength) throw new Error('更新包写入不完整');
}

function header(headers: Object, name: string): string {
  const values = headers as Record<string, string>;
  for (const key of Object.keys(values)) if (key.toLowerCase() === name) return String(values[key]);
  return '';
}

function closeQuietly(file: fs.File | undefined): void {
  if (!file) return;
  try { fs.closeSync(file); } catch { /* ignore */ }
}

async function copyReusableBlocks(map: Block[], totalBytes: number, oldPath: string,
  outputFd: number): Promise<Span[]> {
  let local: fs.File | undefined;
  try {
    local = fs.openSync(oldPath, fs.OpenMode.READ_ONLY);
    const size = fs.statSync(local.fd).size;
    if (size < 1 || size > 1024 * 1024 * 1024) throw new Error('旧 HAP 大小无效');
    const index = await indexBase(local.fd, size);
    const missing: Span[] = [];
    let pos = 0;
    for (const b of map) {
      const offset = index.get(b.h);
      if (offset !== undefined) {
        fs.lseek(local.fd, offset);
        fs.lseek(outputFd, pos);
        const buf = new ArrayBuffer(b.n);
        if (fs.readSync(local.fd, buf) !== b.n) throw new Error('旧 HAP 已变化');
        write(outputFd, buf);
      } else {
        const last = missing.length ? missing[missing.length - 1] : undefined;
        if (last && pos - last.end <= 65536) last.end = pos + b.n;
        else missing.push({ start: pos, end: pos + b.n });
      }
      pos += b.n;
    }
    if (pos !== totalBytes) throw new Error('分块长度不匹配');
    return missing;
  } finally {
    closeQuietly(local);
  }
}

async function streamRangeOrFull(
  url: string,
  start: number,
  end: number,
  totalBytes: number,
  outputFd: number,
  tmp: string,
  progress: (text: string) => void,
  alreadyDownloaded: number,
  totalNeeded: number
): Promise<StreamRangeResult> {
  const expectedSpanLen = end - start;
  const expectedRangeHeader = 'bytes ' + start + '-' + (end - 1) + '/' + totalBytes;
  let currentUrl = url;
  const fullTmp = tmp + '.full';

  for (let hop = 0; hop <= maxRedirects; hop++) {
    if (!isAllowedHttpsUrl(currentUrl)) {
      throw new Error('更新源跳转至不允许的地址');
    }
    const client = http.createHttp();
    let location = '';
    let contentEncoding = '';
    let contentRange = '';
    let contentLength = -1;
    const transfer = new RangedDownloadState();
    let chunkWritten = 0;
    let rangeOffset = start;

    client.on('headersReceive', (hdr: Object) => {
      location = header(hdr, 'location');
      contentEncoding = header(hdr, 'content-encoding').trim().toLowerCase();
      contentRange = header(hdr, 'content-range').trim();
      const clRaw = header(hdr, 'content-length').trim();
      const clParsed = clRaw ? Number(clRaw) : -1;
      contentLength = Number.isInteger(clParsed) && clParsed >= 0 ? clParsed : -1;

      if (contentEncoding && contentEncoding !== 'identity') {
        transfer.streamErr = new Error('更新源返回了意外的内容编码 (' + contentEncoding + ')，请重试');
        return;
      }
      if (location) {
        transfer.writeMode = 'none';
        return;
      }
      if (contentRange === expectedRangeHeader) {
        transfer.writeMode = 'range';
        return;
      }
      if (contentRange) {
        transfer.streamErr = new Error('更新源返回的下载范围不符，请重试');
        return;
      }
      if (contentLength > totalBytes) {
        transfer.streamErr = new Error('更新源返回的包大小超出预期，请重试');
        return;
      }
      if (contentLength === totalBytes || contentLength < 0) {
        transfer.writeMode = 'full';
      }
    });

    client.on('dataReceive', (chunk: ArrayBuffer) => {
      if (transfer.streamErr || transfer.writeMode === 'none' || chunk.byteLength === 0) {
        return;
      }
      try {
        if (transfer.writeMode === 'range') {
          if (chunkWritten + chunk.byteLength > expectedSpanLen) {
            transfer.streamErr = new Error('更新源返回的分片大小超出预期，请重试');
            return;
          }
          fs.lseek(outputFd, rangeOffset);
          write(outputFd, chunk);
          rangeOffset += chunk.byteLength;
          chunkWritten += chunk.byteLength;
          progress('正在下载 ' + mib(alreadyDownloaded + chunkWritten) + ' / ' + mib(totalNeeded) + ' MiB');
        } else if (transfer.writeMode === 'full') {
          if (chunkWritten + chunk.byteLength > totalBytes) {
            transfer.streamErr = new Error('更新源返回的完整包大小超出预期，请重试');
            return;
          }
          if (!transfer.fullFile) {
            transfer.fullFile = fs.openSync(fullTmp, fs.OpenMode.CREATE | fs.OpenMode.READ_WRITE | fs.OpenMode.TRUNC);
          }
          write(transfer.fullFile.fd, chunk);
          chunkWritten += chunk.byteLength;
          progress('正在下载 ' + mib(chunkWritten) + ' / ' + mib(totalBytes) + ' MiB');
        }
      } catch (err) {
        transfer.streamErr = err as Error;
      }
    });

    let statusCode = 0;
    let keepFullTmp = false;
    try {
      try {
        statusCode = await client.requestInStream(currentUrl, {
          header: {
            'Accept-Encoding': 'identity',
            'Range': 'bytes=' + start + '-' + (end - 1)
          },
          usingCache: false,
          maxRedirects: 0,
          connectTimeout: 20000,
          readTimeout: 60000
        });
      } finally {
        try { client.off('headersReceive'); } catch { /* ignore */ }
        try { client.off('dataReceive'); } catch { /* ignore */ }
        client.destroy();
      }

      if (statusCode === 301 || statusCode === 302 || statusCode === 303 ||
          statusCode === 307 || statusCode === 308) {
        if (hop >= maxRedirects) throw new Error('更新源重定向次数过多');
        const nextUrl = resolveRedirectUrl(currentUrl, location);
        if (!isAllowedHttpsUrl(nextUrl)) {
          throw new Error('更新源重定向地址不受信任');
        }
        currentUrl = nextUrl;
        continue;
      }

      if (transfer.streamErr) {
        throw transfer.streamErr;
      }

      if (statusCode === 200) {
        const targetFile = transfer.fullFile;
        transfer.fullFile = undefined;
        if (targetFile) {
          try { fs.fsyncSync(targetFile.fd); } catch { /* ignore */ }
          closeQuietly(targetFile);
        }
        if (transfer.writeMode !== 'full' || chunkWritten !== totalBytes) {
          throw new Error('更新源返回的完整包大小不符，请重试');
        }
        keepFullTmp = true;
        return { fullReplaced: true, bytesWritten: chunkWritten, fullTmpPath: fullTmp };
      }

      if (statusCode === 206) {
        if (transfer.writeMode !== 'range' || chunkWritten !== expectedSpanLen) {
          throw new Error('更新源返回的下载范围不符，请重试');
        }
        return { fullReplaced: false, bytesWritten: chunkWritten, fullTmpPath: '' };
      }

      throw new Error('更新源返回异常状态码 (HTTP ' + statusCode + ')');
    } finally {
      closeQuietly(transfer.fullFile);
      transfer.fullFile = undefined;
      if (!keepFullTmp && canAccess(fullTmp)) {
        try { fs.unlinkSync(fullTmp); } catch { /* ignore */ }
      }
    }
  }
  throw new Error('更新源重定向次数过多');
}

async function reconstruct(r: HapRelease, dir: string, baseCandidates: string[], tmp: string,
  progress: (text: string) => void, source: string): Promise<HapResult> {
  const map = await blocks(r);
  let output: fs.File | undefined = fs.openSync(tmp, fs.OpenMode.CREATE | fs.OpenMode.READ_WRITE | fs.OpenMode.TRUNC);
  let network = 0;
  let replacedByFull = false;
  let fullTmpToPromote = '';
  try {
    let missing: Span[] | undefined;
    let triedBase = false;
    for (const candidate of baseCandidates) {
      if (!candidate) continue;
      triedBase = true;
      try {
        missing = await copyReusableBlocks(map, r.bytes, candidate, output.fd);
        break;
      } catch {
        // Local cached or installed base HAP is unreadable/corrupt; try next candidate or fall back to full download.
        fs.truncateSync(output.fd, 0);
        fs.lseek(output.fd, 0);
      }
    }
    if (!missing) {
      if (triedBase) progress('本地旧包不可用，改为完整包下载');
      missing = [{ start: 0, end: r.bytes }];
    }
    const url = source + r.tag + '/' + r.name;
    const needed = missing.reduce((sum: number, s: Span) => sum + s.end - s.start, 0);
    for (const span of missing) {
      for (let start = span.start; start < span.end; ) {
        const end = Math.min(start + 4 * 1024 * 1024, span.end);
        progress('正在下载 ' + mib(network) + ' / ' + mib(needed) + ' MiB');
        const step = await streamRangeOrFull(url, start, end, r.bytes, output.fd, tmp, progress, network, needed);
        if (step.fullReplaced) {
          network = step.bytesWritten;
          replacedByFull = true;
          fullTmpToPromote = step.fullTmpPath;
          break;
        }
        network += step.bytesWritten;
        start = end;
      }
      if (replacedByFull) break;
    }
  } finally {
    closeQuietly(output);
    output = undefined;
  }
  if (fullTmpToPromote) {
    try {
      fs.renameSync(fullTmpToPromote, tmp);
    } finally {
      if (canAccess(fullTmpToPromote)) {
        try { fs.unlinkSync(fullTmpToPromote); } catch { /* ignore */ }
      }
    }
  }
  if ((await fileHash.hash(tmp, 'sha256')).toLowerCase() !== r.sha256) throw new Error('最终 HAP 校验失败，请重试');
  const path = dir + '/' + r.name;
  fs.renameSync(tmp, path);
  return { path: path, downloaded: network, reused: replacedByFull ? 0 : r.bytes - network };
}

export function mib(n: number): string { return (n / 1048576).toFixed(2); }

function canAccess(path: string): boolean {
  if (!path) return false;
  try { return fs.accessSync(path); } catch { return false; }
}

async function prepare(r: HapRelease, cache: string, installed: string, bundleDir: string,
  selected: string, progress: (text: string) => void): Promise<HapResult> {
  const dir = cache + '/piulink-updates';
  if (!canAccess(dir)) fs.mkdirSync(dir);
  const path = dir + '/' + r.name;
  try {
    if (canAccess(path) && (await fileHash.hash(path, 'sha256')).toLowerCase() === r.sha256) {
      const staleFull = path + '.tmp.full';
      try { if (canAccess(staleFull)) fs.unlinkSync(staleFull); } catch {}
      return { path: path, downloaded: 0, reused: r.bytes };
    }
  } catch { /* ignore unreadable cached target and redownload */ }
  const cachedLegacy = dir + '/PiuLink-HarmonyOS-' + installed + '-unsigned.hap';
  const cachedCurrent = dir + '/PiuLink-v' + installed + '-harmonyos-unsigned.hap';
  const installedHap = bundleDir + '/entry.hap';
  const baseCandidates: string[] = [];
  if (selected) {
    baseCandidates.push(selected);
  } else {
    if (canAccess(cachedCurrent)) baseCandidates.push(cachedCurrent);
    if (canAccess(cachedLegacy)) baseCandidates.push(cachedLegacy);
    try {
      const entries = fs.listFileSync(dir);
      for (const name of entries) {
        if (name.endsWith('.hap') && name !== r.name) {
          const candidate = dir + '/' + name;
          if (!baseCandidates.includes(candidate)) baseCandidates.push(candidate);
        }
      }
    } catch { /* ignore listing errors */ }
    if (canAccess(installedHap)) baseCandidates.push(installedHap);
  }
  const tmp = dir + '/.part-' + util.generateRandomUUID();
  const pruneOldHaps = (): void => {
    try {
      for (const name of fs.listFileSync(dir)) {
        if (name.endsWith('.hap') && name !== r.name) {
          try { fs.unlinkSync(dir + '/' + name); } catch { /* ignore */ }
        }
      }
    } catch { /* ignore */ }
  };
  try {
    try {
      const res = await reconstruct(r, dir, baseCandidates, tmp, progress, cdn + assets);
      pruneOldHaps();
      return res;
    } catch (cdnErr) {
      progress('CDN 下载失败，正在尝试 GitHub 备用源');
      try {
        const res = await reconstruct(r, dir, baseCandidates, tmp, progress, assets);
        pruneOldHaps();
        return res;
      } catch (ghErr) {
        const cdnMsg = (cdnErr as Error).message || String(cdnErr);
        const ghMsg = (ghErr as Error).message || String(ghErr);
        throw new Error('CDN: ' + cdnMsg + '；GitHub: ' + ghMsg);
      }
    }
  } finally {
    if (canAccess(tmp)) { try { fs.unlinkSync(tmp); } catch { /* ignore */ } }
    const fullTmp = tmp + '.full';
    if (canAccess(fullTmp)) { try { fs.unlinkSync(fullTmp); } catch { /* ignore */ } }
  }
}

const pending = new Map<string, Promise<HapResult>>();

export async function prepareRelease(r: HapRelease, cache: string, installed: string, bundleDir: string,
  selected: string, progress: (text: string) => void): Promise<HapResult> {
  const key = cache + '/' + r.sha256;
  const active = pending.get(key);
  if (active) return await active;
  const task = prepare(r, cache, installed, bundleDir, selected, progress);
  pending.set(key, task);
  try { return await task; }
  finally { pending.delete(key); }
}


// Retain callback assignments across request completion in ArkTS.
class RangedDownloadState {
  writeMode: 'none' | 'range' | 'full' = 'none';
  streamErr?: Error;
  fullFile?: fs.File;
}
