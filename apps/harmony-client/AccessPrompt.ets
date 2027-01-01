import { ComponentContent } from '@kit.ArkUI';
import { UI } from '../common/UI';
import { AppColors, AppSizes, AppSpacing } from '../common/Theme';

export class AccessDecision {
  once: boolean;
  password: string;
  remember: boolean;
  constructor(once: boolean, password: string, remember: boolean = false) {
    this.once = once;
    this.password = password;
    this.remember = remember;
  }
}

/** 一次性预填连接密码（由 AddPcPageV2 / PcListPageV2 传入，供 DeviceAccess.authorize 自动消费） */
let pendingAccessPassword: string = '';
let pendingAccessHostUuid: string = '';

export function setPendingAccessPassword(password: string, hostUuid?: string): void {
  const trimmed = (password || '').trim();
  pendingAccessPassword = trimmed;
  pendingAccessHostUuid = trimmed.length > 0 && hostUuid ? hostUuid.trim().toLowerCase() : '';
}

export function consumePendingAccessPassword(hostUuid?: string): string | null {
  if (!pendingAccessPassword) {
    return null;
  }
  const target = (hostUuid || '').trim().toLowerCase();
  if (pendingAccessHostUuid.length > 0 && target.length > 0 && pendingAccessHostUuid !== target) {
    return null;
  }
  const pwd = pendingAccessPassword;
  pendingAccessPassword = '';
  pendingAccessHostUuid = '';
  return pwd;
}

export function clearPendingAccessPassword(): void {
  pendingAccessPassword = '';
  pendingAccessHostUuid = '';
}

class PromptFields {
  password: string = '';
  remember: boolean = false;
  title: string;
  finish: (answer: AccessDecision | null) => void;
  constructor(title: string, finish: (answer: AccessDecision | null) => void) {
    this.title = title;
    this.finish = finish;
  }
}

@Builder
function AccessPromptView(fields: PromptFields) {
  Column({ space: 12 }) {
    Text(fields.title)
      .fontSize(AppSizes.FontTitle)
      .fontWeight(FontWeight.Bold)
      .fontColor(AppColors.TextPrimary)
      .width('100%')

    Text('输入连接密码可直接授权，或请电脑主人在被控电脑上点击允许。请勿按陌生客服要求远程操作。')
      .fontSize(AppSizes.FontCaption)
      .fontColor(AppColors.TextSecondary)
      .width('100%')

    TextInput({ placeholder: '对方的临时密码或固定密码（已信任的设备可不填）' })
      .type(InputType.Password)
      .showPasswordIcon(true)
      .maxLength(128)
      .height(44)
      .backgroundColor(AppColors.Background)
      .borderRadius(AppSizes.RadiusLarge)
      .border({ width: 1, color: AppColors.CardBorder })
      .fontColor(AppColors.TextPrimary)
      .caretColor(AppColors.Primary)
      .onChange((value: string) => {
        fields.password = value;
      })
      .onSubmit(() => {
        if (fields.password.trim().length > 0) {
          fields.finish(new AccessDecision(false, fields.password, fields.remember));
        } else {
          try {
            UI.get().getPromptAction().showToast({ message: '请输入连接密码' });
          } catch (_e) {}
        }
      })

    Row({ space: 8 }) {
      Checkbox({ name: 'rememberAccessPassword' })
        .select(fields.remember)
        .selectedColor(AppColors.Primary)
        .onChange((value: boolean) => {
          fields.remember = value;
        })
      Text('记住密码（本地保存，下次连接自动验证）')
        .fontSize(AppSizes.FontCaption)
        .fontColor(AppColors.TextSecondary)
        .layoutWeight(1)
    }
    .width('100%')
    .alignItems(VerticalAlign.Center)

    Button('使用密码连接')
      .width('100%')
      .height(44)
      .borderRadius(AppSizes.RadiusLarge)
      .backgroundColor(AppColors.Primary)
      .fontColor(AppColors.TextOnPrimary)
      .onClick(() => {
        if (fields.password.trim().length > 0) {
          fields.finish(new AccessDecision(false, fields.password, fields.remember));
        } else {
          try {
            UI.get().getPromptAction().showToast({ message: '请输入连接密码' });
          } catch (_e) {}
        }
      })

    Button('请求主机弹窗授权')
      .width('100%')
      .height(44)
      .borderRadius(AppSizes.RadiusLarge)
      .backgroundColor(AppColors.Surface)
      .fontColor(AppColors.TextPrimary)
      .border({ width: 1, color: AppColors.CardBorder })
      .onClick(() => fields.finish(new AccessDecision(true, '')))

    Button('取消')
      .width('100%')
      .height(40)
      .borderRadius(AppSizes.RadiusLarge)
      .backgroundColor(Color.Transparent)
      .fontColor(AppColors.TextSecondary)
      .onClick(() => fields.finish(null))
  }
  .padding(AppSpacing.XLarge)
  .borderRadius(AppSizes.RadiusXLarge)
  .backgroundColor($r('sys.color.ohos_id_color_dialog_bg'))
  .width('90%')
}

export function chooseAccess(title: string): Promise<AccessDecision | null> {
  if (pendingAccessPassword.length > 0 && !title.startsWith('密码不正确')) {
    const pwd = pendingAccessPassword;
    pendingAccessPassword = '';
    pendingAccessHostUuid = '';
    return Promise.resolve(new AccessDecision(false, pwd));
  }
  pendingAccessPassword = '';
  pendingAccessHostUuid = '';
  const ui = UI.get();
  return new Promise<AccessDecision | null>((resolve, reject) => {
    let closed = false;
    const fields = new PromptFields(title, (answer: AccessDecision | null) => {
      if (closed) return;
      closed = true;
      fields.password = '';
      ui.getPromptAction().closeCustomDialog(content).then(() => {
        content.dispose();
        resolve(answer);
      }).catch((error: Error) => {
        content.dispose();
        reject(error);
      });
    });
    const content: ComponentContent<PromptFields> = new ComponentContent(ui, wrapBuilder(AccessPromptView), fields);
    ui.getPromptAction().openCustomDialog(content, {
      autoCancel: false,
      onDidDisappear: () => {
        if (!closed) {
          closed = true;
          content.dispose();
          resolve(null);
        }
      }
    }).catch((error: Error) => {
      content.dispose();
      reject(error);
    });
  });
}
