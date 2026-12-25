import { common, ConfigurationConstant } from '@kit.AbilityKit';
import { KeyMappingsLoadResult, KeyOption, KeyPair, loadKeyMappingsResult, saveKeyMappings } from '../service/KeyMappings';
import { keyboardCatalog } from '../service/KeyMappingCatalog';

const RESERVED_SYSTEM_KEYS = new Set<number>([
  0x10, 0xa0, 0xa1, // Shift / LShift / RShift
  0x11, 0xa2, 0xa3, // Ctrl / LCtrl / RCtrl
  0x12, 0xa4, 0xa5, // Alt / LAlt / RAlt
  0x1b,             // Esc (Menu key)
  0x2c,             // PrintScreen
  0x5b, 0x5c,       // LWin / RWin
]);

@Component
struct KeyMappingPage {
  @State private rows: KeyPair[] = [];
  @State private editing: boolean = false;
  @State private original: number = 0;
  @State private source: number = 0;
  @State private target: number = 0;
  @State private picker: number = 0;
  @State private query: string = '';
  @State private error: string = '';
  @State private busy: boolean = false;
  @State private loadFailed: boolean = false;
  @State private loadErrorMessage: string = '';
  @State private isDarkMode: boolean = false;

  aboutToAppear(): void {
    try {
      const ctx = this.getUIContext().getHostContext() as common.UIAbilityContext;
      this.isDarkMode = ctx?.config?.colorMode === ConfigurationConstant.ColorMode.COLOR_MODE_DARK;
    } catch (_e) {
      this.isDarkMode = false;
    }
    this.reloadMappings();
  }

  private async reloadMappings(): Promise<void> {
    this.busy = true;
    this.error = '';
    try {
      const result: KeyMappingsLoadResult = await loadKeyMappingsResult();
      if (result.status === 'ok' || result.status === 'empty') {
        this.rows = result.rows;
        this.loadFailed = false;
        this.loadErrorMessage = '';
      } else if (result.status === 'io_error') {
        this.rows = [];
        this.loadFailed = true;
        this.loadErrorMessage = `读取键位映射失败：${result.errorMessage || '存储访问异常'}。为避免覆盖原配置，已禁止保存，请重试。`;
      } else {
        this.rows = [];
        this.loadFailed = true;
        this.loadErrorMessage = result.backupSaved
          ? '键位映射配置已损坏，已保留原始备份。为避免覆盖原配置，当前已禁止保存，请重试。'
          : '键位映射配置已损坏，且原始备份保存失败。为避免丢失原数据，当前已禁止保存，请重试。';
      }
    } catch (err) {
      this.rows = [];
      this.loadFailed = true;
      this.loadErrorMessage = `读取映射失败: ${(err as Error)?.message ?? err}。已禁止保存，请重试。`;
    } finally {
      this.busy = false;
    }
  }

  private cBg(): string { return this.isDarkMode ? '#0E1420' : '#F5F7FB'; }
  private cPaper(): string { return this.isDarkMode ? '#181F2E' : '#FFFFFF'; }
  private cSoft(): string { return this.isDarkMode ? '#222C3E' : '#F1F4F9'; }
  private cText(): string { return this.isDarkMode ? '#F0F4FF' : '#182238'; }
  private cSub(): string { return this.isDarkMode ? '#B1BDD1' : '#5D6C82'; }
  private cMute(): string { return this.isDarkMode ? '#96A7BF' : '#718096'; }
  private cLine(): string { return this.isDarkMode ? '#2C374B' : '#E5EAF1'; }
  private cBlue(): string { return this.isDarkMode ? '#94B7FF' : '#315FDF'; }
  private cTint(): string { return this.isDarkMode ? '#20365A' : '#EDF3FF'; }
  private cRed(): string { return this.isDarkMode ? '#FF949A' : '#C7424B'; }
  private cRose(): string { return this.isDarkMode ? '#47212C' : '#FFF0EF'; }

  private label(code: number): string {
    return keyboardCatalog.find((key: KeyOption) => key.code === code)?.label ?? '选择按键';
  }

  private start(from: number, to: number): void {
    if (this.loadFailed) {
      this.error = '当前配置未成功加载，请先重试加载后再编辑';
      return;
    }
    this.original = from;
    this.source = from;
    this.target = to;
    this.picker = 0;
    this.error = '';
    this.editing = true;
  }

  private openPicker(which: number): void {
    this.query = '';
    this.picker = which;
  }

  private select(code: number): void {
    if (this.picker === 1) this.source = code;
    else this.target = code;
    this.picker = 0;
  }

  private async persist(rows: KeyPair[]): Promise<void> {
    if (this.loadFailed) {
      this.error = '当前配置未成功加载，已禁止覆盖保存，请先重试加载';
      return;
    }
    this.busy = true;
    try {
      await saveKeyMappings(rows);
      this.rows = rows;
      this.editing = false;
    } catch (error) {
      this.error = '无法保存映射';
    } finally {
      this.busy = false;
    }
  }

  private async save(): Promise<void> {
    if (this.loadFailed) {
      this.error = '当前配置未成功加载，已禁止覆盖保存，请先重试加载';
      return;
    }
    if (this.source === 0 || this.target === 0 || this.source === this.target) {
      this.error = '请选择两个不同的按键';
      return;
    }
    const rows = this.rows.filter((row: KeyPair) => row.from !== this.original);
    if (rows.some((row: KeyPair) => row.from === this.source)) {
      this.error = '这个本地按键已有映射，请编辑对应项';
      try {
        await this.getUIContext().getPromptAction().showDialog({
          title: '按键重复绑定',
          message: `本地按键「${this.label(this.source)}」已存在映射规则，请先编辑或删除原规则。`,
          buttons: [{ text: '知道了', color: '#315FDF' }]
        });
      } catch (_dlgErr) {
        // ignore dialog error
      }
      return;
    }

    const warnings: string[] = [];
    if (RESERVED_SYSTEM_KEYS.has(this.source)) {
      warnings.push(`「${this.label(this.source)}」属于系统/串流常用保留键，重映射可能影响菜单呼出或组合快捷键使用。`);
    }
    if (rows.some((row: KeyPair) => row.from === this.target || row.to === this.source)) {
      warnings.push(`当前规则与已有映射存在链式或交叉关联（单次按键不会二次转发）。`);
    }
    if (warnings.length > 0) {
      try {
        const res = await this.getUIContext().getPromptAction().showDialog({
          title: '按键冲突提示',
          message: warnings.join('\n') + '\n\n确定仍要保存这条映射吗？',
          buttons: [
            { text: '取消', color: '#666666' },
            { text: '仍然保存', color: '#315FDF' }
          ]
        });
        if (res.index !== 1) {
          return;
        }
      } catch (_dlgErr) {
        return;
      }
    }

    rows.push(new KeyPair(this.source, this.target));
    await this.persist(rows);
  }

  build() {
    NavDestination() {
      Column({ space: 14 }) {
        if (this.picker !== 0) {
          Row({ space: 12 }) {
            Text(this.picker === 1 ? '选择本地按键' : '选择远端按键')
              .fontSize(18)
              .fontWeight(FontWeight.Bold)
              .fontColor(this.cText())
              .layoutWeight(1)
            Button('返回')
              .height(34)
              .fontSize(13)
              .borderRadius(9)
              .backgroundColor(this.cSoft())
              .fontColor(this.cText())
              .onClick(() => { this.picker = 0; })
          }.width('100%')

          TextInput({ text: this.query, placeholder: '搜索按键，如 A、F24 或 Numpad' })
            .height(44)
            .fontSize(14)
            .fontColor(this.cText())
            .placeholderColor(this.cMute())
            .backgroundColor(this.cPaper())
            .borderRadius(10)
            .border({ width: 1, color: this.cLine() })
            .onChange((value: string) => { this.query = value; })

          List({ space: 8 }) {
            ForEach(keyboardCatalog.filter((key: KeyOption) =>
              key.label.toLowerCase().includes(this.query.trim().toLowerCase())), (key: KeyOption) => {
              ListItem() {
                Button(key.label)
                  .width('100%')
                  .height(42)
                  .fontSize(14)
                  .fontWeight(FontWeight.Medium)
                  .fontColor(this.cText())
                  .backgroundColor(this.cPaper())
                  .borderRadius(12)
                  .border({ width: 1, color: this.cLine() })
                  .onClick(() => { this.select(key.code); })
              }
            }, (key: KeyOption) => key.code.toString())
          }.layoutWeight(1).width('100%')
        } else if (this.editing) {
          Column({ space: 14 }) {
            Text(this.original === 0 ? '新增映射' : '编辑映射')
              .fontSize(18)
              .fontWeight(FontWeight.Bold)
              .fontColor(this.cText())
              .width('100%')

            Column({ space: 6 }) {
              Text('本地按键').fontSize(13).fontWeight(FontWeight.Medium).fontColor(this.cSub())
              Button(this.label(this.source))
                .width('100%')
                .height(44)
                .fontSize(14)
                .fontWeight(FontWeight.Medium)
                .fontColor(this.source === 0 ? this.cMute() : this.cBlue())
                .backgroundColor(this.source === 0 ? this.cSoft() : this.cTint())
                .borderRadius(10)
                .border({ width: 1, color: this.cLine() })
                .onClick(() => { this.openPicker(1); })
            }.alignItems(HorizontalAlign.Start).width('100%')

            Column({ space: 6 }) {
              Text('远端按键').fontSize(13).fontWeight(FontWeight.Medium).fontColor(this.cSub())
              Button(this.label(this.target))
                .width('100%')
                .height(44)
                .fontSize(14)
                .fontWeight(FontWeight.Medium)
                .fontColor(this.target === 0 ? this.cMute() : this.cBlue())
                .backgroundColor(this.target === 0 ? this.cSoft() : this.cTint())
                .borderRadius(10)
                .border({ width: 1, color: this.cLine() })
                .onClick(() => { this.openPicker(2); })
            }.alignItems(HorizontalAlign.Start).width('100%')

            if (this.error !== '') {
              Text(this.error)
                .fontSize(12.5)
                .fontColor(this.cRed())
                .width('100%')
                .padding(10)
                .borderRadius(9)
                .backgroundColor(this.cRose())
            }

            Row({ space: 10 }) {
              if (this.original !== 0) {
                Button('删除')
                  .height(42)
                  .fontSize(14)
                  .borderRadius(10)
                  .backgroundColor(this.cRose())
                  .fontColor(this.cRed())
                  .enabled(!this.busy && !this.loadFailed)
                  .onClick(() => {
                    this.persist(this.rows.filter((row: KeyPair) => row.from !== this.original));
                  })
              }
              Button('取消')
                .layoutWeight(1)
                .height(42)
                .fontSize(14)
                .borderRadius(10)
                .backgroundColor(this.cSoft())
                .fontColor(this.cSub())
                .enabled(!this.busy)
                .onClick(() => { this.editing = false; })
              Button('保存')
                .layoutWeight(1)
                .height(42)
                .fontSize(14)
                .fontWeight(FontWeight.Medium)
                .borderRadius(10)
                .backgroundColor('#3261E7')
                .fontColor('#FFFFFF')
                .enabled(!this.busy && !this.loadFailed)
                .onClick(() => { this.save(); })
            }.width('100%')
          }
          .width('100%')
          .padding(18)
          .backgroundColor(this.cPaper())
          .borderRadius(16)
          .border({ width: 1, color: this.cLine() })
        } else {
          Text('左边是本地按键，右边是发送到远端的按键。重新连接串流后生效。')
            .fontSize(13)
            .fontColor(this.cSub())
            .lineHeight(20)

          if (this.loadFailed) {
            Column({ space: 10 }) {
              Text('配置加载异常')
                .fontSize(14.5)
                .fontWeight(FontWeight.Medium)
                .fontColor(this.cRed())
              Text(this.loadErrorMessage)
                .fontSize(12.5)
                .fontColor(this.cRed())
                .lineHeight(18)
                .width('100%')
              Button('重试加载')
                .height(38)
                .fontSize(13.5)
                .fontWeight(FontWeight.Medium)
                .borderRadius(10)
                .backgroundColor(this.cPaper())
                .fontColor(this.cRed())
                .border({ width: 1, color: this.cRed() })
                .enabled(!this.busy)
                .onClick(() => { this.reloadMappings(); })
            }
            .width('100%')
            .padding(16)
            .backgroundColor(this.cRose())
            .borderRadius(14)
            .border({ width: 1, color: this.cRed() })
            .alignItems(HorizontalAlign.Start)
          } else if (!this.busy && this.rows.length === 0) {
            Column({ space: 6 }) {
              Text('还没有按键映射')
                .fontSize(14.5)
                .fontWeight(FontWeight.Medium)
                .fontColor(this.cText())
              Text('点击下方「新增映射」将本地按键重映射为远端按键')
                .fontSize(12.5)
                .fontColor(this.cMute())
            }
            .width('100%')
            .padding(24)
            .backgroundColor(this.cPaper())
            .borderRadius(16)
            .border({ width: 1, color: this.cLine() })
            .alignItems(HorizontalAlign.Center)
          }

          List({ space: 10 }) {
            ForEach(this.rows, (row: KeyPair) => {
              ListItem() {
                Row({ space: 10 }) {
                  Text(this.label(row.from))
                    .fontSize(13.5)
                    .fontWeight(FontWeight.Bold)
                    .fontColor(this.cText())
                    .padding({ left: 10, right: 10, top: 5, bottom: 5 })
                    .borderRadius(8)
                    .backgroundColor(this.cSoft())
                  Text('→')
                    .fontSize(14)
                    .fontColor(this.cMute())
                  Text(this.label(row.to))
                    .fontSize(13.5)
                    .fontWeight(FontWeight.Bold)
                    .fontColor(this.cBlue())
                    .padding({ left: 10, right: 10, top: 5, bottom: 5 })
                    .borderRadius(8)
                    .backgroundColor(this.cTint())
                  Blank()
                  Text('编辑')
                    .fontSize(12.5)
                    .fontColor(this.cMute())
                }
                .width('100%')
                .padding({ left: 14, right: 14, top: 12, bottom: 12 })
                .backgroundColor(this.cPaper())
                .borderRadius(14)
                .border({ width: 1, color: this.cLine() })
                .onClick(() => { this.start(row.from, row.to); })
              }
            }, (row: KeyPair) => row.from.toString() + ':' + row.to.toString())
          }.layoutWeight(1).width('100%')

          Button('新增映射')
            .enabled(!this.busy && !this.loadFailed)
            .width('100%')
            .height(46)
            .fontSize(15)
            .fontWeight(FontWeight.Medium)
            .borderRadius(13)
            .backgroundColor('#3261E7')
            .fontColor('#FFFFFF')
            .onClick(() => { this.start(0, 0); })
        }
      }
      .alignItems(HorizontalAlign.Start)
      .padding(16)
      .height('100%')
      .width('100%')
      .backgroundColor(this.cBg())
    }.title('键盘按键映射')
    .onBackPressed((): boolean => {
      if (this.picker !== 0) { this.picker = 0; return true; }
      if (this.editing && !this.busy) { this.editing = false; return true; }
      return this.busy;
    })
  }
}

@Builder
export function KeyMappingPageBuilder() { KeyMappingPage() }
