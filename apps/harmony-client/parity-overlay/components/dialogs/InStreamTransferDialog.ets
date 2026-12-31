/*
 * PiuLink for HarmonyOS
 * 串流内双向文件传输浮层 — 不断开串流即可浏览电脑目录下载文件或发送文本/文件
 */

import { common } from '@kit.AbilityKit';
import { fileIo, picker } from '@kit.CoreFileKit';
import {
  DEFAULT_COMPANION_PORT,
  HostCompanionService,
  TransferFileEntry,
  TransferRootEntry
} from '../../service/HostCompanionService';
import { PreferencesUtil } from '../../utils/PreferencesUtil';
import { SettingsKeys } from '../../service/SettingsService';
import { StringUtil } from '../../utils/StringUtil';
import { ToastQueue } from '../../utils/ToastQueue';

function isSensitiveClipboardText(text: string): boolean {
  if (/-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----/.test(text)) return true;
  if (/^(ghp_|gho_|github_pat_|sk-[A-Za-z0-9]{16,}|AKIA[0-9A-Z]{16})/.test(text)) return true;
  if (/^eyJ[A-Za-z0-9_-]{10,}\.eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}$/.test(text)) return true;
  return false;
}

function formatBytes(bytes: number): string {
  if (bytes < 0) return '0 B';
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

function extractNameFromUri(uri: string): string {
  let decoded = uri;
  try {
    decoded = decodeURIComponent(uri);
  } catch (_e) {
    decoded = uri;
  }
  const idx = decoded.lastIndexOf('/');
  return idx >= 0 && idx < decoded.length - 1 ? decoded.substring(idx + 1) : decoded;
}

@CustomDialog
export struct InStreamTransferDialog {
  controller: CustomDialogController;
  host: string = '';
  companionPort: number = DEFAULT_COMPANION_PORT;
  tunnelFilePort: number = 0;
  computerName: string = '目标主机';
  serverCert?: string = undefined;
  onDismiss: () => void = () => {};

  @State private activeMode: 'download' | 'upload' = 'download';
  @State private roots: TransferRootEntry[] = [];
  @State private currentPath: string = '';
  @State private parentPath: string = '';
  @State private entries: TransferFileEntry[] = [];
  @State private isLoading: boolean = false;
  @State private statusMessage: string = '';
  @State private downloadingPath: string = '';
  @State private downloadProgressText: string = '';
  @State private textToSend: string = '';
  @State private isSendingText: boolean = false;
  @State private isPickingFiles: boolean = false;
  @State private isUploadingFiles: boolean = false;
  @State private uploadProgressText: string = '';
  @State private activeUploadTaskId: number = 0;
  @State private recentResults: string[] = [];

  private sessionId: string = StringUtil.generateUUID();
  private clipboardSeq: number = 1;
  private uploadCancelled: boolean = false;
  private isAlive: boolean = true;
  private browseGeneration: number = 0;
  private textDraftRevision: number = 0;

  aboutToAppear(): void {
    this.isAlive = true;
    this.loadRoots().catch(() => {});
  }

  aboutToDisappear(): void {
    this.isAlive = false;
    this.browseGeneration++;
    this.uploadCancelled = true;
    if (this.activeUploadTaskId > 0) {
      HostCompanionService.cancelTransferUpload(this.activeUploadTaskId);
      this.activeUploadTaskId = 0;
    }
    this.onDismiss();
  }

  private pushResult(msg: string): void {
    const next: string[] = [msg];
    const limit = Math.min(this.recentResults.length, 7);
    for (let i = 0; i < limit; i++) {
      next.push(this.recentResults[i]);
    }
    this.recentResults = next;
  }

  private async loadRoots(): Promise<void> {
    if (!this.host) {
      this.statusMessage = '当前会话缺少有效主机地址';
      return;
    }
    const gen = ++this.browseGeneration;
    this.isLoading = true;
    this.statusMessage = '正在获取电脑目录...';
    try {
      const list = await HostCompanionService.listTransferRoots(this.host, this.companionPort, this.serverCert);
      if (!this.isAlive || gen !== this.browseGeneration) {
        return;
      }
      this.roots = list;
      if (list.length > 0) {
        await this.openDirectory(list[0].path);
      } else {
        this.statusMessage = '未获取到电脑共享目录，请确认主机已配对并在线';
      }
    } catch (err) {
      if (!this.isAlive || gen !== this.browseGeneration) {
        return;
      }
      this.statusMessage = `获取目录失败: ${(err as Error).message}`;
    } finally {
      if (gen === this.browseGeneration) {
        this.isLoading = false;
      }
    }
  }

  private async openDirectory(remotePath: string): Promise<void> {
    if (!this.host || !remotePath) return;
    const gen = ++this.browseGeneration;
    this.isLoading = true;
    this.statusMessage = '';
    try {
      const res = await HostCompanionService.listTransferDirectory(
        this.host,
        this.companionPort,
        remotePath,
        this.serverCert
      );
      if (!this.isAlive || gen !== this.browseGeneration) {
        return;
      }
      if (!res) {
        this.statusMessage = '读取目录失败';
        ToastQueue.show({ message: this.statusMessage, duration: 2200 });
        return;
      }
      if (res.error) {
        this.statusMessage = `无法打开目录: ${res.error}`;
        ToastQueue.show({ message: this.statusMessage, duration: 2400 });
        return;
      }
      this.currentPath = res.path;
      this.parentPath = res.parent || '';
      this.entries = res.entries;
      if (res.entries.length === 0) {
        this.statusMessage = '当前文件夹为空';
      }
    } catch (err) {
      if (!this.isAlive || gen !== this.browseGeneration) {
        return;
      }
      this.statusMessage = `读取目录异常: ${(err as Error).message}`;
      ToastQueue.show({ message: this.statusMessage, duration: 2400 });
    } finally {
      if (gen === this.browseGeneration) {
        this.isLoading = false;
      }
    }
  }

  private async downloadFile(entry: TransferFileEntry): Promise<void> {
    if (this.downloadingPath || !this.host) return;
    this.downloadingPath = entry.path;
    this.downloadProgressText = `正在下载 ${entry.name}...`;
    try {
      const ctx = this.getUIContext().getHostContext() as common.UIAbilityContext;
      const downloadDir = `${ctx.filesDir}/downloads`;
      try {
        fileIo.mkdirSync(downloadDir, true);
      } catch (_e) {
        // already exists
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
            this.downloadProgressText = `下载中 ${entry.name} (${pct}%)`;
          } else {
            this.downloadProgressText = `下载中 ${entry.name} (${formatBytes(received)})`;
          }
        }
      );
      if (result.ok) {
        const finalDest = result.destPath || destPath;
        const savedName = finalDest.substring(finalDest.lastIndexOf('/') + 1);
        const sizeStr = formatBytes(result.bytesWritten ?? entry.size);
        ToastQueue.show({ message: `已下载 ${savedName} (${sizeStr})`, duration: 2200 });
        this.pushResult(`已下载: ${savedName} (${sizeStr})`);
      } else {
        ToastQueue.show({ message: `下载失败: ${result.error || '未知错误'}`, duration: 2400 });
        this.pushResult(`下载失败: ${entry.name} (${result.error || '错误'})`);
      }
    } catch (err) {
      const msg = (err as Error).message || '下载异常';
      ToastQueue.show({ message: `下载失败: ${msg}`, duration: 2400 });
      this.pushResult(`下载失败: ${entry.name}`);
    } finally {
      this.downloadingPath = '';
      this.downloadProgressText = '';
    }
  }

  private async sendText(): Promise<void> {
    const content = this.textToSend.trim();
    if (!content || this.isSendingText || !this.host) return;
    const sendRev = this.textDraftRevision;
    this.isSendingText = true;
    try {
      const privacyFilter = await PreferencesUtil.get<boolean>(SettingsKeys.CLIPBOARD_PRIVACY_FILTER, true);
      if (!this.isAlive) {
        return;
      }
      if (privacyFilter && isSensitiveClipboardText(content)) {
        ToastQueue.show({ message: '已拦截疑似敏感密钥/令牌内容（可在设置中关闭剪贴板隐私过滤）', duration: 2400 });
        return;
      }
      const res = await HostCompanionService.syncClipboard(
        this.host,
        this.companionPort,
        this.sessionId,
        this.clipboardSeq++,
        content,
        this.serverCert
      );
      if (!this.isAlive) {
        return;
      }
      if (res && res.applied === true) {
        ToastQueue.show({ message: '文本已发送到主机剪贴板', duration: 1800 });
        this.pushResult(`已发送文本: ${content.substring(0, 24)}`);
        if (this.textDraftRevision === sendRev) {
          this.textToSend = '';
        }
      } else {
        ToastQueue.show({ message: '主机未接受剪贴板同步', duration: 2000 });
      }
    } catch (err) {
      if (this.isAlive) {
        ToastQueue.show({ message: `发送失败: ${(err as Error).message}`, duration: 2200 });
      }
    } finally {
      this.isSendingText = false;
    }
  }

  private async pickFilesToSend(): Promise<void> {
    if (this.isPickingFiles || this.isUploadingFiles) return;
    if (!this.host) {
      ToastQueue.show({ message: '当前会话缺少有效主机地址', duration: 2000 });
      return;
    }
    this.isPickingFiles = true;
    try {
      const ctx = this.getUIContext().getHostContext() as common.UIAbilityContext;
      const docPicker = new picker.DocumentViewPicker(ctx);
      const uris: string[] = await docPicker.select({ maxSelectNumber: 5 });
      if (!this.isAlive || !uris || uris.length === 0) return;

      this.isUploadingFiles = true;
      this.uploadCancelled = false;
      let succeeded = 0;
      let failed = 0;
      for (let i = 0; i < uris.length; i++) {
        if (this.uploadCancelled) {
          break;
        }
        const uri = uris[i];
        const name = extractNameFromUri(uri);
        const taskId = ((Date.now() + i) & 0x7fffffff) || 1;
        this.activeUploadTaskId = taskId;
        this.uploadProgressText = `正在上传 ${name} (${i + 1}/${uris.length})...`;
        const res = await HostCompanionService.uploadTransferFile(
          this.host,
          this.companionPort,
          uri,
          name,
          this.serverCert,
          (sent: number, total: number) => {
            if (total > 0) {
              const pct = Math.min(100, Math.round((sent / total) * 100));
              this.uploadProgressText = `上传中 ${name} (${pct}%)`;
            } else {
              this.uploadProgressText = `上传中 ${name} (${formatBytes(sent)})`;
            }
          },
          this.tunnelFilePort,
          taskId,
          ctx.cacheDir
        );
        this.activeUploadTaskId = 0;
        if (res.ok) {
          succeeded++;
          const sizeStr = formatBytes(res.size ?? 0);
          this.pushResult(`已上传: ${res.fileName || name} (${sizeStr})`);
        } else if (this.uploadCancelled) {
          this.pushResult(`已取消上传: ${name}`);
          break;
        } else {
          failed++;
          const errText = res.error || '未知错误';
          this.pushResult(`上传失败: ${name} (${errText})`);
          ToastQueue.show({ message: `上传失败: ${name} - ${errText}`, duration: 2600 });
        }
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
      ToastQueue.show({ message: `选择或上传文件失败: ${(err as Error).message}`, duration: 2200 });
    } finally {
      this.isPickingFiles = false;
      this.isUploadingFiles = false;
      this.activeUploadTaskId = 0;
      this.uploadProgressText = '';
    }
  }

  build() {
    Column({ space: 10 }) {
      Row() {
        Column({ space: 2 }) {
          Text('文件传输')
            .fontSize(17)
            .fontWeight(FontWeight.Bold)
            .fontColor('#FFFFFF')
          Text(`${this.computerName} · 不断开串流`)
            .fontSize(11.5)
            .fontColor('#96A7BF')
        }
        .alignItems(HorizontalAlign.Start)
        .layoutWeight(1)

        Button('关闭')
          .height(30)
          .fontSize(12)
          .fontColor('#B1BDD1')
          .backgroundColor('#222C3E')
          .borderRadius(8)
          .padding({ left: 10, right: 10 })
          .onClick(() => {
            this.controller.close();
          })
      }
      .width('100%')

      // 切换 Tab：从电脑下载 / 上传与文本
      Row({ space: 6 }) {
        Button('从电脑下载')
          .layoutWeight(1)
          .height(34)
          .fontSize(13)
          .fontColor(this.activeMode === 'download' ? '#FFFFFF' : '#B1BDD1')
          .backgroundColor(this.activeMode === 'download' ? '#3261E7' : '#222C3E')
          .borderRadius(9)
          .onClick(() => {
            this.activeMode = 'download';
          })
        Button('上传 / 发文本')
          .layoutWeight(1)
          .height(34)
          .fontSize(13)
          .fontColor(this.activeMode === 'upload' ? '#FFFFFF' : '#B1BDD1')
          .backgroundColor(this.activeMode === 'upload' ? '#3261E7' : '#222C3E')
          .borderRadius(9)
          .onClick(() => {
            this.activeMode = 'upload';
          })
      }
      .width('100%')

      if (this.activeMode === 'download') {
        // 根目录快捷标签
        if (this.roots.length > 0) {
          Scroll() {
            Row({ space: 6 }) {
              ForEach(this.roots, (root: TransferRootEntry) => {
                Text(root.label)
                  .fontSize(11.5)
                  .fontColor(this.currentPath === root.path ? '#FFFFFF' : '#94B7FF')
                  .padding({ left: 10, right: 10, top: 5, bottom: 5 })
                  .borderRadius(8)
                  .backgroundColor(this.currentPath === root.path ? '#3261E7' : '#20365A')
                  .onClick(() => {
                    this.openDirectory(root.path).catch(() => {});
                  })
              }, (root: TransferRootEntry) => root.path)
            }
          }
          .scrollable(ScrollDirection.Horizontal)
          .scrollBar(BarState.Off)
          .width('100%')
        }

        // 面包屑 + 返回上级 + 刷新
        Row({ space: 6 }) {
          if (this.parentPath) {
            Button('‹ 上级')
              .height(28)
              .fontSize(11.5)
              .fontColor('#F0F4FF')
              .backgroundColor('#222C3E')
              .borderRadius(7)
              .padding({ left: 8, right: 8 })
              .onClick(() => {
                this.openDirectory(this.parentPath).catch(() => {});
              })
          }
          Text(this.currentPath || '选择电脑目录')
            .fontSize(11.5)
            .fontColor('#B1BDD1')
            .maxLines(1)
            .textOverflow({ overflow: TextOverflow.Ellipsis })
            .layoutWeight(1)
          Button('刷新')
            .height(28)
            .fontSize(11.5)
            .fontColor('#94B7FF')
            .backgroundColor('#20365A')
            .borderRadius(7)
            .padding({ left: 8, right: 8 })
            .onClick(() => {
              if (this.currentPath) {
                this.openDirectory(this.currentPath).catch(() => {});
              } else {
                this.loadRoots().catch(() => {});
              }
            })
        }
        .width('100%')

        if (this.downloadProgressText) {
          Text(this.downloadProgressText)
            .fontSize(12)
            .fontColor('#63DFB6')
            .width('100%')
        }

        // 目录/文件列表
        Scroll() {
          Column({ space: 6 }) {
            if (this.isLoading) {
              Row({ space: 8 }) {
                LoadingProgress().width(18).height(18).color('#94B7FF')
                Text('加载中...').fontSize(12.5).fontColor('#B1BDD1')
              }
              .width('100%')
              .justifyContent(FlexAlign.Center)
              .padding(16)
            } else if (this.entries.length === 0) {
              Text(this.statusMessage || '暂无文件')
                .fontSize(12.5)
                .fontColor('#96A7BF')
                .width('100%')
                .textAlign(TextAlign.Center)
                .padding(16)
            } else {
              ForEach(this.entries, (entry: TransferFileEntry) => {
                Row({ space: 8 }) {
                  Text(entry.isDir ? '📁' : '📄')
                    .fontSize(15)
                  Column({ space: 2 }) {
                    Text(entry.name)
                      .fontSize(13)
                      .fontColor('#F0F4FF')
                      .maxLines(1)
                      .textOverflow({ overflow: TextOverflow.Ellipsis })
                    Text(entry.isDir ? '文件夹' : formatBytes(entry.size))
                      .fontSize(11)
                      .fontColor('#96A7BF')
                  }
                  .alignItems(HorizontalAlign.Start)
                  .layoutWeight(1)

                  Text(entry.isDir ? '打开 ›' : (this.downloadingPath === entry.path ? '下载中' : '下载'))
                    .fontSize(11.5)
                    .fontColor(entry.isDir ? '#94B7FF' : '#63DFB6')
                    .padding({ left: 8, right: 8, top: 4, bottom: 4 })
                    .borderRadius(7)
                    .backgroundColor(entry.isDir ? '#20365A' : '#13392F')
                }
                .width('100%')
                .padding({ left: 10, right: 10, top: 8, bottom: 8 })
                .borderRadius(10)
                .backgroundColor('#222C3E')
                .border({ width: 1, color: '#2C374B' })
                .onClick(() => {
                  if (entry.isDir) {
                    this.openDirectory(entry.path).catch(() => {});
                  } else {
                    this.downloadFile(entry).catch(() => {});
                  }
                })
              }, (entry: TransferFileEntry) => entry.path)
            }
          }
          .width('100%')
        }
        .constraintSize({ maxHeight: 300 })
        .scrollBar(BarState.Off)
      } else {
        // 上传文件 & 发送文本到电脑剪贴板
        Column({ space: 10 }) {
          TextArea({ placeholder: '输入要发送到电脑剪贴板的文本或链接...', text: this.textToSend })
            .width('100%')
            .height(80)
            .fontSize(13)
            .fontColor('#F0F4FF')
            .placeholderColor('#96A7BF')
            .backgroundColor('#222C3E')
            .border({ width: 1, color: '#2C374B' })
            .borderRadius(10)
            .padding(10)
            .onChange((val: string) => {
              this.textToSend = val;
              this.textDraftRevision++;
            })

          if (this.uploadProgressText) {
            Row({ space: 8 }) {
              Text(this.uploadProgressText)
                .fontSize(12)
                .fontColor('#63DFB6')
                .layoutWeight(1)
              if (this.isUploadingFiles && this.activeUploadTaskId > 0) {
                Button('取消')
                  .height(26)
                  .fontSize(11)
                  .fontColor('#FF949A')
                  .backgroundColor('#47212C')
                  .borderRadius(7)
                  .padding({ left: 8, right: 8 })
                  .onClick(() => {
                    this.uploadCancelled = true;
                    HostCompanionService.cancelTransferUpload(this.activeUploadTaskId);
                  })
              }
            }
            .width('100%')
          }

          Row({ space: 8 }) {
            Button(this.isSendingText ? '发送中...' : '发送文本到电脑')
              .layoutWeight(1)
              .height(38)
              .fontSize(13)
              .fontColor('#FFFFFF')
              .backgroundColor('#3261E7')
              .borderRadius(9)
              .enabled(this.textToSend.trim().length > 0 && !this.isSendingText)
              .onClick(() => {
                this.sendText().catch(() => {});
              })
            Button(this.isUploadingFiles ? '上传中...' : '选择文件上传')
              .layoutWeight(1)
              .height(38)
              .fontSize(13)
              .fontColor('#FFFFFF')
              .backgroundColor('#138A68')
              .borderRadius(9)
              .enabled(!this.isPickingFiles && !this.isUploadingFiles && this.host.length > 0)
              .onClick(() => {
                this.pickFilesToSend().catch(() => {});
              })
          }
          .width('100%')
        }
        .width('100%')
      }

      if (this.recentResults.length > 0) {
        Column({ space: 4 }) {
          Text('最近记录')
            .fontSize(11.5)
            .fontColor('#96A7BF')
            .width('100%')
          ForEach(this.recentResults, (line: string, idx: number) => {
            Text(`• ${line}`)
              .fontSize(11)
              .fontColor('#B1BDD1')
              .maxLines(1)
              .textOverflow({ overflow: TextOverflow.Ellipsis })
              .width('100%')
          }, (line: string, idx: number) => `${idx}_${line}`)
        }
        .width('100%')
        .padding(8)
        .borderRadius(9)
        .backgroundColor('#141A27')
      }
    }
    .padding(18)
    .width('92%')
    .constraintSize({ maxWidth: 460 })
    .borderRadius(20)
    .backgroundColor('#F5181F2E')
    .backdropBlur(30)
    .border({ width: 1, color: '#2C374B' })
  }
}
