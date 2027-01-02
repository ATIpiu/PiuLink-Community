/*
 * PiuLink for HarmonyOS
 * Persistent preset store aligned with Android VirtualControlPresetStore
 * (format: "piulink-virtual-control-preset", version: 1).
 */
import { PreferencesUtil } from '../utils/PreferencesUtil';
import { Logger } from '../common/Logger';
import {
  CameraLookZoneConfig,
  defaultCameraLookZoneConfig,
  normalizeCameraLookZoneConfig
} from '../components/RightCameraLookZone';
import { BUTTON_LEFT, BUTTON_MIDDLE, BUTTON_RIGHT } from './streaming/MoonBridge';

const TAG = 'VirtualControlPresetStore';

export type VirtualControlKind = 'gamepad' | 'keys';

export interface VirtualControlPresetRecord {
  id: string;
  name: string;
  data: string;
}

export interface ExportedPresetItem {
  name?: string;
  data?: string;
}

export interface PresetEnvelope {
  format?: string;
  version?: number;
  kind?: string;
  presets?: ExportedPresetItem[];
}

export interface PresetImportResult {
  ok: boolean;
  error?: string;
  imported: VirtualControlPresetRecord[];
}

export interface GamepadLayoutPresetData {
  preset: 'standard' | 'compact' | 'left_handed' | 'custom';
  scale: number;
  opacity: number;
  mirrorX: boolean;
}

export interface VirtualKeyPresetButton {
  label: string;
  xRatio: number;
  yRatio: number;
  sizeVp: number;
  vk?: number;
  mouseButton?: number;
}

export interface KeysLayoutPresetData {
  schema: 'uu-3d-keys-v1';
  category: 'fps' | 'arpg' | 'souls' | 'mmo' | 'tactical' | 'sandbox';
  description: string;
  wasdEnabled: boolean;
  cameraLookZone: CameraLookZoneConfig;
  buttons: VirtualKeyPresetButton[];
}

export const VIRTUAL_CONTROL_PRESET_FORMAT = 'piulink-virtual-control-preset';
export const VIRTUAL_CONTROL_PRESET_VERSION = 1;
export const VIRTUAL_CONTROL_MAX_NAME_LENGTH = 24;
export const VIRTUAL_CONTROL_MAX_IMPORT_COUNT = 50;

const RECORDS_PREFIX = 'piulink.virtualControlPresets.records.v1.';
const ACTIVE_PREFIX = 'piulink.virtualControlPresets.active.v1.';
const SEEDED_PREFIX = 'piulink.virtualControlPresets.seeded.v1.';
const KEYS_BUILTINS_SEEDED_V2_KEY = 'piulink.virtualControlPresets.keysBuiltins.v2';
const CORRUPT_BACKUP_PREFIX = 'piulink.virtualControlPresets.corruptBackup.v1.';

export const BUILTIN_GAMEPAD_PRESETS: VirtualControlPresetRecord[] = [
  {
    id: 'builtin_gamepad_0',
    name: '标准布局',
    data: JSON.stringify({ preset: 'standard', scale: 1.0, opacity: 0.75, mirrorX: false } as GamepadLayoutPresetData),
  },
  {
    id: 'builtin_gamepad_1',
    name: '紧凑布局',
    data: JSON.stringify({ preset: 'compact', scale: 0.82, opacity: 0.75, mirrorX: false } as GamepadLayoutPresetData),
  },
  {
    id: 'builtin_gamepad_2',
    name: '左手模式',
    data: JSON.stringify({ preset: 'left_handed', scale: 1.0, opacity: 0.75, mirrorX: true } as GamepadLayoutPresetData),
  },
];

function makeKeysPresetPayload(
  category: 'fps' | 'arpg' | 'souls' | 'mmo' | 'tactical' | 'sandbox',
  description: string,
  cameraOverrides: Partial<CameraLookZoneConfig>,
  buttons: VirtualKeyPresetButton[]
): string {
  const payload: KeysLayoutPresetData = {
    schema: 'uu-3d-keys-v1',
    category,
    description,
    wasdEnabled: true,
    cameraLookZone: normalizeCameraLookZoneConfig(cameraOverrides),
    buttons,
  };
  return JSON.stringify(payload);
}

export const BUILTIN_KEYS_PRESETS: VirtualControlPresetRecord[] = [
  {
    id: 'builtin_keys_3d_general',
    name: '3D 通用 / FPS（右半屏视角）',
    data: makeKeysPresetPayload(
      'fps',
      '左侧 WASD 摇杆 + 右半屏自由视角，适配大多数第一/第三人称 3D 游戏',
      { leftRatio: 0.5, topRatio: 0.0, widthRatio: 0.5, heightRatio: 1.0, mode: 'free', sensitivity: 1.2 },
      [
        { label: '开火', xRatio: 0.84, yRatio: 0.66, sizeVp: 64, mouseButton: BUTTON_LEFT },
        { label: '瞄准', xRatio: 0.92, yRatio: 0.44, sizeVp: 54, mouseButton: BUTTON_RIGHT },
        { label: '跳', xRatio: 0.92, yRatio: 0.78, sizeVp: 52, vk: 0x20 },
        { label: '蹲', xRatio: 0.76, yRatio: 0.82, sizeVp: 48, vk: 0x11 },
        { label: 'R', xRatio: 0.82, yRatio: 0.42, sizeVp: 46, vk: 0x52 },
        { label: 'E', xRatio: 0.74, yRatio: 0.56, sizeVp: 46, vk: 0x45 },
        { label: '冲刺', xRatio: 0.16, yRatio: 0.44, sizeVp: 48, vk: 0x10 },
      ]
    ),
  },
  {
    id: 'builtin_keys_genshin_wuwa_zzz',
    name: '原神 / 鸣潮 / 绝区零',
    data: makeKeysPresetPayload(
      'arpg',
      '开放世界与二次元动作预设：右半屏自由视角 + 普攻/闪避/战技/爆发/切人',
      { leftRatio: 0.5, topRatio: 0.0, widthRatio: 0.5, heightRatio: 1.0, mode: 'free', sensitivity: 1.1 },
      [
        { label: '普攻', xRatio: 0.86, yRatio: 0.70, sizeVp: 66, mouseButton: BUTTON_LEFT },
        { label: '闪避', xRatio: 0.93, yRatio: 0.54, sizeVp: 54, mouseButton: BUTTON_RIGHT },
        { label: 'E', xRatio: 0.75, yRatio: 0.74, sizeVp: 52, vk: 0x45 },
        { label: 'Q', xRatio: 0.76, yRatio: 0.56, sizeVp: 52, vk: 0x51 },
        { label: '跳', xRatio: 0.92, yRatio: 0.84, sizeVp: 48, vk: 0x20 },
        { label: 'F', xRatio: 0.66, yRatio: 0.64, sizeVp: 44, vk: 0x46 },
        { label: '1', xRatio: 0.88, yRatio: 0.22, sizeVp: 40, vk: 0x31 },
        { label: '2', xRatio: 0.88, yRatio: 0.32, sizeVp: 40, vk: 0x32 },
        { label: '3', xRatio: 0.88, yRatio: 0.42, sizeVp: 40, vk: 0x33 },
        { label: '4', xRatio: 0.79, yRatio: 0.22, sizeVp: 40, vk: 0x34 },
      ]
    ),
  },
  {
    id: 'builtin_keys_wukong_souls',
    name: '黑神话：悟空 / 魂系动作',
    data: makeKeysPresetPayload(
      'souls',
      '硬核动作预设：轻重攻击、翻滚闪避、锁定目标、葫芦/喝药与奇术快捷键',
      { leftRatio: 0.5, topRatio: 0.0, widthRatio: 0.5, heightRatio: 1.0, mode: 'free', sensitivity: 1.15 },
      [
        { label: '轻击', xRatio: 0.86, yRatio: 0.68, sizeVp: 64, mouseButton: BUTTON_LEFT },
        { label: '重击', xRatio: 0.93, yRatio: 0.50, sizeVp: 56, mouseButton: BUTTON_RIGHT },
        { label: '闪避', xRatio: 0.75, yRatio: 0.78, sizeVp: 56, vk: 0x20 },
        { label: '锁定', xRatio: 0.82, yRatio: 0.42, sizeVp: 46, mouseButton: BUTTON_MIDDLE },
        { label: '喝药', xRatio: 0.66, yRatio: 0.74, sizeVp: 48, vk: 0x52 },
        { label: '疾跑', xRatio: 0.16, yRatio: 0.44, sizeVp: 48, vk: 0x10 },
        { label: '1', xRatio: 0.72, yRatio: 0.54, sizeVp: 42, vk: 0x31 },
        { label: '2', xRatio: 0.80, yRatio: 0.56, sizeVp: 42, vk: 0x32 },
        { label: '3', xRatio: 0.64, yRatio: 0.56, sizeVp: 42, vk: 0x33 },
        { label: 'E', xRatio: 0.92, yRatio: 0.84, sizeVp: 44, vk: 0x45 },
      ]
    ),
  },
  {
    id: 'builtin_keys_mmo_wow_ff14',
    name: '魔兽世界 / FF14（MMO 右键视角）',
    data: makeKeysPresetPayload(
      'mmo',
      'MMO 专属右键旋转视角：右半屏滑动自动按住鼠标右键旋转镜头，搭配 1-6 技能栏与 Tab 切目标',
      { leftRatio: 0.5, topRatio: 0.0, widthRatio: 0.5, heightRatio: 1.0, mode: 'right_drag', sensitivity: 1.0 },
      [
        { label: '1', xRatio: 0.62, yRatio: 0.84, sizeVp: 46, vk: 0x31 },
        { label: '2', xRatio: 0.70, yRatio: 0.84, sizeVp: 46, vk: 0x32 },
        { label: '3', xRatio: 0.78, yRatio: 0.84, sizeVp: 46, vk: 0x33 },
        { label: '4', xRatio: 0.62, yRatio: 0.68, sizeVp: 46, vk: 0x34 },
        { label: '5', xRatio: 0.70, yRatio: 0.68, sizeVp: 46, vk: 0x35 },
        { label: '6', xRatio: 0.78, yRatio: 0.68, sizeVp: 46, vk: 0x36 },
        { label: 'Tab', xRatio: 0.90, yRatio: 0.54, sizeVp: 50, vk: 0x09 },
        { label: '跳', xRatio: 0.90, yRatio: 0.76, sizeVp: 54, vk: 0x20 },
        { label: 'F', xRatio: 0.86, yRatio: 0.38, sizeVp: 44, vk: 0x46 },
        { label: 'M', xRatio: 0.16, yRatio: 0.32, sizeVp: 42, vk: 0x4D },
      ]
    ),
  },
  {
    id: 'builtin_keys_tactical_fps',
    name: '三角洲 / PUBG / 瓦罗兰特',
    data: makeKeysPresetPayload(
      'tactical',
      '战术射击预设：高响应右半屏视角 + 开火/开镜/左右探头/蹲伏/换弹/背包',
      { leftRatio: 0.5, topRatio: 0.0, widthRatio: 0.5, heightRatio: 1.0, mode: 'free', sensitivity: 1.35 },
      [
        { label: '开火', xRatio: 0.84, yRatio: 0.68, sizeVp: 66, mouseButton: BUTTON_LEFT },
        { label: '开镜', xRatio: 0.92, yRatio: 0.46, sizeVp: 56, mouseButton: BUTTON_RIGHT },
        { label: 'Q探', xRatio: 0.76, yRatio: 0.36, sizeVp: 44, vk: 0x51 },
        { label: 'E探', xRatio: 0.84, yRatio: 0.36, sizeVp: 44, vk: 0x45 },
        { label: '换弹', xRatio: 0.74, yRatio: 0.58, sizeVp: 48, vk: 0x52 },
        { label: '跳', xRatio: 0.92, yRatio: 0.82, sizeVp: 50, vk: 0x20 },
        { label: '蹲', xRatio: 0.75, yRatio: 0.82, sizeVp: 46, vk: 0x43 },
        { label: '静步', xRatio: 0.66, yRatio: 0.82, sizeVp: 44, vk: 0x11 },
        { label: 'F', xRatio: 0.66, yRatio: 0.60, sizeVp: 44, vk: 0x46 },
        { label: '背包', xRatio: 0.14, yRatio: 0.36, sizeVp: 44, vk: 0x09 },
      ]
    ),
  },
  {
    id: 'builtin_keys_minecraft_sandbox',
    name: '我的世界 / 沙盒建造',
    data: makeKeysPresetPayload(
      'sandbox',
      '沙盒建造预设：破坏/放置方块、跳跃、潜行、背包与视角切换',
      { leftRatio: 0.5, topRatio: 0.0, widthRatio: 0.5, heightRatio: 1.0, mode: 'free', sensitivity: 1.1 },
      [
        { label: '破坏', xRatio: 0.84, yRatio: 0.66, sizeVp: 60, mouseButton: BUTTON_LEFT },
        { label: '放置', xRatio: 0.92, yRatio: 0.48, sizeVp: 58, mouseButton: BUTTON_RIGHT },
        { label: '跳', xRatio: 0.92, yRatio: 0.80, sizeVp: 54, vk: 0x20 },
        { label: '潜行', xRatio: 0.74, yRatio: 0.80, sizeVp: 48, vk: 0x10 },
        { label: '背包', xRatio: 0.74, yRatio: 0.58, sizeVp: 46, vk: 0x45 },
        { label: '丢弃', xRatio: 0.66, yRatio: 0.74, sizeVp: 44, vk: 0x51 },
        { label: '视角', xRatio: 0.84, yRatio: 0.32, sizeVp: 44, vk: 0x74 },
      ]
    ),
  },
];

function sanitizeName(raw: string): string {
  const trimmed = (raw || '').trim();
  if (trimmed.length === 0) return '自定义布局';
  return trimmed.length > VIRTUAL_CONTROL_MAX_NAME_LENGTH
    ? trimmed.substring(0, VIRTUAL_CONTROL_MAX_NAME_LENGTH)
    : trimmed;
}

export function parseGamepadPresetData(data: string): GamepadLayoutPresetData | null {
  try {
    const raw = JSON.parse(data) as Object;
    if (!raw || typeof raw !== 'object' || Array.isArray(raw)) {
      Logger.warn(TAG, 'parseGamepadPresetData: preset payload is not a JSON object');
      return null;
    }
    const parsed = raw as Record<string, Object>;
    const rawScale = parsed['scale'];
    const rawOpacity = parsed['opacity'];
    const scale = typeof rawScale === 'number' && Number.isFinite(rawScale)
      ? Math.max(0.5, Math.min(2.0, rawScale))
      : 1.0;
    const opacity = typeof rawOpacity === 'number' && Number.isFinite(rawOpacity)
      ? Math.max(0.2, Math.min(1.0, rawOpacity))
      : 0.75;
    const mirrorX = Boolean(parsed['mirrorX']);
    const rawPreset = parsed['preset'];
    let preset: 'standard' | 'compact' | 'left_handed' | 'custom' = 'standard';
    if (rawPreset === 'compact' || rawPreset === 1) {
      preset = 'compact';
    } else if (rawPreset === 'left_handed' || rawPreset === 2) {
      preset = 'left_handed';
    } else if (rawPreset === 'custom' || rawPreset === 3) {
      preset = 'custom';
    } else if (rawPreset === 'standard' || rawPreset === 0 || rawPreset === undefined) {
      preset = 'standard';
    }
    return { preset, scale, opacity, mirrorX };
  } catch (err) {
    Logger.warn(TAG, `parseGamepadPresetData failed: ${(err as Error).message || String(err)}`);
    return null;
  }
}

export function parseKeysPresetData(data: string): KeysLayoutPresetData | null {
  try {
    const raw = JSON.parse(data) as Object;
    if (!raw || typeof raw !== 'object' || Array.isArray(raw)) {
      Logger.warn(TAG, 'parseKeysPresetData: preset payload is not a JSON object');
      return null;
    }
    const parsed = raw as Record<string, Object>;
    const rawCategory = parsed['category'];
    let category: 'fps' | 'arpg' | 'souls' | 'mmo' | 'tactical' | 'sandbox' = 'fps';
    if (
      rawCategory === 'arpg' ||
      rawCategory === 'souls' ||
      rawCategory === 'mmo' ||
      rawCategory === 'tactical' ||
      rawCategory === 'sandbox'
    ) {
      category = rawCategory as 'arpg' | 'souls' | 'mmo' | 'tactical' | 'sandbox';
    }
    const description = typeof parsed['description'] === 'string' ? (parsed['description'] as string) : '';
    const wasdEnabled = parsed['wasdEnabled'] === undefined ? true : Boolean(parsed['wasdEnabled']);
    const rawZone = parsed['cameraLookZone'];
    const cameraLookZone = rawZone && typeof rawZone === 'object' && !Array.isArray(rawZone)
      ? normalizeCameraLookZoneConfig(rawZone as Partial<CameraLookZoneConfig>)
      : defaultCameraLookZoneConfig();
    const buttons: VirtualKeyPresetButton[] = [];
    const rawButtons = parsed['buttons'];
    if (Array.isArray(rawButtons)) {
      for (const entry of rawButtons as Object[]) {
        if (!entry || typeof entry !== 'object') continue;
        const item = entry as Record<string, Object>;
        if (typeof item['label'] !== 'string') continue;
        const xRatio = typeof item['xRatio'] === 'number' && Number.isFinite(item['xRatio'])
          ? Math.max(0.02, Math.min(0.98, item['xRatio'] as number))
          : 0.5;
        const yRatio = typeof item['yRatio'] === 'number' && Number.isFinite(item['yRatio'])
          ? Math.max(0.02, Math.min(0.98, item['yRatio'] as number))
          : 0.5;
        const sizeVp = typeof item['sizeVp'] === 'number' && Number.isFinite(item['sizeVp'])
          ? Math.max(32, Math.min(96, item['sizeVp'] as number))
          : 48;
        const btn: VirtualKeyPresetButton = {
          label: item['label'] as string,
          xRatio,
          yRatio,
          sizeVp,
        };
        if (typeof item['vk'] === 'number' && Number.isFinite(item['vk'])) {
          btn.vk = item['vk'] as number;
        }
        if (typeof item['mouseButton'] === 'number' && Number.isFinite(item['mouseButton'])) {
          btn.mouseButton = item['mouseButton'] as number;
        }
        buttons.push(btn);
      }
    }
    return {
      schema: 'uu-3d-keys-v1',
      category,
      description,
      wasdEnabled,
      cameraLookZone,
      buttons,
    };
  } catch (err) {
    Logger.warn(TAG, `parseKeysPresetData failed: ${(err as Error).message || String(err)}`);
    return null;
  }
}

export class VirtualControlPresetStore {
  static isPresetDataValid(kind: VirtualControlKind, data: string): boolean {
    if (typeof data !== 'string' || data.trim().length === 0) return false;
    if (kind === 'gamepad') {
      return parseGamepadPresetData(data) !== null;
    }
    try {
      const parsed = JSON.parse(data) as Object;
      return parsed !== null && typeof parsed === 'object';
    } catch (_e) {
      return false;
    }
  }

  static async repairCorruptPresets(kind: VirtualControlKind): Promise<number> {
    const records = await VirtualControlPresetStore.list(kind);
    const valid = records.filter((r) => VirtualControlPresetStore.isPresetDataValid(kind, r.data));
    const removed = records.length - valid.length;
    if (removed > 0) {
      await VirtualControlPresetStore.saveAll(kind, valid);
      const activeId = await VirtualControlPresetStore.getActiveId(kind);
      if (!valid.some((r) => r.id === activeId)) {
        await VirtualControlPresetStore.setActiveId(kind, valid.length > 0 ? valid[0].id : '');
      }
      Logger.warn(TAG, `repairCorruptPresets(${kind}): removed ${removed} corrupt preset(s)`);
    }
    return removed;
  }

  static async ensureSeeded(kind: VirtualControlKind): Promise<void> {
    const seededKey = SEEDED_PREFIX + kind;
    const seeded = await PreferencesUtil.get<boolean>(seededKey, false);

    if (kind === 'gamepad') {
      if (seeded) return;
      await PreferencesUtil.put(RECORDS_PREFIX + kind, JSON.stringify(BUILTIN_GAMEPAD_PRESETS));
      await PreferencesUtil.put(ACTIVE_PREFIX + kind, BUILTIN_GAMEPAD_PRESETS[0].id);
      await PreferencesUtil.put(seededKey, true);
      return;
    }

    // kind === 'keys': seed 6 built-in 3D game presets, and upgrade existing empty/legacy stores
    const builtinsV2Seeded = await PreferencesUtil.get<boolean>(KEYS_BUILTINS_SEEDED_V2_KEY, false);
    if (seeded && builtinsV2Seeded) return;

    let existing: VirtualControlPresetRecord[] = [];
    if (seeded) {
      let raw = '[]';
      try {
        raw = await PreferencesUtil.get<string>(RECORDS_PREFIX + kind, '[]');
        const parsed = JSON.parse(raw) as VirtualControlPresetRecord[];
        if (Array.isArray(parsed)) {
          existing = parsed.filter((item) => item && typeof item.id === 'string' && typeof item.name === 'string' && typeof item.data === 'string');
        } else if (raw && raw.trim().length > 0) {
          Logger.warn(TAG, `ensureSeeded(${kind}): legacy preset list is not an array; backing up before migration`);
          await PreferencesUtil.put(RECORDS_PREFIX + kind + '_corrupt_backup', raw);
          existing = [];
        }
      } catch {
        if (raw && raw.trim().length > 0 && raw !== '[]') {
          Logger.warn(TAG, `ensureSeeded(${kind}): failed to parse legacy presets; backing up before migration`);
          await PreferencesUtil.put(RECORDS_PREFIX + kind + '_corrupt_backup', raw);
        }
        existing = [];
      }
    }

    const existingIds = new Set<string>(existing.map((r) => r.id));
    const merged: VirtualControlPresetRecord[] = [];
    for (const builtin of BUILTIN_KEYS_PRESETS) {
      if (!existingIds.has(builtin.id)) {
        merged.push(builtin);
      }
    }
    for (const rec of existing) {
      merged.push(rec);
    }

    await PreferencesUtil.put(RECORDS_PREFIX + kind, JSON.stringify(merged));
    const activeId = await PreferencesUtil.get<string>(ACTIVE_PREFIX + kind, '');
    if (!activeId || !merged.some((r) => r.id === activeId)) {
      await PreferencesUtil.put(ACTIVE_PREFIX + kind, BUILTIN_KEYS_PRESETS[0].id);
    }
    await PreferencesUtil.put(seededKey, true);
    await PreferencesUtil.put(KEYS_BUILTINS_SEEDED_V2_KEY, true);
  }

  static async list(kind: VirtualControlKind): Promise<VirtualControlPresetRecord[]> {
    await VirtualControlPresetStore.ensureSeeded(kind);
    let raw = '[]';
    try {
      raw = await PreferencesUtil.get<string>(RECORDS_PREFIX + kind, '[]');
      const parsed = JSON.parse(raw) as VirtualControlPresetRecord[];
      if (!Array.isArray(parsed)) {
        Logger.warn(TAG, `list(${kind}): preset list is not an array; backing up corrupt data`);
        if (raw && raw.trim().length > 0) {
          await PreferencesUtil.put(CORRUPT_BACKUP_PREFIX + kind, raw).catch(() => {});
        }
        return kind === 'gamepad' ? BUILTIN_GAMEPAD_PRESETS.slice() : BUILTIN_KEYS_PRESETS.slice();
      }
      const valid: VirtualControlPresetRecord[] = [];
      let skipped = 0;
      for (const item of parsed) {
        if (item && typeof item.id === 'string' && typeof item.name === 'string' && typeof item.data === 'string') {
          if (!VirtualControlPresetStore.isPresetDataValid(kind, item.data)) {
            Logger.warn(TAG, `list(${kind}): preset "${item.name}" (${item.id}) has invalid payload`);
          }
          valid.push(item);
        } else {
          skipped++;
        }
      }
      if (skipped > 0) {
        Logger.warn(TAG, `list(${kind}): skipped ${skipped} malformed preset record(s)`);
      }
      return valid;
    } catch (err) {
      Logger.warn(TAG, `list(${kind}) JSON parse failed: ${(err as Error).message || String(err)}`);
      if (raw && raw.trim().length > 0) {
        await PreferencesUtil.put(CORRUPT_BACKUP_PREFIX + kind, raw).catch(() => {});
      }
      return kind === 'gamepad' ? BUILTIN_GAMEPAD_PRESETS.slice() : BUILTIN_KEYS_PRESETS.slice();
    }
  }

  static async getActiveId(kind: VirtualControlKind): Promise<string> {
    await VirtualControlPresetStore.ensureSeeded(kind);
    return await PreferencesUtil.get<string>(
      ACTIVE_PREFIX + kind,
      kind === 'gamepad' ? BUILTIN_GAMEPAD_PRESETS[0].id : BUILTIN_KEYS_PRESETS[0].id
    );
  }

  static async setActiveId(kind: VirtualControlKind, id: string): Promise<void> {
    await PreferencesUtil.put(ACTIVE_PREFIX + kind, id);
  }

  static async saveAll(kind: VirtualControlKind, records: VirtualControlPresetRecord[]): Promise<void> {
    await PreferencesUtil.put(RECORDS_PREFIX + kind, JSON.stringify(records));
  }

  static async addOrUpdate(kind: VirtualControlKind, name: string, data: string): Promise<VirtualControlPresetRecord> {
    const cleanName = sanitizeName(name);
    const records = await VirtualControlPresetStore.list(kind);
    const existing = records.find((r) => r.name === cleanName);
    if (existing) {
      existing.data = data;
      await VirtualControlPresetStore.saveAll(kind, records);
      return existing;
    }
    const created: VirtualControlPresetRecord = {
      id: `${kind}_${Date.now()}_${Math.floor(Math.random() * 10000)}`,
      name: cleanName,
      data,
    };
    records.push(created);
    await VirtualControlPresetStore.saveAll(kind, records);
    return created;
  }

  static async rename(kind: VirtualControlKind, id: string, newName: string): Promise<boolean> {
    const records = await VirtualControlPresetStore.list(kind);
    const target = records.find((r) => r.id === id);
    if (!target) return false;
    target.name = sanitizeName(newName);
    await VirtualControlPresetStore.saveAll(kind, records);
    return true;
  }

  static async remove(kind: VirtualControlKind, id: string): Promise<boolean> {
    const records = await VirtualControlPresetStore.list(kind);
    const next = records.filter((r) => r.id !== id);
    if (next.length === records.length) return false;
    await VirtualControlPresetStore.saveAll(kind, next);
    const activeId = await VirtualControlPresetStore.getActiveId(kind);
    if (activeId === id) {
      await VirtualControlPresetStore.setActiveId(kind, next.length > 0 ? next[0].id : '');
    }
    return true;
  }

  static async exportJson(kind: VirtualControlKind, presetId?: string): Promise<string> {
    const records = await VirtualControlPresetStore.list(kind);
    const selected = presetId ? records.filter((r) => r.id === presetId) : records;
    const envelope: PresetEnvelope = {
      format: VIRTUAL_CONTROL_PRESET_FORMAT,
      version: VIRTUAL_CONTROL_PRESET_VERSION,
      kind,
      presets: selected.map((r): ExportedPresetItem => {
        const item: ExportedPresetItem = { name: r.name, data: r.data };
        return item;
      }),
    };
    return JSON.stringify(envelope, null, 2);
  }

  static async importJson(kind: VirtualControlKind, jsonText: string): Promise<PresetImportResult> {
    try {
      const raw = JSON.parse(jsonText) as Object;
      if (!raw || typeof raw !== 'object' || Array.isArray(raw)) {
        const fail: PresetImportResult = { ok: false, error: '无效的 JSON 文本', imported: [] };
        return fail;
      }
      const parsed = raw as PresetEnvelope;
      if (parsed.format !== VIRTUAL_CONTROL_PRESET_FORMAT) {
        const fail: PresetImportResult = { ok: false, error: '不是 PiuLink 虚拟控制预设文件', imported: [] };
        return fail;
      }
      if (parsed.version !== VIRTUAL_CONTROL_PRESET_VERSION) {
        const fail: PresetImportResult = { ok: false, error: '不支持的预设文件版本', imported: [] };
        return fail;
      }
      if (parsed.kind !== kind) {
        const fail: PresetImportResult = { ok: false, error: '预设类型不匹配', imported: [] };
        return fail;
      }
      if (!Array.isArray(parsed.presets) || parsed.presets.length === 0 || parsed.presets.length > VIRTUAL_CONTROL_MAX_IMPORT_COUNT) {
        const fail: PresetImportResult = { ok: false, error: '预设数量超出范围', imported: [] };
        return fail;
      }
      const imported: VirtualControlPresetRecord[] = [];
      for (const item of parsed.presets) {
        if (!item || typeof item.name !== 'string' || typeof item.data !== 'string') continue;
        if (item.name.trim().length === 0 || item.data.length === 0) continue;
        if (!VirtualControlPresetStore.isPresetDataValid(kind, item.data)) {
          Logger.warn(TAG, `importJson(${kind}): skipped invalid preset "${item.name}"`);
          continue;
        }
        const rec = await VirtualControlPresetStore.addOrUpdate(kind, item.name, item.data);
        imported.push(rec);
      }
      const result: PresetImportResult = imported.length > 0
        ? { ok: true, imported }
        : { ok: false, error: '没有可导入的有效预设数据', imported: [] };
      return result;
    } catch {
      const fail: PresetImportResult = { ok: false, error: '无效的 JSON 文本', imported: [] };
      return fail;
    }
  }
}
