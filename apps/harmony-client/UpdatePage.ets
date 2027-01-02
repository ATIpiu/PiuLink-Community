import { bundleManager, common, ConfigurationConstant } from '@kit.AbilityKit';
import { fileIo as fs, fileUri, picker } from '@kit.CoreFileKit';
import statvfs from '@ohos.file.statvfs';
import { checkRelease, HapRelease, HapResult, prepareRelease, mib } from '../service/ReleaseUpdate';

@Component
struct UpdatePage {
  @State private installed: string = '';
  @State private offer?: HapRelease = undefined;
  @State private verified?: HapResult = undefined;
  @State private busy: boolean = false;
  @State private status: string = '';
  @State private isDarkMode: boolean = false;
  private ctx(): common.UIAbilityContext { return this.getUIContext().getHostContext() as common.UIAbilityContext; }

  aboutToAppear(): void {
    try {
      this.isDarkMode = this.ctx()?.config?.colorMode === ConfigurationConstant.ColorMode.COLOR_MODE_DARK;
    } catch (_e) {
      this.isDarkMode = false;
    }
    this.installed = bundleManager.getBundleInfoForSelfSync(bundleManager.BundleFlag.GET_BUNDLE_INFO_DEFAULT).versionName;
    this.check();
  }

  private cBg(): string { return this.isDarkMode ? '#0E1420' : '#F5F7FB'; }
  private cPaper(): string { return this.isDarkMode ? '#181F2E' : '#FFFFFF'; }
  private cSoft(): string { return this.isDarkMode ? '#222C3E' : '#F1F4F9'; }
  private cText(): string { return this.isDarkMode ? '#F0F4FF' : '#182238'; }
  private cSub(): string { return this.isDarkMode ? '#B1BDD1' : '#5D6C82'; }
  private cLine(): string { return this.isDarkMode ? '#2C374B' : '#E5EAF1'; }
  private cBlue(): string { return this.isDarkMode ? '#94B7FF' : '#3261E7'; }
  private cTint(): string { return this.isDarkMode ? '#20365A' : '#EDF3FF'; }
  private cLive(): string { return this.isDarkMode ? '#63DFB6' : '#087F60'; }
  private cMint(): string { return this.isDarkMode ? '#13392F' : '#E2F6ED'; }

  private async check(): Promise<void> {
    if (this.busy) return;
    this.busy = true;
    this.status = '正在检查更新';
    try {
      this.offer = await checkRelease(this.installed);
      this.status = this.offer ? '发现新版本 ' + this.offer.version : '当前已是最新版本';
    } catch (e) { this.status = '检查失败，' + (e as Error).message; }
    finally { this.busy = false; }
  }

  private async download(selectOld: boolean): Promise<void> {
    const r = this.offer;
    if (this.busy || !r) return;
    this.busy = true;
    try {
      let old = '';
      if (selectOld) {
        const files = await new picker.DocumentViewPicker(this.ctx()).select({ maxSelectNumber: 1 });
        if (!files.length) return;
        old = files[0];
      }
      this.status = '正在检查可复用的 HAP 内容';
      this.verified = await prepareRelease(r, this.ctx().cacheDir, this.installed, this.ctx().bundleCodeDir,
        old, (message: string) => { this.status = message; });
      this.status = '已通过校验。下载 ' + mib(this.verified.downloaded) + ' MiB，复用 ' + mib(this.verified.reused) + ' MiB';
    } catch (e) { this.status = '未完成下载，' + (e as Error).message; }
    finally { this.busy = false; }
  }

  private async save(): Promise<void> {
    const result = this.verified;
    const release = this.offer;
    if (!result || !release || this.busy) return;
    this.busy = true;
    try {
      if (!fs.accessSync(result.path)) {
        this.verified = undefined;
        this.status = '临时 HAP 缓存已失效，请重新下载更新。';
        return;
      }
      const srcStat = fs.statSync(result.path);
      if (srcStat.size <= 0) {
        this.verified = undefined;
        this.status = '临时 HAP 文件为空或已损坏，请重新下载更新。';
        return;
      }
      const paths = await new picker.DocumentViewPicker(this.ctx()).save({ newFileNames: [release.name] });
      if (!paths.length) return;
      const targetUri = paths[0];
      let targetPath = '';
      let targetDir = '';
      try {
        targetPath = new fileUri.FileUri(targetUri).path;
        const slash = targetPath.lastIndexOf('/');
        if (slash > 0) {
          targetDir = targetPath.slice(0, slash);
        }
      } catch (_uriErr) {
        targetPath = '';
        targetDir = '';
      }
      try {
        const freeBytes: number = await statvfs.getFreeSize(targetDir || this.ctx().filesDir);
        if (freeBytes >= 0 && freeBytes < srcStat.size + 1024 * 1024) {
          this.status = '保存失败：目标存储空间不足（需要至少 ' + mib(srcStat.size) + ' MiB）。';
          return;
        }
      } catch (_spaceErr) {
        // ignore if statvfs is unavailable
      }
      const src = fs.openSync(result.path, fs.OpenMode.READ_ONLY);
      let copySucceeded = false;
      let targetOpened = false;
      let targetRemoved = false;
      try {
        const target = fs.openSync(targetUri, fs.OpenMode.READ_WRITE);
        targetOpened = true;
        try {
          await fs.copyFile(src.fd, target.fd);
          const dstStat = fs.statSync(target.fd);
          if (dstStat.size < srcStat.size) {
            throw new Error('目标文件写入不完整');
          }
          if (dstStat.size > srcStat.size) {
            fs.truncateSync(target.fd, srcStat.size);
          }
          fs.fsyncSync(target.fd);
          copySucceeded = true;
        } catch (copyErr) {
          if (!copySucceeded) {
            try { fs.truncateSync(target.fd, 0); } catch (_truncErr) {}
          }
          throw copyErr as Error;
        } finally {
          fs.closeSync(target);
        }
      } catch (openErr) {
        if (!copySucceeded && targetOpened) {
          try {
            fs.unlinkSync(targetPath || targetUri);
            targetRemoved = true;
          } catch (_unlinkErr) {
            if (targetPath && targetPath !== targetUri) {
              try {
                fs.unlinkSync(targetUri);
                targetRemoved = true;
              } catch (_unlinkUriErr) {}
            }
          }
        }
        const detail = (openErr as Error).message || '未知错误';
        if (targetRemoved) {
          this.status = '保存未完成（已清理不完整目标）：' + detail + '，可再次选择保存位置。';
        } else if (targetOpened) {
          this.status = '保存未完成（未能删除不完整目标文件，请手动清理）：' + detail + '，可再次选择保存位置。';
        } else {
          this.status = '保存未完成：' + detail + '，可再次选择保存位置。';
        }
        return;
      } finally {
        fs.closeSync(src);
      }
      this.status = 'HAP 已保存。请使用原签名工具覆盖安装以保留配对。';
    } catch (e) { this.status = '保存未完成：' + ((e as Error).message || '未知错误') + '，可再次选择保存位置。'; }
    finally { this.busy = false; }
  }

  build() {
    NavDestination() {
      Scroll() {
        Column({ space: 14 }) {
          Column({ space: 12 }) {
            Row({ space: 10 }) {
              Text('PiuLink')
                .fontSize(20)
                .fontWeight(FontWeight.Bold)
                .fontColor(this.cText())
              Text('v' + this.installed)
                .fontSize(12)
                .fontWeight(FontWeight.Medium)
                .fontColor(this.offer ? this.cBlue() : this.cLive())
                .padding({ left: 8, right: 8, top: 3, bottom: 3 })
                .borderRadius(7)
                .backgroundColor(this.offer ? this.cTint() : this.cMint())
            }
            .alignItems(VerticalAlign.Center)

            Row({ space: 10 }) {
              if (this.busy) {
                LoadingProgress().width(20).height(20).color('#3261E7')
              }
              Text(this.status)
                .fontSize(14.5)
                .fontColor(this.cSub())
                .layoutWeight(1)
            }
            .width('100%')
            .alignItems(VerticalAlign.Center)

            if (this.verified) {
              Button('保存 HAP')
                .width('100%')
                .height(44)
                .fontSize(14.5)
                .fontWeight(FontWeight.Medium)
                .borderRadius(12)
                .backgroundColor('#3261E7')
                .fontColor('#FFFFFF')
                .enabled(!this.busy)
                .onClick(() => { this.save(); })
            } else if (this.offer) {
              Text('完整包 ' + mib(this.offer.bytes) + ' MiB。可复用已安装的 HAP、下载缓存或手动选择的旧包。')
                .fontSize(12.5)
                .fontColor(this.cSub())
                .lineHeight(19)
              Button('下载更新')
                .width('100%')
                .height(44)
                .fontSize(14.5)
                .fontWeight(FontWeight.Medium)
                .borderRadius(12)
                .backgroundColor('#3261E7')
                .fontColor('#FFFFFF')
                .enabled(!this.busy)
                .onClick(() => { this.download(false); })
              Button('选择旧 HAP')
                .width('100%')
                .height(42)
                .fontSize(14)
                .fontWeight(FontWeight.Medium)
                .borderRadius(12)
                .backgroundColor(this.cSoft())
                .fontColor(this.cText())
                .border({ width: 1, color: this.cLine() })
                .enabled(!this.busy)
                .onClick(() => { this.download(true); })
            } else if (!this.busy) {
              Button('重新检查')
                .width('100%')
                .height(42)
                .fontSize(14)
                .fontWeight(FontWeight.Medium)
                .borderRadius(12)
                .backgroundColor(this.cTint())
                .fontColor(this.cBlue())
                .onClick(() => { this.check(); })
            }
          }
          .alignItems(HorizontalAlign.Start)
          .width('100%')
          .padding(18)
          .backgroundColor(this.cPaper())
          .borderRadius(16)
          .border({ width: 1, color: this.cLine() })
        }
        .alignItems(HorizontalAlign.Start)
        .padding(16)
        .width('100%')
      }
      .align(Alignment.TopStart)
      .width('100%')
      .height('100%')
      .backgroundColor(this.cBg())
    }.title('检查更新')
  }
}

@Builder
export function UpdatePageBuilder() { UpdatePage() }
