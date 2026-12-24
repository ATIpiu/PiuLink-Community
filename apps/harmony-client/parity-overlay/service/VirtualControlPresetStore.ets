/*
 * PiuLink for HarmonyOS
 * Persistent preset store aligned with Android VirtualControlPresetStore
 * (format: "piulink-virtual-control-preset", version: 1).
 */
import { PreferencesUtil } from '../utils/PreferencesUtil';
import { Logger } from '../common/Logger';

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

export const VIRTUAL_CONTROL_PRESET_FORMAT = 'piulink-virtual-control-preset';
export const VIRTUAL_CONTROL_PRESET_VERSION = 1;
export const VIRTUAL_CONTROL_MAX_NAME_LENGTH = 24;
export const VIRTUAL_CONTROL_MAX_IMPORT_COUNT = 50;

const RECORDS_PREFIX = 'piulink.virtualControlPresets.records.v1.';
const ACTIVE_PREFIX = 'piulink.virtualControlPresets.active.v1.';
const SEEDED_PREFIX = 'piulink.virtualControlPresets.seeded.v1.';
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
    if (seeded) return;

    if (kind === 'gamepad') {
      await PreferencesUtil.put(RECORDS_PREFIX + kind, JSON.stringify(BUILTIN_GAMEPAD_PRESETS));
      await PreferencesUtil.put(ACTIVE_PREFIX + kind, BUILTIN_GAMEPAD_PRESETS[0].id);
    } else {
      await PreferencesUtil.put(RECORDS_PREFIX + kind, JSON.stringify([]));
    }
    await PreferencesUtil.put(seededKey, true);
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
        return kind === 'gamepad' ? BUILTIN_GAMEPAD_PRESETS.slice() : [];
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
      return kind === 'gamepad' ? BUILTIN_GAMEPAD_PRESETS.slice() : [];
    }
  }

  static async getActiveId(kind: VirtualControlKind): Promise<string> {
    await VirtualControlPresetStore.ensureSeeded(kind);
    return await PreferencesUtil.get<string>(ACTIVE_PREFIX + kind, kind === 'gamepad' ? BUILTIN_GAMEPAD_PRESETS[0].id : '');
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
