/*
 * PiuLink for HarmonyOS
 * 电脑菜单辅助类 — 对齐 Android / iOS 菜单结构
 */
import { OptionItem } from '../components/dialogs/OptionPickerDialog';
import { ObservableComputer } from './ComputerViewModel';

/**
 * 菜单动作回调接口
 */
export interface ComputerMenuCallbacks {
  /** 连接桌面 */
  onConnectDesktop: (computer: ObservableComputer) => void | Promise<void>;
  /** 恢复串流 */
  onResumeGame: (computer: ObservableComputer) => void | Promise<void>;
  /** 退出正在运行的应用 */
  onQuitGame: (computer: ObservableComputer) => void;
  /** 切换屏幕 / 超级屏 */
  onSwitchDisplay: (computer: ObservableComputer) => void | Promise<void>;
  /** 选择其他应用 */
  onAppList: (computer: ObservableComputer) => void | Promise<void>;
  /** 文件传输配对 */
  onPairFileTransfer: (computer: ObservableComputer) => void | Promise<void>;
  /** 锁屏自动解锁配置 */
  onAutoUnlockConfig: (computer: ObservableComputer) => void | Promise<void>;
  /** 修改设备备注 */
  onEditRemark: (computer: ObservableComputer) => void;
  /** 发送唤醒包 (WOL) */
  onWake: (computer: ObservableComputer) => void;
  /** 配对 */
  onPair: (computer: ObservableComputer) => void;
  /** 取消配对 */
  onUnpair: (computer: ObservableComputer) => void;
  /** 删除电脑 */
  onDelete: (computer: ObservableComputer) => void;
  /** 可选扩展回调 */
  onHostWebUi?: (computer: ObservableComputer) => void;
  onSleep?: (computer: ObservableComputer) => void;
  onTestNetwork?: (computer: ObservableComputer) => void;
  onShowDetails?: (computer: ObservableComputer) => void;
}

/**
 * 菜单生成结果
 */
export interface ComputerMenuResult {
  /** 菜单选项 */
  options: OptionItem[];
  /** 动作映射 */
  actionMap: Map<string, () => void>;
}

/**
 * 电脑菜单辅助类
 */
export class ComputerMenuHelper {
  /**
   * 生成电脑操作菜单（对齐 Android & iOS 客户端）
   */
  static generateMenu(computer: ObservableComputer, callbacks: ComputerMenuCallbacks): ComputerMenuResult {
    const options: OptionItem[] = [];
    const actionMap = new Map<string, () => void>();
    let actionIndex = 0;

    const addOption = (title: string, subtitle: string, handler: () => void): void => {
      const key = `action_${actionIndex++}`;
      actionMap.set(key, handler);
      options.push({
        title: title,
        subtitle: subtitle,
        value: key
      });
    };

    if (!computer.isOnline) {
      // 离线：WOL 优先，保留备注、自动解锁、取消配对与删除
      addOption('网络唤醒 (WOL)', '向该电脑发送魔术包尝试唤醒', () => callbacks.onWake(computer));
      addOption('修改设备备注', '为此电脑设置自定义显示名称', () => callbacks.onEditRemark(computer));
      if (computer.isPaired) {
        addOption('锁屏自动解锁配置', '配置锁屏解锁凭据或查看状态', () => callbacks.onAutoUnlockConfig(computer));
        addOption('取消配对', '清除本地配对凭据', () => callbacks.onUnpair(computer));
      }
      if (callbacks.onTestNetwork) {
        addOption('网络测试', '检测已知地址的可达性与延迟', () => callbacks.onTestNetwork!(computer));
      }
      if (callbacks.onShowDetails) {
        addOption('查看详情', '查看 UUID、地址与端口信息', () => callbacks.onShowDetails!(computer));
      }
      addOption('删除电脑', '从设备列表中移除此电脑', () => callbacks.onDelete(computer));
      return { options, actionMap };
    }

    if (!computer.isPaired) {
      // 在线未配对
      addOption('配对并连接', '通过密码或主机确认建立安全连接', () => callbacks.onPair(computer));
      addOption('修改设备备注', '为此电脑设置自定义显示名称', () => callbacks.onEditRemark(computer));
      if (callbacks.onTestNetwork) {
        addOption('网络测试', '检测已知地址的可达性与延迟', () => callbacks.onTestNetwork!(computer));
      }
      if (callbacks.onShowDetails) {
        addOption('查看详情', '查看 UUID、地址与端口信息', () => callbacks.onShowDetails!(computer));
      }
      addOption('删除电脑', '从设备列表中移除此电脑', () => callbacks.onDelete(computer));
      return { options, actionMap };
    }

    // 在线且已配对 — 按 Android / iOS 顺序排列
    // 1. 连接桌面 / 恢复串流
    if (computer.isGaming) {
      addOption('恢复串流', '继续当前运行中的串流会话', () => callbacks.onResumeGame(computer));
      // 2. 退出正在运行的应用
      addOption('退出正在运行的应用', '结束主机当前运行的应用或会话', () => callbacks.onQuitGame(computer));
    } else {
      addOption('连接桌面', '立即连接并进入完整远程桌面', () => callbacks.onConnectDesktop(computer));
    }

    // 3. 切换屏幕 / 超级屏
    addOption('切换屏幕 / 超级屏', '选择物理显示器或启用超级屏虚拟显示器', () => callbacks.onSwitchDisplay(computer));

    // 4. 选择其他应用
    addOption('选择其他应用', '从主机已发布的应用列表中选择启动', () => callbacks.onAppList(computer));

    // 5. 文件传输配对
    addOption('文件传输配对', '与主机建立加密文件传输通道配对', () => callbacks.onPairFileTransfer(computer));

    // 6. 锁屏自动解锁配置
    addOption('锁屏自动解锁配置', '保存主机锁屏解锁凭据或立即触发解锁', () => callbacks.onAutoUnlockConfig(computer));

    // 7. 修改设备备注
    addOption('修改设备备注', '为此电脑设置自定义显示名称', () => callbacks.onEditRemark(computer));

    // 8. 网络唤醒 (WOL)
    addOption('网络唤醒 (WOL)', '发送局域网魔术包唤醒电脑', () => callbacks.onWake(computer));

    // 辅助诊断与管理
    if (callbacks.onTestNetwork) {
      addOption('网络测试', '检测连接延迟并可锁定优先地址', () => callbacks.onTestNetwork!(computer));
    }
    if (callbacks.onShowDetails) {
      addOption('查看详情', '显示主机 UUID、地址与端口详情', () => callbacks.onShowDetails!(computer));
    }

    // 9. 取消配对 / 删除电脑
    addOption('取消配对', '断开与电脑的配对状态', () => callbacks.onUnpair(computer));
    addOption('删除电脑', '从设备列表中移除此电脑', () => callbacks.onDelete(computer));

    return { options, actionMap };
  }
}
