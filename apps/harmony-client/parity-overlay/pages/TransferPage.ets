/*
 * PiuLink for HarmonyOS
 * 文件传输页面 — 配对状态、文本发送到主机剪贴板、文件选择与传输日志
 */

import { abilityAccessCtrl, bundleManager, common, ConfigurationConstant, Permissions } from '@kit.AbilityKit';
import { deviceInfo, pasteboard } from '@kit.BasicServicesKit';
import { fileIo, picker } from '@kit.CoreFileKit';
import { AppNav } from '../common/AppNav';
import { Logger } from '../common/Logger';
import { AppColors, AppShadows, AppSizes, AppSpacing } from '../common/Theme';
import {
  DEFAULT_COMPANION_PORT,
  HostCompanionService,
  TransferFileEntry,
  TransferPairResponse,
  TransferRootEntry
} from '../service/HostCompanionService';
import { ComputerManager } from '../service/ComputerManager';
import { SettingsKeys } from '../service/SettingsService';
import { PreferencesUtil } from '../utils/PreferencesUtil';
import { StringUtil } from '../utils/StringUtil';
import { ToastQueue } from '../utils/ToastQueue';

const TAG = 'TransferPage';
const DEFAULT_TRANSFER_PORT = 48012;

function isSensitiveClipboardText(text: string): boolean {
  if (/-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----/.test(text)) {
    return true;
  }
  if (/^(ghp_|gho_|github_pat_|sk-[A-Za-z0-9]{16,}|AKIA[0-9A-Z]{16})/.test(text)) {
    return true;
  }
  if (/^eyJ[A-Za-z0-9_-]{10,}\.eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}$/.test(text)) {
    return true;
  }
  return false;
}

export interface TransferPageParams {
  computerUuid: string;
  computerName: string;
  host: string;
  companionPort: number;
  serverCert?: string;
  transferPort?: number;
}

type PairStatusKind = 'checking' | 'paired' | 'denied' | 'error';
type TransferLogKind = 'text' | 'file' | 'pair';
type TransferLogStatus = 'success' | 'pending' | 'error';

interface SelectedFileInfo {
  uri: string;
  name: string;
  size: number;
  sizeText: string;
  status: string;
}

interface TransferLogItem {
  id: string;
  kind: TransferLogKind;
  title: string;
  detail: string;
  status: TransferLogStatus;
  timeText: string;
}

function formatByteSize(bytes: number): string {
  if (bytes < 0) {
    return '0 B';
  }
  if (bytes < 1024) {
    return `${bytes} B`;
  }
  if (bytes < 1024 * 1024) {
    return `${(bytes / 1024).toFixed(1)} KB`;
  }
  if (bytes < 1024 * 1024 * 1024) {
    return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
  }
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

function extractFileNameFromUri(uri: string): string {
  let decoded = uri;
  try {
    decoded = decodeURIComponent(uri);
  } catch (_e) {
    decoded = uri;
  }
  const slashIdx = decoded.lastIndexOf('/');
  if (slashIdx >= 0 && slashIdx < decoded.length - 1) {
    return decoded.substring(slashIdx + 1);
  }
  return decoded;
}

function formatNowTime(): string {
  const now = new Date();
  const hh = now.getHours().toString().padStart(2, '0');
  const mm = now.getMinutes().toString().padStart(2, '0');
  const ss = now.getSeconds().toString().padStart(2, '0');
  return `${hh}:${mm}:${ss}`;
}

@Component
struct TransferPage {
  @StorageProp('topSafeHeight') topSafeHeight: number = 56;

  @State computerUuid: string = '';
  @State computerName: string = '目标主机';
  @State host: string = '';
  @State companionPort: number = DEFAULT_COMPANION_PORT;
  @State transferPort: number = DEFAULT_TRANSFER_PORT;
  private serverCert?: string = undefined;

  @State pairStatus: PairStatusKind = 'checking';
  @State pairDetail: string = '正在检查主机文件传输配对状态...';
  @State isPairingBusy: boolean = false;
  @State savedToken: string = '';

  @State textInput: string = '';
  @State isSendingText: boolean = false;
  private textDraftRevision: number = 0;
  private pasteRequestSeq: number = 0;
  @State isPickingFiles: boolean = false;
  @State isUploadingFiles: boolean = false;
  @State uploadProgressLabel: string = '';
  @State activeUploadTaskId: number = 0;
  @State selectedFiles: SelectedFileInfo[] = [];
  @State transferLogs: TransferLogItem[] = [];
  @State private isDarkMode: boolean = false;
  private uploadCancelled: boolean = false;

  // 远程电脑目录浏览与下载状态
  @State remoteRoots: TransferRootEntry[] = [];
  private dirRequestSeq: number = 0;
  @State remoteCurrentPath: string = '';
  @State remoteParentPath: string = '';
  @State remoteEntries: TransferFileEntry[] = [];
  @State isLoadingRemoteDir: boolean = false;
  @State remoteBrowserMessage: string = '点击刷新浏览远程电脑文件';
  @State downloadingRemotePath: string = '';
  @State downloadProgressLabel: string = '';

  private remoteClipboardSequence: number | null = null;
  private sessionId: string = StringUtil.generateUUID();

  private disposed: boolean = false;

  aboutToDisappear(): void {
    this.disposed = true;
    this.uploadCancelled = true;
    if (this.activeUploadTaskId !== 0) {
      HostCompanionService.cancelTransferUpload(this.activeUploadTaskId);
    }
  }

  aboutToAppear(): void {
    this.disposed = false;
    try {
      const ctx = this.getUIContext().getHostContext() as common.UIAbilityContext;
      this.isDarkMode = ctx?.config?.colorMode === ConfigurationConstant.ColorMode.COLOR_MODE_DARK;
      if (ctx?.cacheDir) {
        HostCompanionService.cleanupStaleUploadStaging(ctx.cacheDir);
      }
    } catch (_e) {
      this.isDarkMode = false;
    }
    try {
      const params = AppNav.topParams<TransferPageParams>();
      if (params) {
        this.computerUuid = params.computerUuid || '';
        this.computerName = params.computerName || params.host || '目标主机';
        this.host = params.host || '';
        this.companionPort = params.companionPort > 0 ? params.companionPort : DEFAULT_COMPANION_PORT;
        this.serverCert = params.serverCert;
        this.transferPort = params.transferPort && params.transferPort > 0
          ? params.transferPort
          : DEFAULT_TRANSFER_PORT;
      }
    } catch (err) {
      Logger.warn(TAG, `读取路由参数失败: ${(err as Error).message}`);
    }
    this.initializePairing();
  }

  private tokenPreferenceKey(): string {
    return `piulink.transfer.token.${this.computerUuid || this.host}`;
  }

  private async getOrCreateClientDeviceId(): Promise<string> {
    const key = 'piulink.client.device_id';
    try {
      const existing = await PreferencesUtil.get<string>(key, '');
      if (existing && existing.trim().length > 0) {
        return existing.trim();
      }
      const generated = StringUtil.generateUUID();
      await PreferencesUtil.put(key, generated);
      return generated;
    } catch (_e) {
      return this.sessionId;
    }
  }

  private getDeviceName(): string {
    return deviceInfo.marketName || deviceInfo.productModel || 'HarmonyOS';
  }

  private appendLog(kind: TransferLogKind, title: string, detail: string, status: TransferLogStatus): void {
    const entry: TransferLogItem = {
      id: `${Date.now()}_${Math.random().toString(36).substring(2, 8)}`,
      kind: kind,
      title: title,
      detail: detail,
      status: status,
      timeText: formatNowTime()
    };
    const next: TransferLogItem[] = [entry];
    const limit = Math.min(this.transferLogs.length, 19);
    for (let i = 0; i < limit; i++) {
      next.push(this.transferLogs[i]);
    }
    this.transferLogs = next;
  }

  private async initializePairing(): Promise<void> {
    if (!this.host) {
      this.pairStatus = 'error';
      this.pairDetail = '缺少有效的主机地址';
      return;
    }
    try {
      this.savedToken = await PreferencesUtil.get<string>(this.tokenPreferenceKey(), '');
    } catch (_e) {
      this.savedToken = '';
    }
    await this.checkOrRequestPairing(true);
    await this.loadRemoteRoots();
  }

  private async loadRemoteRoots(): Promise<void> {
    if (!this.host) {
      return;
    }
    const reqSeq = ++this.dirRequestSeq;
    this.isLoadingRemoteDir = true;
    this.remoteBrowserMessage = '正在获取远程电脑目录...';
    try {
      const roots = await HostCompanionService.listTransferRoots(this.host, this.companionPort, this.serverCert);
      if (reqSeq !== this.dirRequestSeq) {
        return;
      }
      this.remoteRoots = roots;
      if (roots.length > 0) {
        await this.openRemoteDirectory(roots[0].path);
      } else {
        this.remoteEntries = [];
        this.remoteBrowserMessage = '未获取到电脑目录，请确认主机已配对并在线';
      }
    } catch (err) {
      if (reqSeq !== this.dirRequestSeq) {
        return;
      }
      this.remoteEntries = [];
      this.remoteBrowserMessage = `获取目录失败: ${(err as Error).message}`;
    } finally {
      if (reqSeq === this.dirRequestSeq) {
        this.isLoadingRemoteDir = false;
      }
    }
  }

  private async openRemoteDirectory(remotePath: string): Promise<void> {
    if (!this.host || !remotePath) {
      return;
    }
    const reqSeq = ++this.dirRequestSeq;
    this.isLoadingRemoteDir = true;
    this.remoteBrowserMessage = '';
    try {
      const res = await HostCompanionService.listTransferDirectory(
        this.host,
        this.companionPort,
        remotePath,
        this.serverCert
      );
      if (reqSeq !== this.dirRequestSeq) {
        return;
      }
      if (!res) {
        this.remoteEntries = [];
        this.remoteBrowserMessage = '读取远程目录失败';
        return;
      }
      if (res.error) {
        this.remoteEntries = [];
        this.remoteBrowserMessage = `无法打开目录: ${res.error}`;
        return;
      }
      this.remoteCurrentPath = res.path;
      this.remoteParentPath = res.parent || '';
      this.remoteEntries = res.entries;
      if (res.entries.length === 0) {
        this.remoteBrowserMessage = '当前文件夹为空';
      }
    } catch (err) {
      if (reqSeq !== this.dirRequestSeq) {
        return;
      }
      this.remoteEntries = [];
      this.remoteBrowserMessage = `读取目录异常: ${(err as Error).message}`;
    } finally {
      if (reqSeq === this.dirRequestSeq) {
        this.isLoadingRemoteDir = false;
      }
    }
  }

  private async downloadRemoteFile(entry: TransferFileEntry): Promise<void> {
    if (this.downloadingRemotePath || !this.host) {
      return;
    }
    this.downloadingRemotePath = entry.path;
    this.downloadProgressLabel = `正在下载 ${entry.name}...`;
    try {
      const ctx = this.getUIContext().getHostContext() as common.UIAbilityContext;
      const downloadDir = `${ctx.filesDir}/downloads`;
      try {
        fileIo.mkdirSync(downloadDir, true);
      } catch (_e) {
        // 已存在
      }
      const safeName = HostCompanionService.sanitizeTransferFileName(entry.name, 'download.bin');
      const destPath = HostCompanionService.resolveUniquePath(downloadDir, safeName);
      const result = await HostCompanionService.downloadTransferFile(
        this.host,
        this.companionPort,
        entry.path,
        destPath,
        this.serverCert,
        (received: number, total: number) => {
          if (total > 0) {
            const pct = Math.min(100, Math.round((received / total) * 100));
            this.downloadProgressLabel = `正在下载 ${entry.name} (${pct}%)`;
          } else {
            this.downloadProgressLabel = `正在下载 ${entry.name} (${formatByteSize(received)})`;
          }
        }
      );
      if (result.ok) {
        const finalDest = result.destPath || destPath;
        const sizeStr = formatByteSize(result.bytesWritten ?? entry.size);
        const savedName = finalDest.substring(finalDest.lastIndexOf('/') + 1);
        ToastQueue.show({ message: `已下载 ${savedName} (${sizeStr})`, duration: 2200 });
        this.appendLog('file', `下载: ${savedName}`, `${sizeStr} · 已保存到 ${finalDest}`, 'success');
      } else {
        const errText = result.error || '未知错误';
        ToastQueue.show({ message: `下载失败: ${errText}`, duration: 2400 });
        this.appendLog('file', `下载失败: ${entry.name}`, errText, 'error');
      }
    } catch (err) {
      const msg = (err as Error).message || '下载异常';
      ToastQueue.show({ message: `下载失败: ${msg}`, duration: 2400 });
      this.appendLog('file', `下载失败: ${entry.name}`, msg, 'error');
    } finally {
      this.downloadingRemotePath = '';
      this.downloadProgressLabel = '';
    }
  }

  private async checkOrRequestPairing(refreshOnly: boolean): Promise<void> {
    if (this.isPairingBusy || !this.host) {
      return;
    }
    this.isPairingBusy = true;
    this.pairStatus = 'checking';
    this.pairDetail = refreshOnly
      ? '正在验证文件传输配对状态...'
      : '正在向主机请求文件传输配对授权，请在主机端确认...';

    try {
      const deviceId = await this.getOrCreateClientDeviceId();
      const result: TransferPairResponse = await HostCompanionService.pairFileTransfer(
        this.host,
        this.companionPort,
        deviceId,
        this.getDeviceName(),
        this.savedToken.length > 0 ? this.savedToken : undefined,
        refreshOnly,
        this.serverCert
      );

      if (!result.error) {
        if (result.token && result.token.length > 0) {
          this.savedToken = result.token;
          try {
            await PreferencesUtil.put(this.tokenPreferenceKey(), result.token);
          } catch (_saveErr) {
            // 忽略本地保存异常
          }
        }
        this.pairStatus = 'paired';
        this.pairDetail = `已建立加密配对 (${result.status || 'ok'})`;
        if (!refreshOnly && !this.disposed) {
          await this.loadRemoteRoots();
          if (this.disposed) return;
          ToastQueue.show({ message: '主机已授权文件传输', duration: 1800 });
          this.appendLog('pair', '文件传输配对成功', `${this.host}:${this.companionPort}`, 'success');
        }
      } else if (
        result.error === 'pairing_denied' ||
        result.status === 'pairing_denied' ||
        result.status === 'http_403'
      ) {
        this.pairStatus = 'denied';
        this.pairDetail = '主机尚未授权本设备进行文件传输，请点击下方按钮请求授权';
        if (!refreshOnly) {
          ToastQueue.show({ message: '主机拒绝了文件传输配对请求', duration: 2200 });
          this.appendLog('pair', '配对请求被拒绝', result.error, 'error');
        }
      } else {
        this.pairStatus = 'error';
        this.pairDetail = `配对状态异常: ${result.error}`;
        if (!refreshOnly) {
          ToastQueue.show({ message: `配对失败: ${result.error}`, duration: 2200 });
          this.appendLog('pair', '文件传输配对失败', result.error, 'error');
        }
      }
    } catch (err) {
      const msg = (err as Error).message || '网络异常';
      this.pairStatus = 'error';
      this.pairDetail = `连接主机失败: ${msg}`;
      if (!refreshOnly) {
        ToastQueue.show({ message: `配对失败: ${msg}`, duration: 2200 });
        this.appendLog('pair', '文件传输配对异常', msg, 'error');
      }
    } finally {
      this.isPairingBusy = false;
    }
  }

  private async ensureClipboardPermissionGranted(): Promise<boolean> {
    try {
      const ctx = this.getUIContext().getHostContext() as common.UIAbilityContext;
      const atManager = abilityAccessCtrl.createAtManager();
      const bundleInfo = await bundleManager.getBundleInfoForSelf(
        bundleManager.BundleFlag.GET_BUNDLE_INFO_WITH_APPLICATION
      );
      const tokenId = bundleInfo.appInfo.accessTokenId;
      const permission: Permissions = 'ohos.permission.READ_PASTEBOARD';

      let granted = atManager.checkAccessTokenSync(tokenId, permission) ===
        abilityAccessCtrl.GrantStatus.PERMISSION_GRANTED;

      if (!granted) {
        Logger.info(TAG, '请求剪贴板权限...');
        const result = await atManager.requestPermissionsFromUser(ctx, [permission]);
        granted = result.authResults.length > 0 &&
          result.authResults[0] === abilityAccessCtrl.GrantStatus.PERMISSION_GRANTED;
      }

      return granted;
    } catch (err) {
      Logger.warn(TAG, `检查剪贴板权限失败: ${(err as Error).message}`);
      return false;
    }
  }

  private async pasteTextFromClipboard(): Promise<void> {
    const startRev = this.textDraftRevision;
    const pasteSeq = ++this.pasteRequestSeq;
    const granted = await this.ensureClipboardPermissionGranted();
    if (this.pasteRequestSeq !== pasteSeq) {
      return;
    }
    if (!granted) {
      ToastQueue.show({ message: '未授予剪贴板权限，无法读取剪贴板', duration: 2000 });
      return;
    }
    try {
      const board = pasteboard.getSystemPasteboard();
      const data = await board.getData();
      if (this.pasteRequestSeq !== pasteSeq) {
        return;
      }
      const text = data.getPrimaryText();
      if (!text || text.trim().length === 0) {
        ToastQueue.show({ message: '剪贴板中没有文本内容', duration: 1500 });
        return;
      }
      if (this.textDraftRevision !== startRev) {
        ToastQueue.show({ message: '输入框内容已变更，已跳过旧剪贴板覆盖', duration: 1600 });
        return;
      }
      this.textInput = text;
      this.textDraftRevision += 1;
      ToastQueue.show({ message: '已粘贴剪贴板文本', duration: 1200 });
    } catch (_err) {
      if (this.pasteRequestSeq === pasteSeq) {
        ToastQueue.show({ message: '读取剪贴板失败', duration: 1500 });
      }
    }
  }

  private async sendTextToHost(): Promise<void> {
    const content = this.textInput.trim();
    if (!content || this.isSendingText) {
      return;
    }
    if (!this.host) {
      ToastQueue.show({ message: '未找到有效主机地址', duration: 1800 });
      return;
    }
    this.isSendingText = true;
    const sendRev = this.textDraftRevision;
    const preview = content.length > 48 ? `${content.substring(0, 48)}…` : content;
    try {
      const privacyFilter = await PreferencesUtil.get<boolean>(SettingsKeys.CLIPBOARD_PRIVACY_FILTER, true);
      if (privacyFilter && isSensitiveClipboardText(content)) {
        ToastQueue.show({
          message: '已拦截疑似敏感密钥/令牌内容（可在设置中关闭剪贴板隐私过滤）',
          duration: 2400
        });
        this.appendLog('text', '已拦截敏感剪贴板文本', '隐私过滤已启用', 'error');
        return;
      }
      let expectedSeq: number | null = this.remoteClipboardSequence;
      if (expectedSeq === null) {
        const currentState = await HostCompanionService.syncClipboard(
          this.host,
          this.companionPort,
          this.sessionId,
          undefined,
          undefined,
          this.serverCert
        );
        if (currentState !== null && typeof currentState.sequence === 'number') {
          this.remoteClipboardSequence = currentState.sequence;
          expectedSeq = currentState.sequence;
        }
      }

      if (expectedSeq === null) {
        ToastQueue.show({ message: '无法读取主机剪贴板状态，请确认已配对并在线', duration: 2200 });
        this.appendLog('text', '发送文本失败', '无法获取主机剪贴板 sequence', 'error');
        return;
      }

      let res = await HostCompanionService.syncClipboard(
        this.host,
        this.companionPort,
        this.sessionId,
        expectedSeq,
        content,
        this.serverCert
      );
      if (res !== null && typeof res.sequence === 'number') {
        this.remoteClipboardSequence = res.sequence;
      }
      if (res !== null && res.applied === false && typeof res.sequence === 'number') {
        res = await HostCompanionService.syncClipboard(
          this.host,
          this.companionPort,
          this.sessionId,
          res.sequence,
          content,
          this.serverCert
        );
        if (res !== null && typeof res.sequence === 'number') {
          this.remoteClipboardSequence = res.sequence;
        }
      }

      if (res !== null && res.applied === true) {
        ToastQueue.show({ message: '文本已发送到主机剪贴板', duration: 1800 });
        this.appendLog('text', '发送文本到主机剪贴板', preview, 'success');
        if (this.textDraftRevision === sendRev) {
          this.textInput = '';
          this.textDraftRevision += 1;
        }
      } else if (res !== null && res.applied === false) {
        ToastQueue.show({ message: '主机剪贴板同步冲突，请重试', duration: 2200 });
        this.appendLog('text', '发送文本冲突', '主机返回 applied=false', 'error');
      } else {
        ToastQueue.show({ message: '主机未接受剪贴板同步，请确认已配对并在线', duration: 2200 });
        this.appendLog('text', '发送文本失败', '主机未返回成功确认', 'error');
      }
    } catch (err) {
      const msg = (err as Error).message || '请求失败';
      ToastQueue.show({ message: `发送失败: ${msg}`, duration: 2200 });
      this.appendLog('text', '发送文本失败', msg, 'error');
    } finally {
      this.isSendingText = false;
    }
  }

  private async pickAndSendFiles(): Promise<void> {
    if (this.isPickingFiles || this.isUploadingFiles) {
      return;
    }
    if (!this.host) {
      ToastQueue.show({ message: '未找到有效主机地址', duration: 1800 });
      return;
    }
    this.isPickingFiles = true;
    try {
      const ctx = this.getUIContext().getHostContext() as common.UIAbilityContext;
      const docPicker = new picker.DocumentViewPicker(ctx);
      const uris: string[] = await docPicker.select({ maxSelectNumber: 5 });
      if (this.disposed || !uris || uris.length === 0) {
        return;
      }

      const picked: SelectedFileInfo[] = [];
      for (let i = 0; i < uris.length; i++) {
        const uri = uris[i];
        const name = extractFileNameFromUri(uri);
        let size = 0;
        try {
          const opened = fileIo.openSync(uri, fileIo.OpenMode.READ_ONLY);
          try {
            const stat = fileIo.statSync(opened.fd);
            size = stat.size;
          } finally {
            fileIo.closeSync(opened);
          }
        } catch (readErr) {
          Logger.warn(TAG, `读取文件元数据失败: ${(readErr as Error).message}`);
        }
        picked.push({
          uri: uri,
          name: name,
          size: size,
          sizeText: formatByteSize(size),
          status: '等待上传...'
        });
      }
      if (this.disposed) return;
      this.selectedFiles = picked.slice(0);
      this.isUploadingFiles = true;
      this.uploadCancelled = false;

      const tunnelFilePort = ComputerManager.getInstance().getP2pFileTransferPort(this.computerUuid);
      let succeeded = 0;
      let failed = 0;
      for (let i = 0; i < picked.length; i++) {
        if (this.uploadCancelled) {
          picked[i].status = '已取消';
          this.selectedFiles = picked.slice(0);
          continue;
        }
        const item = picked[i];
        item.status = '上传中...';
        this.selectedFiles = picked.slice(0);
        const taskId = ((Date.now() + i) & 0x7fffffff) || 1;
        this.activeUploadTaskId = taskId;
        this.uploadProgressLabel = `正在上传 ${item.name} (${i + 1}/${picked.length})...`;

        const result = await HostCompanionService.uploadTransferFile(
          this.host,
          this.companionPort,
          item.uri,
          item.name,
          this.serverCert,
          (sent: number, total: number) => {
            if (this.disposed || this.uploadCancelled) return;
            if (total > 0) {
              const pct = Math.min(100, Math.round((sent / total) * 100));
              this.uploadProgressLabel = `正在上传 ${item.name} (${pct}%)`;
            } else {
              this.uploadProgressLabel = `正在上传 ${item.name} (${formatByteSize(sent)})`;
            }
          },
          tunnelFilePort,
          taskId,
          ctx.cacheDir
        );
        this.activeUploadTaskId = 0;
        if (this.disposed) return;

        if (result.ok) {
          succeeded++;
          const finalSize = result.size ?? item.size;
          item.size = finalSize;
          item.sizeText = formatByteSize(finalSize);
          item.status = result.savedPath ? `已上传到 ${result.savedPath}` : '已上传';
          const detailText = result.savedPath
            ? `${item.sizeText} · 已保存到 ${result.savedPath}`
            : item.sizeText;
          this.appendLog('file', `上传: ${result.fileName || item.name}`, detailText, 'success');
        } else if (this.uploadCancelled) {
          item.status = '已取消';
          this.appendLog('file', `已取消上传: ${item.name}`, '用户取消', 'pending');
        } else {
          failed++;
          const errText = result.error || '未知错误';
          item.status = `上传失败: ${errText}`;
          this.appendLog('file', `上传失败: ${item.name}`, errText, 'error');
        }
        this.selectedFiles = picked.slice(0);
      }

      if (this.uploadCancelled) {
        ToastQueue.show({ message: '已取消文件上传', duration: 1800 });
      } else if (succeeded > 0 && failed === 0) {
        ToastQueue.show({ message: `已成功上传 ${succeeded} 个文件`, duration: 2200 });
      } else if (succeeded > 0 && failed > 0) {
        ToastQueue.show({ message: `上传完成：成功 ${succeeded} 个，失败 ${failed} 个`, duration: 2600 });
      } else if (failed > 0) {
        ToastQueue.show({ message: `${failed} 个文件上传失败`, duration: 2600 });
      }
    } catch (err) {
      if (this.disposed) return;
      const msg = (err as Error).message || '文件选择或上传失败';
      Logger.warn(TAG, `选择/上传文件异常: ${msg}`);
      ToastQueue.show({ message: `上传失败: ${msg}`, duration: 2200 });
    } finally {
      this.isPickingFiles = false;
      this.isUploadingFiles = false;
      this.activeUploadTaskId = 0;
      this.uploadProgressLabel = '';
    }
  }

  private getPairBadgeText(): string {
    if (this.pairStatus === 'paired') return '已配对就绪';
    if (this.pairStatus === 'denied') return '待主机授权';
    if (this.pairStatus === 'checking') return '检测中...';
    return '未就绪';
  }

  private cBg(): string { return this.isDarkMode ? '#0E1420' : '#F5F7FB'; }
  private cPaper(): string { return this.isDarkMode ? '#181F2E' : '#FFFFFF'; }
  private cSoft(): string { return this.isDarkMode ? '#222C3E' : '#F1F4F9'; }
  private cText(): string { return this.isDarkMode ? '#F0F4FF' : '#182238'; }
  private cSub(): string { return this.isDarkMode ? '#B1BDD1' : '#5D6C82'; }
  private cMute(): string { return this.isDarkMode ? '#96A7BF' : '#718096'; }
  private cLine(): string { return this.isDarkMode ? '#2C374B' : '#E5EAF1'; }
  private cBlue(): string { return this.isDarkMode ? '#94B7FF' : '#3261E7'; }
  private cTint(): string { return this.isDarkMode ? '#20365A' : '#EDF3FF'; }
  private cLive(): string { return this.isDarkMode ? '#63DFB6' : '#087F60'; }
  private cMint(): string { return this.isDarkMode ? '#13392F' : '#E2F6ED'; }
  private cWarn(): string { return this.isDarkMode ? '#FFC97E' : '#AB600C'; }
  private cSand(): string { return this.isDarkMode ? '#46331F' : '#FFF3DF'; }
  private cRed(): string { return this.isDarkMode ? '#FF949A' : '#C7424B'; }
  private cRose(): string { return this.isDarkMode ? '#47212C' : '#FFF0EF'; }

  private getPairBadgeColor(): string {
    if (this.pairStatus === 'paired') return this.cLive();
    if (this.pairStatus === 'denied') return this.cWarn();
    if (this.pairStatus === 'checking') return this.cBlue();
    return this.cRed();
  }

  private getPairBadgeBg(): string {
    if (this.pairStatus === 'paired') return this.cMint();
    if (this.pairStatus === 'denied') return this.cSand();
    if (this.pairStatus === 'checking') return this.cTint();
    return this.cRose();
  }

  build() {
    NavDestination() {
      Column() {
        this.NavBar()

        Scroll() {
          Column({ space: 14 }) {
            this.PairingStatusCard()
            this.RemoteBrowserCard()
            this.SendTextCard()
            this.SendFileCard()
            this.TransferLogCard()
            Blank().height(32)
          }
          .width('100%')
          .padding({ left: 16, right: 16, top: 14 })
        }
        .layoutWeight(1)
        .scrollBar(BarState.Off)
        .edgeEffect(EdgeEffect.Spring)
      }
      .width('100%')
      .height('100%')
      .backgroundColor(this.cBg())
    }
    .hideTitleBar(true)
  }

  @Builder
  NavBar() {
    Row() {
      Button({ type: ButtonType.Normal }) {
        Image($r('app.media.ic_back'))
          .width(20)
          .height(20)
          .fillColor(this.cText())
      }
      .width(38)
      .height(38)
      .borderRadius(10)
      .backgroundColor(this.cSoft())
      .onClick(() => AppNav.pop())

      Column({ space: 2 }) {
        Text('文件传输')
          .fontSize(19)
          .fontWeight(FontWeight.Bold)
          .fontColor(this.cText())
        Text(this.computerName)
          .fontSize(12)
          .fontColor(this.cSub())
          .maxLines(1)
          .textOverflow({ overflow: TextOverflow.Ellipsis })
      }
      .alignItems(HorizontalAlign.Start)
      .margin({ left: 10 })
      .layoutWeight(1)

      Button({ type: ButtonType.Normal }) {
        if (this.isPairingBusy) {
          LoadingProgress()
            .width(18)
            .height(18)
            .color(this.cBlue())
        } else {
          Image($r('app.media.ic_refresh'))
            .width(18)
            .height(18)
            .fillColor(this.cText())
        }
      }
      .width(38)
      .height(38)
      .borderRadius(10)
      .backgroundColor(this.cSoft())
      .enabled(!this.isPairingBusy)
      .onClick(() => {
        this.checkOrRequestPairing(true);
      })
    }
    .width('100%')
    .backgroundColor(this.cPaper())
    .border({ width: { bottom: 1 }, color: this.cLine() })
    .padding({ left: 16, right: 16, top: this.topSafeHeight + 2, bottom: 12 })
  }

  @Builder
  PairingStatusCard() {
    Column({ space: 12 }) {
      Row() {
        Row({ space: 8 }) {
          Image($r('app.media.ic_shield'))
            .width(18)
            .height(18)
            .fillColor(this.getPairBadgeColor())
          Text('通道配对状态')
            .fontSize(15)
            .fontWeight(FontWeight.Bold)
            .fontColor(this.cText())
        }

        Blank()

        Row({ space: 6 }) {
          Circle({ width: 7, height: 7 })
            .fill(this.getPairBadgeColor())
          Text(this.getPairBadgeText())
            .fontSize(12)
            .fontWeight(FontWeight.Medium)
            .fontColor(this.getPairBadgeColor())
        }
        .padding({ left: 9, right: 9, top: 4, bottom: 4 })
        .backgroundColor(this.getPairBadgeBg())
        .borderRadius(7)
      }
      .width('100%')

      Text(`${this.host}:${this.companionPort}  ·  传输端口 ${this.transferPort}`)
        .fontSize(12)
        .fontFamily('monospace')
        .fontColor(this.cMute())
        .width('100%')

      Text(this.pairDetail)
        .fontSize(13.5)
        .fontColor(this.cSub())
        .width('100%')

      if (this.pairStatus === 'denied' || this.pairStatus === 'error') {
        Button({ type: ButtonType.Normal }) {
          Row({ space: 8 }) {
            if (this.isPairingBusy) {
              LoadingProgress()
                .width(16)
                .height(16)
                .color('#FFFFFF')
            } else {
              Image($r('app.media.ic_key'))
                .width(16)
                .height(16)
                .fillColor('#FFFFFF')
            }
            Text('请求主机配对授权')
              .fontSize(14)
              .fontWeight(FontWeight.Medium)
              .fontColor('#FFFFFF')
          }
          .justifyContent(FlexAlign.Center)
        }
        .width('100%')
        .height(42)
        .borderRadius(10)
        .backgroundColor('#3261E7')
        .enabled(!this.isPairingBusy)
        .onClick(() => {
          this.checkOrRequestPairing(false);
        })
      }
    }
    .width('100%')
    .padding(16)
    .backgroundColor(this.cPaper())
    .borderRadius(16)
    .border({ width: 1, color: this.cLine() })
  }

  @Builder
  RemoteBrowserCard() {
    Column({ space: 12 }) {
      Row() {
        Row({ space: 8 }) {
          Image($r('app.media.ic_list'))
            .width(18)
            .height(18)
            .fillColor(this.cBlue())
          Text('从电脑浏览与下载')
            .fontSize(15)
            .fontWeight(FontWeight.Bold)
            .fontColor(this.cText())
        }

        Blank()

        Button(this.isLoadingRemoteDir ? '加载中...' : '刷新')
          .height(30)
          .fontSize(12)
          .fontWeight(FontWeight.Medium)
          .fontColor(this.cBlue())
          .backgroundColor(this.cTint())
          .borderRadius(8)
          .padding({ left: 10, right: 10 })
          .enabled(!this.isLoadingRemoteDir)
          .onClick(() => {
            if (this.remoteCurrentPath) {
              this.openRemoteDirectory(this.remoteCurrentPath).catch(() => {});
            } else {
              this.loadRemoteRoots().catch(() => {});
            }
          })
      }
      .width('100%')

      if (this.remoteRoots.length > 0) {
        Scroll() {
          Row({ space: 6 }) {
            ForEach(this.remoteRoots, (root: TransferRootEntry) => {
              Text(root.label)
                .fontSize(12)
                .fontWeight(FontWeight.Medium)
                .fontColor(this.remoteCurrentPath === root.path ? '#FFFFFF' : this.cBlue())
                .padding({ left: 10, right: 10, top: 5, bottom: 5 })
                .borderRadius(8)
                .backgroundColor(this.remoteCurrentPath === root.path ? '#3261E7' : this.cTint())
                .onClick(() => {
                  this.openRemoteDirectory(root.path).catch(() => {});
                })
            }, (root: TransferRootEntry) => root.path)
          }
        }
        .scrollable(ScrollDirection.Horizontal)
        .scrollBar(BarState.Off)
        .width('100%')
      }

      Row({ space: 8 }) {
        if (this.remoteParentPath) {
          Button('‹ 上级')
            .height(28)
            .fontSize(12)
            .fontColor(this.cText())
            .backgroundColor(this.cSoft())
            .borderRadius(8)
            .padding({ left: 10, right: 10 })
            .onClick(() => {
              this.openRemoteDirectory(this.remoteParentPath).catch(() => {});
            })
        }
        Text(this.remoteCurrentPath || '请选择电脑目录')
          .fontSize(12)
          .fontFamily('monospace')
          .fontColor(this.cSub())
          .maxLines(1)
          .textOverflow({ overflow: TextOverflow.Ellipsis })
          .layoutWeight(1)
      }
      .width('100%')

      if (this.downloadProgressLabel) {
        Text(this.downloadProgressLabel)
          .fontSize(12)
          .fontColor(this.cLive())
          .width('100%')
      }

      if (this.isLoadingRemoteDir) {
        Row({ space: 8 }) {
          LoadingProgress().width(18).height(18).color(this.cBlue())
          Text('正在读取电脑目录...').fontSize(12.5).fontColor(this.cSub())
        }
        .width('100%')
        .justifyContent(FlexAlign.Center)
        .padding({ top: 12, bottom: 12 })
      } else if (this.remoteEntries.length === 0) {
        Text(this.remoteBrowserMessage || '暂无文件')
          .fontSize(12.5)
          .fontColor(this.cMute())
          .width('100%')
          .textAlign(TextAlign.Center)
          .padding({ top: 12, bottom: 12 })
      } else {
        Column({ space: 6 }) {
          ForEach(this.remoteEntries, (entry: TransferFileEntry) => {
            Row({ space: 10 }) {
              Text(entry.isDir ? '📁' : '📄')
                .fontSize(16)
              Column({ space: 2 }) {
                Text(entry.name)
                  .fontSize(13.5)
                  .fontWeight(FontWeight.Medium)
                  .fontColor(this.cText())
                  .maxLines(1)
                  .textOverflow({ overflow: TextOverflow.Ellipsis })
                Text(entry.isDir ? '文件夹' : formatByteSize(entry.size))
                  .fontSize(11.5)
                  .fontColor(this.cSub())
              }
              .alignItems(HorizontalAlign.Start)
              .layoutWeight(1)

              Text(entry.isDir ? '打开 ›' : (this.downloadingRemotePath === entry.path ? '下载中...' : '下载'))
                .fontSize(12)
                .fontWeight(FontWeight.Medium)
                .fontColor(entry.isDir ? this.cBlue() : this.cLive())
                .padding({ left: 10, right: 10, top: 5, bottom: 5 })
                .borderRadius(8)
                .backgroundColor(entry.isDir ? this.cTint() : this.cMint())
            }
            .width('100%')
            .padding({ left: 12, right: 12, top: 10, bottom: 10 })
            .backgroundColor(this.cSoft())
            .borderRadius(10)
            .border({ width: 1, color: this.cLine() })
            .onClick(() => {
              if (entry.isDir) {
                this.openRemoteDirectory(entry.path).catch(() => {});
              } else {
                this.downloadRemoteFile(entry).catch(() => {});
              }
            })
          }, (entry: TransferFileEntry) => entry.path)
        }
        .width('100%')
      }
    }
    .width('100%')
    .padding(16)
    .backgroundColor(this.cPaper())
    .borderRadius(16)
    .border({ width: 1, color: this.cLine() })
  }

  @Builder
  SendTextCard() {
    Column({ space: 12 }) {
      Row() {
        Row({ space: 8 }) {
          Image($r('app.media.ic_note_pencil'))
            .width(18)
            .height(18)
            .fillColor(this.cBlue())
          Text('发送文本')
            .fontSize(15)
            .fontWeight(FontWeight.Bold)
            .fontColor(this.cText())
        }

        Blank()

        Button('粘贴剪贴板')
          .height(30)
          .fontSize(12)
          .fontWeight(FontWeight.Medium)
          .fontColor(this.cBlue())
          .backgroundColor(this.cTint())
          .borderRadius(8)
          .padding({ left: 10, right: 10 })
          .onClick(() => {
            this.pasteTextFromClipboard();
          })
      }
      .width('100%')

      TextArea({ placeholder: '输入要发送到主机剪贴板的文本或链接...', text: this.textInput })
        .width('100%')
        .height(96)
        .fontSize(14)
        .fontColor(this.cText())
        .placeholderColor(this.cMute())
        .backgroundColor(this.cSoft())
        .borderRadius(10)
        .border({ width: 1, color: this.cLine() })
        .padding(12)
        .onChange((value: string) => {
          if (value !== this.textInput) {
            this.textInput = value;
            this.textDraftRevision += 1;
          }
        })

      Button({ type: ButtonType.Normal }) {
        Row({ space: 8 }) {
          if (this.isSendingText) {
            LoadingProgress()
              .width(16)
              .height(16)
              .color('#FFFFFF')
          }
          Text(this.isSendingText ? '发送中...' : '发送到主机剪贴板/文件')
            .fontSize(14)
            .fontWeight(FontWeight.Medium)
            .fontColor('#FFFFFF')
        }
        .justifyContent(FlexAlign.Center)
      }
      .width('100%')
      .height(42)
      .borderRadius(10)
      .backgroundColor('#3261E7')
      .opacity(this.textInput.trim().length > 0 && !this.isSendingText ? 1.0 : 0.43)
      .enabled(this.textInput.trim().length > 0 && !this.isSendingText)
      .onClick(() => {
        this.sendTextToHost();
      })
    }
    .width('100%')
    .padding(16)
    .backgroundColor(this.cPaper())
    .borderRadius(16)
    .border({ width: 1, color: this.cLine() })
  }

  @Builder
  SendFileCard() {
    Column({ space: 12 }) {
      Row({ space: 8 }) {
        Image($r('app.media.ic_save_rounded'))
          .width(18)
          .height(18)
          .fillColor(this.cBlue())
        Text('发送文件')
          .fontSize(15)
          .fontWeight(FontWeight.Bold)
          .fontColor(this.cText())
      }
      .width('100%')

      Text('选择本机文件上传到主机（通过加密 mTLS 通道传输，最多同时选择 5 个文件）')
        .fontSize(12.5)
        .fontColor(this.cSub())
        .width('100%')

      if (this.uploadProgressLabel) {
        Text(this.uploadProgressLabel)
          .fontSize(12)
          .fontColor(this.cLive())
          .width('100%')
      }

      Button({ type: ButtonType.Normal }) {
        Row({ space: 8 }) {
          if (this.isUploadingFiles) {
            LoadingProgress()
              .width(16)
              .height(16)
              .color('#FFFFFF')
          } else {
            Image($r('app.media.ic_add'))
              .width(18)
              .height(18)
              .fillColor('#FFFFFF')
          }
          Text(this.isUploadingFiles ? '正在上传...' : '选择并上传文件')
            .fontSize(14)
            .fontWeight(FontWeight.Medium)
            .fontColor('#FFFFFF')
        }
        .justifyContent(FlexAlign.Center)
      }
      .width('100%')
      .height(42)
      .borderRadius(10)
      .backgroundColor('#3261E7')
      .opacity(!this.isPickingFiles && !this.isUploadingFiles && this.host.length > 0 ? 1.0 : 0.43)
      .enabled(!this.isPickingFiles && !this.isUploadingFiles && this.host.length > 0)
      .onClick(() => {
        this.pickAndSendFiles().catch(() => {});
      })

      if (this.isUploadingFiles && this.activeUploadTaskId > 0) {
        Button('取消当前上传')
          .width('100%')
          .height(36)
          .fontSize(13)
          .fontColor(this.cRed())
          .backgroundColor(this.cRose())
          .borderRadius(9)
          .onClick(() => {
            this.uploadCancelled = true;
            HostCompanionService.cancelTransferUpload(this.activeUploadTaskId);
          })
      }

      if (this.selectedFiles.length > 0) {
        Column({ space: 8 }) {
          ForEach(this.selectedFiles, (file: SelectedFileInfo) => {
            Row({ space: 10 }) {
              Column({ space: 2 }) {
                Text(file.name)
                  .fontSize(14)
                  .fontWeight(FontWeight.Medium)
                  .fontColor(this.cText())
                  .maxLines(1)
                  .textOverflow({ overflow: TextOverflow.Ellipsis })
                Text(`${file.sizeText} · ${file.status}`)
                  .fontSize(11.5)
                  .fontColor(
                    file.status.startsWith('已上传')
                      ? this.cLive()
                      : (file.status.startsWith('上传失败') ? this.cRed() : this.cSub())
                  )
                  .maxLines(2)
                  .textOverflow({ overflow: TextOverflow.Ellipsis })
              }
              .alignItems(HorizontalAlign.Start)
              .layoutWeight(1)
            }
            .width('100%')
            .padding(12)
            .backgroundColor(this.cSoft())
            .borderRadius(10)
            .border({ width: 1, color: this.cLine() })
          }, (file: SelectedFileInfo) => `${file.uri}_${file.status}`)
        }
        .width('100%')
      }
    }
    .width('100%')
    .padding(16)
    .backgroundColor(this.cPaper())
    .borderRadius(16)
    .border({ width: 1, color: this.cLine() })
  }

  @Builder
  TransferLogCard() {
    Column({ space: 10 }) {
      Row() {
        Row({ space: 8 }) {
          Image($r('app.media.ic_list'))
            .width(18)
            .height(18)
            .fillColor(this.cSub())
          Text('最近传输记录')
            .fontSize(15)
            .fontWeight(FontWeight.Bold)
            .fontColor(this.cText())
        }

        Blank()

        if (this.transferLogs.length > 0) {
          Text('清空')
            .fontSize(12.5)
            .fontColor(this.cMute())
            .padding({ left: 8, right: 4, top: 4, bottom: 4 })
            .onClick(() => {
              this.transferLogs = [];
            })
        }
      }
      .width('100%')

      if (this.transferLogs.length === 0) {
        Text('暂无传输记录')
          .fontSize(12.5)
          .fontColor(this.cMute())
          .width('100%')
          .textAlign(TextAlign.Center)
          .padding({ top: 12, bottom: 12 })
      } else {
        Column({ space: 8 }) {
          ForEach(this.transferLogs, (item: TransferLogItem) => {
            Row({ space: 10 }) {
              Circle({ width: 8, height: 8 })
                .fill(
                  item.status === 'success'
                    ? this.cLive()
                    : (item.status === 'pending' ? this.cWarn() : this.cRed())
                )

              Column({ space: 2 }) {
                Row() {
                  Text(item.title)
                    .fontSize(13.5)
                    .fontWeight(FontWeight.Medium)
                    .fontColor(this.cText())
                    .maxLines(1)
                    .textOverflow({ overflow: TextOverflow.Ellipsis })
                    .layoutWeight(1)
                  Text(item.timeText)
                    .fontSize(11)
                    .fontColor(this.cMute())
                    .margin({ left: 8 })
                }
                .width('100%')

                Text(item.detail)
                  .fontSize(12)
                  .fontColor(this.cSub())
                  .maxLines(2)
                  .textOverflow({ overflow: TextOverflow.Ellipsis })
                  .width('100%')
              }
              .alignItems(HorizontalAlign.Start)
              .layoutWeight(1)
            }
            .width('100%')
            .padding(12)
            .backgroundColor(this.cSoft())
            .borderRadius(10)
            .border({ width: 1, color: AppColors.CardBorder })
          }, (item: TransferLogItem) => item.id)
        }
        .width('100%')
      }
    }
    .width('100%')
    .padding(AppSpacing.Large)
    .backgroundColor(AppColors.CardBackground)
    .borderRadius(AppSizes.RadiusXLarge)
    .border({ width: 1, color: AppColors.CardBorder })
    .shadow(AppShadows.Small)
  }
}

@Builder
export function TransferPageBuilder() {
  TransferPage()
}
