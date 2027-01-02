import { PreferencesUtil } from '../utils/PreferencesUtil';
import { Logger } from '../common/Logger';
import { ToastQueue } from '../utils/ToastQueue';

const SETTINGS_KEY: string = 'piulink.hardware.keyboardMappings';
const CORRUPT_BACKUP_KEY: string = 'piulink.hardware.keyboardMappings.corruptBackup';

export class KeyOption {
  code: number;
  label: string;

  constructor(code: number, label: string) {
    this.code = code;
    this.label = label;
  }
}
export class KeyPair {
  from: number;
  to: number;

  constructor(from: number, to: number) {
    this.from = from;
    this.to = to;
  }
}
export class MappedKeyboardEvent {
  key: number;
  modifiers: number;
  send: boolean;

  constructor(key: number, modifiers: number, send: boolean) {
    this.key = key;
    this.modifiers = modifiers;
    this.send = send;
  }
}

export type KeyMappingsLoadStatus = 'ok' | 'empty' | 'corrupt' | 'io_error';

export class KeyMappingsLoadResult {
  status: KeyMappingsLoadStatus;
  rows: KeyPair[];
  errorMessage: string;
  backupSaved: boolean;

  constructor(
    status: KeyMappingsLoadStatus,
    rows: KeyPair[],
    errorMessage: string = '',
    backupSaved: boolean = false
  ) {
    this.status = status;
    this.rows = rows;
    this.errorMessage = errorMessage;
    this.backupSaved = backupSaved;
  }
}

async function backupCorruptKeyMappings(raw: string): Promise<boolean> {
  if (!raw || raw.trim().length === 0) {
    return false;
  }
  try {
    await PreferencesUtil.put(CORRUPT_BACKUP_KEY, raw);
    return true;
  } catch (backupErr) {
    Logger.warn('KeyMappings', `Failed to back up corrupt mappings: ${(backupErr as Error)?.message ?? backupErr}`);
    return false;
  }
}

export async function loadKeyMappingsResult(): Promise<KeyMappingsLoadResult> {
  let raw = '';
  try {
    raw = await PreferencesUtil.get<string>(SETTINGS_KEY, '');
  } catch (error) {
    const message = (error as Error)?.message ?? String(error);
    Logger.warn('KeyMappings', `loadKeyMappings I/O read failed: ${message}`);
    ToastQueue.show({ message: '自定义键位映射读取失败，请重试', duration: 2500 });
    return new KeyMappingsLoadResult('io_error', [], message, false);
  }

  if (typeof raw !== 'string') {
    const serialized = String(raw ?? '');
    const backupSaved = await backupCorruptKeyMappings(serialized);
    Logger.warn('KeyMappings', `loadKeyMappings: stored value is not a string; backupSaved=${backupSaved}`);
    ToastQueue.show({
      message: backupSaved
        ? '自定义键位映射配置异常，已保留原始备份'
        : '自定义键位映射配置异常，备份保存失败，已禁止覆盖保存',
      duration: 2500
    });
    return new KeyMappingsLoadResult('corrupt', [], 'stored value is not a string', backupSaved);
  }

  if (raw.trim().length === 0) {
    return new KeyMappingsLoadResult('empty', [], '', false);
  }

  try {
    const parsed = JSON.parse(raw) as Object;
    if (!Array.isArray(parsed)) {
      const backupSaved = await backupCorruptKeyMappings(raw);
      Logger.warn('KeyMappings', `loadKeyMappings: stored value is not an array; backupSaved=${backupSaved}`);
      ToastQueue.show({
        message: backupSaved
          ? '自定义键位映射配置异常，已保留原始备份'
          : '自定义键位映射配置异常，备份保存失败，已禁止覆盖保存',
        duration: 2500
      });
      return new KeyMappingsLoadResult('corrupt', [], 'stored value is not an array', backupSaved);
    }
    const rows = parsed as KeyPair[];
    const seenFrom = new Set<number>();
    const valid: KeyPair[] = [];
    for (let i = 0; i < rows.length; i++) {
      const row = rows[i];
      if (!row || typeof row !== 'object') continue;
      if (Number.isInteger(row.from) && row.from > 0 && row.from < 256 &&
          Number.isInteger(row.to) && row.to > 0 && row.to < 256 &&
          row.from !== row.to && !seenFrom.has(row.from)) {
        seenFrom.add(row.from);
        valid.push(new KeyPair(row.from, row.to));
      }
    }
    return new KeyMappingsLoadResult('ok', valid, '', false);
  } catch (error) {
    const message = (error as Error)?.message ?? String(error);
    const backupSaved = await backupCorruptKeyMappings(raw);
    Logger.warn('KeyMappings', `loadKeyMappings JSON parse failed: ${message}; backupSaved=${backupSaved}`);
    ToastQueue.show({
      message: backupSaved
        ? '自定义键位映射配置已损坏，已保留原始备份'
        : '自定义键位映射配置已损坏，备份保存失败，已禁止覆盖保存',
      duration: 2500
    });
    return new KeyMappingsLoadResult('corrupt', [], message, backupSaved);
  }
}

export async function loadKeyMappings(): Promise<KeyPair[]> {
  const result = await loadKeyMappingsResult();
  return result.rows;
}

export async function saveKeyMappings(rows: KeyPair[]): Promise<void> {
  await PreferencesUtil.put(SETTINGS_KEY, JSON.stringify(rows));
}

function modifierFor(key: number): number {
  switch (key) {
    case 0x10: case 0xa0: case 0xa1: return 1;
    case 0x11: case 0xa2: case 0xa3: return 2;
    case 0x12: case 0xa4: case 0xa5: return 4;
    case 0x5b: case 0x5c: return 8;
    default: return 0;
  }
}

export class KeyboardMappingSession {
  private destinations: Map<number, number> = new Map();
  private held: Map<number, number> = new Map();
  private owners: Map<number, number> = new Map();

  constructor(rows: KeyPair[]) {
    rows.forEach((row: KeyPair) => this.destinations.set(row.from, row.to));
  }

  clearHeld(): void {
    this.held.clear();
    this.owners.clear();
  }

  translate(source: number, down: boolean, modifiers: number): MappedKeyboardEvent {
    if (this.destinations.size === 0) return new MappedKeyboardEvent(source, modifiers, true);
    const previous = this.held.get(source);
    if (!down && previous === undefined) return new MappedKeyboardEvent(source, modifiers, false);
    const target = previous ?? this.destinations.get(source) ?? source;
    const owners = this.owners.get(target) ?? 0;
    const repeat = down && previous !== undefined;
    if (down && !repeat) {
      this.held.set(source, target);
      this.owners.set(target, owners + 1);
    } else if (!down) {
      this.held.delete(source);
      if (owners <= 1) {
        this.owners.delete(target);
      } else {
        this.owners.set(target, owners - 1);
      }
    }
    let physical: number = modifierFor(source);
    let remote: number = 0;
    this.held.forEach((to: number, from: number) => {
      physical |= modifierFor(from);
      remote |= modifierFor(to);
    });
    // The native bridge derives the extended-key flag from the destination.
    const flags = source === target ? modifiers : (modifiers & ~0x10);
    return new MappedKeyboardEvent(target, (flags & ~physical) | remote, repeat || (down ? owners === 0 : owners === 1));
  }
}
