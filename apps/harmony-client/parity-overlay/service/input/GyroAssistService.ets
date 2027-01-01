/*
 * Moonlight for HarmonyOS
 * Copyright (C) 2024-2025 Moonlight/AlkaidLab
 *
 * This program is free software: you can redistribute it and/or modify
 * it under the terms of the GNU General Public License as published by
 * the Free Software Foundation, either version 3 of the License, or
 * (at your option) any later version.
 */

/**
 * 体感助手服务 — 将手机陀螺仪角速度映射到「手柄右摇杆」或「电脑鼠标」
 *
 * 数据流:
 *   DeviceSensorService (方向校正后的 deg/s) → GyroAssistService.onGyroData()
 *   - 手柄右摇杆模式 (right_stick): 灵敏度缩放 + 轴反转 → gyroStickX/Y (±32766) → 叠加到右摇杆
 *   - 电脑鼠标模式 (mouse): 死区过滤 + 灵敏度缩放 + 亚像素累积 → 相对鼠标增量 (dx, dy) → MoonBridge.sendMouseMove
 */

import { DeviceSensorService, LI_MOTION_TYPE_GYRO, SensorDataCallback } from './DeviceSensorService';
import { Logger } from '../../common/Logger';

// ==================== 常量 ====================

/** 摇杆值范围 */
const STICK_MAX: number = 0x7FFE; // 32766

/** 激活模式 */
export const GYRO_ACTIVATION_ALWAYS: number = -1;
export const GYRO_ACTIVATION_LT: number = 0;
export const GYRO_ACTIVATION_RT: number = 1;

/** 映射目标模式 */
export const GYRO_TARGET_RIGHT_STICK: string = 'right_stick';
export const GYRO_TARGET_MOUSE: string = 'mouse';

/** 映射目标持久化键 */
export const GYRO_TARGET_PREF_KEY: string = 'settings_gyro_target_mode';

/** 模拟触发器激活阈值 (0~255 中的 20%) */
const TRIGGER_ACTIVATE_THRESHOLD: number = 51; // 255 * 0.2

/** 默认灵敏度倍率 */
const DEFAULT_SENSITIVITY: number = 2.0;

/** 体感灵敏度倍率范围 */
export const GYRO_SENSITIVITY_MIN: number = 0.5;
export const GYRO_SENSITIVITY_MAX: number = 10.0;

/** 默认报告频率 */
const GYRO_REPORT_RATE_HZ: number = 120;

/** 鼠标模式死区阈值 (约 0.03 rad/s ≈ 1.72 deg/s) */
const MOUSE_DEADZONE_DEG_PER_SEC: number = 1.72;

/** 鼠标模式基准像素灵敏度 (px/deg, 1.0x 时旋转 30° 约移动 540px) */
const MOUSE_BASE_PIXELS_PER_DEG: number = 18.0;

/** 鼠标模式帧间隔限幅 (秒) */
const MOUSE_MIN_DT_SEC: number = 0.001;
const MOUSE_MAX_DT_SEC: number = 0.05;
const MOUSE_DEFAULT_DT_SEC: number = 1.0 / GYRO_REPORT_RATE_HZ;

/**
 * 物理摇杆去噪阈值 (对齐 Android ControllerHandler.PHYS_EPSILON)
 * ~1.6% of full scale，消除微小抖动，避免陀螺仪融合时引入噪声
 */
const PHYS_EPSILON: number = 512;

/**
 * 即时发送回调类型（右摇杆模式）
 */
export type GyroSendCallback = (
  deviceId: number,
  buttons: number,
  leftStickX: number,
  leftStickY: number,
  rightStickX: number,
  rightStickY: number,
  leftTrigger: number,
  rightTrigger: number,
  controllerType: number
) => void;

/**
 * 相对鼠标移动回调类型（电脑鼠标模式）
 */
export type GyroMouseMoveCallback = (deltaX: number, deltaY: number) => void;

// ==================== 服务 ====================

export class GyroAssistService {
  private static instance: GyroAssistService | null = null;

  // —— 配置 ——
  private _enabled: boolean = false;
  private _sensitivityMultiplier: number = DEFAULT_SENSITIVITY;
  private _invertX: boolean = false;
  private _invertY: boolean = false;
  private _activationKey: number = GYRO_ACTIVATION_ALWAYS;
  private _targetMode: string = GYRO_TARGET_RIGHT_STICK;

  // —— 运行时状态 ——
  private gyroStickX: number = 0;
  private gyroStickY: number = 0;
  private mouseAccumX: number = 0;
  private mouseAccumY: number = 0;
  private lastMouseGyroTimeMs: number = 0;
  private holdActive: boolean = false;
  private sensorListening: boolean = false;
  private controllerNumber: number = 0;

  // —— 即时发送状态（对齐 Android updateContextWithGyroData） ——
  private lastDeviceId: number = 0;
  private lastButtons: number = 0;
  private lastLeftStickX: number = 0;
  private lastLeftStickY: number = 0;
  private lastPhysRightStickX: number = 0;
  private lastPhysRightStickY: number = 0;
  private lastLeftTrigger: number = 0;
  private lastRightTrigger: number = 0;
  private lastControllerType: number = 1; // Xbox
  private sendCallback: GyroSendCallback | null = null;
  private mouseMoveCallback: GyroMouseMoveCallback | null = null;

  // —— 依赖 ——
  private sensorService: DeviceSensorService;

  // —— 原始传感器回调（保存引用以便解除） ——
  private originalSensorCallback: SensorDataCallback | null = null;

  private constructor() {
    this.sensorService = DeviceSensorService.getInstance();
  }

  static getInstance(): GyroAssistService {
    if (!GyroAssistService.instance) {
      GyroAssistService.instance = new GyroAssistService();
    }
    return GyroAssistService.instance;
  }

  // ==================== 属性访问器 ====================

  get enabled(): boolean {
    return this._enabled;
  }

  get sensitivityMultiplier(): number {
    return this._sensitivityMultiplier;
  }

  get invertX(): boolean {
    return this._invertX;
  }

  get invertY(): boolean {
    return this._invertY;
  }

  get activationKey(): number {
    return this._activationKey;
  }

  get targetMode(): string {
    return this._targetMode;
  }

  // ==================== 配置方法 ====================

  /**
   * 启用/禁用体感助手
   */
  setEnabled(enabled: boolean): void {
    if (this._enabled === enabled) {
      if (enabled && !this.sensorListening) {
        this.startListening();
      } else if (!enabled && this.sensorListening) {
        this.stopListening();
      }
      return;
    }
    this._enabled = enabled;

    if (enabled) {
      this.startListening();
    } else {
      this.stopListening();
    }
  }

  /**
   * 设置映射目标模式 ('right_stick' | 'mouse')
   */
  setTargetMode(mode: string): void {
    const normalized = mode === GYRO_TARGET_MOUSE ? GYRO_TARGET_MOUSE : GYRO_TARGET_RIGHT_STICK;
    if (this._targetMode === normalized) {
      return;
    }
    this._targetMode = normalized;
    this.gyroStickX = 0;
    this.gyroStickY = 0;
    this.resetMouseAccumulator();
    if (normalized === GYRO_TARGET_MOUSE) {
      this.holdActive = true;
    } else {
      this.holdActive = this._activationKey === GYRO_ACTIVATION_ALWAYS;
    }
  }

  /**
   * 设置灵敏度倍率 (0.5 ~ 10.0)
   */
  setSensitivity(multiplier: number): void {
    this._sensitivityMultiplier = Math.max(GYRO_SENSITIVITY_MIN,
      Math.min(GYRO_SENSITIVITY_MAX, multiplier));
  }

  /**
   * 设置 X 轴反转
   */
  setInvertX(invert: boolean): void {
    this._invertX = invert;
  }

  /**
   * 设置 Y 轴反转
   */
  setInvertY(invert: boolean): void {
    this._invertY = invert;
  }

  /**
   * 设置激活键
   * @param key GYRO_ACTIVATION_ALWAYS / GYRO_ACTIVATION_LT / GYRO_ACTIVATION_RT
   */
  setActivationKey(key: number): void {
    this._activationKey = key;
    if (key === GYRO_ACTIVATION_ALWAYS) {
      this.holdActive = true;
    } else {
      this.holdActive = false;
      this.gyroStickX = 0;
      this.gyroStickY = 0;
      this.resetMouseAccumulator();
    }
  }

  /**
   * 从设置加载配置
   */
  loadSettings(settings: GyroAssistSettings): void {
    this._sensitivityMultiplier = Math.max(GYRO_SENSITIVITY_MIN,
      Math.min(GYRO_SENSITIVITY_MAX, settings.sensitivity));
    this._invertX = settings.invertX;
    this._invertY = settings.invertY;
    this._activationKey = settings.activationKey;
    if (settings.targetMode !== undefined) {
      this._targetMode = settings.targetMode === GYRO_TARGET_MOUSE
        ? GYRO_TARGET_MOUSE
        : GYRO_TARGET_RIGHT_STICK;
    }

    this.holdActive = this._targetMode === GYRO_TARGET_MOUSE || this._activationKey === GYRO_ACTIVATION_ALWAYS;
    if (!this.holdActive) {
      this.gyroStickX = 0;
      this.gyroStickY = 0;
      this.resetMouseAccumulator();
    }
  }

  // ==================== 核心逻辑 ====================

  /**
   * 处理陀螺仪数据 — 根据 targetMode 映射为「电脑鼠标相对移动」或「右摇杆值」
   */
  private onGyroData(controllerNumber: number, motionType: number,
    gx: number, gy: number, gz: number): void {
    if (motionType !== LI_MOTION_TYPE_GYRO) return;
    if (!this._enabled) {
      this.gyroStickX = 0;
      this.gyroStickY = 0;
      this.resetMouseAccumulator();
      return;
    }

    if (this._targetMode === GYRO_TARGET_MOUSE) {
      this.handleMouseGyro(gx, gz);
      return;
    }

    if (!this.holdActive) {
      this.gyroStickX = 0;
      this.gyroStickY = 0;
      return;
    }

    const effectiveSensitivity = 180.0 / this._sensitivityMultiplier;

    // 轴映射: Z(yaw) → 水平, X(pitch) → 垂直
    let scaledX = -this.clampFloat(gz / effectiveSensitivity, -1.0, 1.0);
    let scaledY = this.clampFloat(gx / effectiveSensitivity, -1.0, 1.0);

    // 轴反转
    if (this._invertX) scaledX = -scaledX;
    if (this._invertY) scaledY = -scaledY;

    // 映射到摇杆值范围
    this.gyroStickX = Math.round(scaledX * STICK_MAX);
    this.gyroStickY = Math.round(scaledY * STICK_MAX);

    // 即时发送融合后的手柄状态
    if (this.sendCallback !== null) {
      const px = this.denoisePhys(this.lastPhysRightStickX);
      const py = this.denoisePhys(this.lastPhysRightStickY);
      const fusedX = this.clampShort(px + this.gyroStickX);
      const fusedY = this.clampShort(py + this.gyroStickY);
      this.sendCallback(
        this.lastDeviceId,
        this.lastButtons,
        this.lastLeftStickX,
        this.lastLeftStickY,
        fusedX,
        fusedY,
        this.lastLeftTrigger,
        this.lastRightTrigger,
        this.lastControllerType
      );
    }
  }

  /**
   * 电脑鼠标模式：将方向校正后的角速度 (deg/s) 积分为相对鼠标像素增量
   * - gz > 0 为左转 → 鼠标左移 (-X)；gz < 0 为右转 → 鼠标右移 (+X)
   * - gx > 0 为抬头 → 鼠标上移 (-Y)；gx < 0 为低头 → 鼠标下移 (+Y)
   */
  private handleMouseGyro(gx: number, gz: number): void {
    const now = Date.now();
    let dt = MOUSE_DEFAULT_DT_SEC;
    if (this.lastMouseGyroTimeMs > 0) {
      const elapsed = (now - this.lastMouseGyroTimeMs) / 1000.0;
      if (elapsed >= MOUSE_MIN_DT_SEC && elapsed <= MOUSE_MAX_DT_SEC) {
        dt = elapsed;
      }
    }
    this.lastMouseGyroTimeMs = now;

    const yawDeg = Math.abs(gz) < MOUSE_DEADZONE_DEG_PER_SEC ? 0 : gz;
    const pitchDeg = Math.abs(gx) < MOUSE_DEADZONE_DEG_PER_SEC ? 0 : gx;
    if (yawDeg === 0 && pitchDeg === 0) {
      return;
    }

    const scale = dt * MOUSE_BASE_PIXELS_PER_DEG * this._sensitivityMultiplier;
    let deltaX = -yawDeg * scale;
    let deltaY = -pitchDeg * scale;

    if (this._invertX) deltaX = -deltaX;
    if (this._invertY) deltaY = -deltaY;

    this.mouseAccumX += deltaX;
    this.mouseAccumY += deltaY;

    const wholeX = Math.trunc(this.mouseAccumX);
    const wholeY = Math.trunc(this.mouseAccumY);
    if ((wholeX !== 0 || wholeY !== 0) && this.mouseMoveCallback !== null) {
      this.mouseAccumX -= wholeX;
      this.mouseAccumY -= wholeY;
      this.mouseMoveCallback(this.clampShort(wholeX), this.clampShort(wholeY));
    }
  }

  private resetMouseAccumulator(): void {
    this.mouseAccumX = 0;
    this.mouseAccumY = 0;
    this.lastMouseGyroTimeMs = 0;
  }

  /**
   * 更新激活状态（根据当前手柄扳机值）
   */
  updateActivation(leftTrigger: number, rightTrigger: number): void {
    if (this._targetMode === GYRO_TARGET_MOUSE || this._activationKey === GYRO_ACTIVATION_ALWAYS) {
      this.holdActive = true;
      return;
    }

    const wasActive = this.holdActive;

    if (this._activationKey === GYRO_ACTIVATION_LT) {
      this.holdActive = leftTrigger >= TRIGGER_ACTIVATE_THRESHOLD;
    } else if (this._activationKey === GYRO_ACTIVATION_RT) {
      this.holdActive = rightTrigger >= TRIGGER_ACTIVATE_THRESHOLD;
    }

    if (wasActive && !this.holdActive) {
      this.gyroStickX = 0;
      this.gyroStickY = 0;
      this.resetMouseAccumulator();
    }
  }

  /**
   * 将物理摇杆值与陀螺仪值融合（仅右摇杆模式下生效）
   */
  fuseRightStick(physRsX: number, physRsY: number): StickXY {
    const result: StickXY = { x: physRsX, y: physRsY };
    if (!this._enabled || !this.holdActive || this._targetMode === GYRO_TARGET_MOUSE) {
      return result;
    }

    result.x = this.clampShort(this.denoisePhys(physRsX) + this.gyroStickX);
    result.y = this.clampShort(this.denoisePhys(physRsY) + this.gyroStickY);
    return result;
  }

  /**
   * 更新最近一次手柄完整状态
   */
  updateGamepadState(
    deviceId: number,
    buttons: number,
    leftStickX: number,
    leftStickY: number,
    physRightStickX: number,
    physRightStickY: number,
    leftTrigger: number,
    rightTrigger: number,
    controllerType: number
  ): void {
    this.lastDeviceId = deviceId;
    this.lastButtons = buttons;
    this.lastLeftStickX = leftStickX;
    this.lastLeftStickY = leftStickY;
    this.lastPhysRightStickX = physRightStickX;
    this.lastPhysRightStickY = physRightStickY;
    this.lastLeftTrigger = leftTrigger;
    this.lastRightTrigger = rightTrigger;
    this.lastControllerType = controllerType;
  }

  /**
   * 设置即时发送回调（右摇杆模式）
   */
  setSendCallback(callback: GyroSendCallback | null): void {
    this.sendCallback = callback;
  }

  /**
   * 设置相对鼠标移动回调（电脑鼠标模式）
   */
  setMouseMoveCallback(callback: GyroMouseMoveCallback | null): void {
    this.mouseMoveCallback = callback;
  }

  /**
   * 获取当前陀螺仪映射的摇杆值（调试用）
   */
  getGyroStickValues(): StickXY {
    const values: StickXY = { x: this.gyroStickX, y: this.gyroStickY };
    return values;
  }

  /**
   * 是否处于激活状态
   */
  isHoldActive(): boolean {
    return this._targetMode === GYRO_TARGET_MOUSE ? this._enabled : this.holdActive;
  }

  // ==================== 传感器管理 ====================

  private startListening(): void {
    if (this.sensorListening) return;
    if (!this.sensorService.hasGyroscope()) {
      Logger.warn('GyroAssistService', '[GyroAssist] 设备没有陀螺仪');
      return;
    }

    this.resetMouseAccumulator();
    this.sensorService.setControllerNumber(this.controllerNumber);
    this.sensorService.setDataCallback(
      (cn: number, mt: number, x: number, y: number, z: number) => {
        this.onGyroData(cn, mt, x, y, z);
        if (this.originalSensorCallback) {
          this.originalSensorCallback(cn, mt, x, y, z);
        }
      }
    );

    this.sensorService.setMotionEventState(LI_MOTION_TYPE_GYRO, GYRO_REPORT_RATE_HZ);
    this.sensorListening = true;

    if (this._targetMode === GYRO_TARGET_MOUSE || this._activationKey === GYRO_ACTIVATION_ALWAYS) {
      this.holdActive = true;
    }

    Logger.info('GyroAssistService', `[GyroAssist] 体感助手已启动 (目标: ${this._targetMode}, ` +
      `灵敏度: ${this._sensitivityMultiplier}x, ` +
      `激活键: ${this._activationKey === GYRO_ACTIVATION_ALWAYS ? '始终' :
        this._activationKey === GYRO_ACTIVATION_LT ? 'LT' : 'RT'})`);
  }

  private stopListening(): void {
    if (!this.sensorListening) return;

    this.sensorService.setMotionEventState(LI_MOTION_TYPE_GYRO, 0);
    this.sensorListening = false;
    this.holdActive = false;
    this.gyroStickX = 0;
    this.gyroStickY = 0;
    this.resetMouseAccumulator();

    Logger.info('GyroAssistService', '[GyroAssist] 体感助手已停止');
  }

  setOriginalSensorCallback(callback: SensorDataCallback | null): void {
    this.originalSensorCallback = callback;
  }

  setControllerNumber(num: number): void {
    this.controllerNumber = num;
  }

  dispose(): void {
    this.stopListening();
    this._enabled = false;
    this.holdActive = false;
    this.gyroStickX = 0;
    this.gyroStickY = 0;
    this.resetMouseAccumulator();
    this.originalSensorCallback = null;
    this.sendCallback = null;
    this.mouseMoveCallback = null;
  }

  // ==================== 工具方法 ====================

  private clampFloat(value: number, min: number, max: number): number {
    return Math.max(min, Math.min(max, value));
  }

  private clampShort(value: number): number {
    return Math.max(-32767, Math.min(32767, Math.round(value)));
  }

  private denoisePhys(v: number): number {
    return Math.abs(v) <= PHYS_EPSILON ? 0 : v;
  }
}

// ==================== 配置接口 ====================

export interface GyroAssistSettings {
  sensitivity: number;     // 灵敏度倍率 (0.5 ~ 10.0)
  invertX: boolean;        // X轴反转
  invertY: boolean;        // Y轴反转
  activationKey: number;   // 激活键 (-1=始终, 0=LT, 1=RT)
  targetMode?: string;     // 映射目标 ('right_stick' | 'mouse')
}

/** 摇杆 XY 值对 */
export interface StickXY {
  x: number;
  y: number;
}
