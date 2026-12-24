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
 * 电脑数据持久化模块
 *
 * 负责电脑列表的序列化/反序列化、深拷贝、以及旧数据格式兼容处理。
 * 从 ComputerManager 中提取，遵循单一职责原则。
 */
import {
  ComputerInfo,
  ComputerState,
  PairState,
  ComputerInfoBuilder,
  isLoopbackAddress
} from '../model/ComputerInfo';
import { PreferencesUtil } from '../utils/PreferencesUtil';
import { NvHttp } from './streaming/NvHttp';
import { parseAddressAndPort } from '../utils/NetHelper';
import { deduplicateComputers, isDiscoveredUuid } from './network/ComputerNetworkPolicy';
import { SettingsBackupService } from './SettingsBackupService';
import { Logger } from '../common/Logger';

// =============================================================================
// 类型定义
// =============================================================================

/**
 * 持久化存储的电脑数据格式
 */
interface SavedComputerData {
  uuid: string;
  name: string;
  address: string;
  localAddress: string;
  remoteAddress: string;
  manualAddress?: string;
  ipv6Address?: string;
  preferredAddress?: string;
  macAddress: string;
  serverCert: string;
  pairState: string;
  runningGameId: number;
  boxArtUrl?: string;
  httpPort?: number;
  httpsPort?: number;
  companionPort?: number;
  inviteLink?: string;
  lastSeenAt?: number;
}

/** 持久化存储键名 */
const STORAGE_KEY = 'saved_computers';
/** 损坏数据备份键名（避免下一次 saveComputers 静默覆盖原始数据） */
const CORRUPT_BACKUP_KEY = 'saved_computers_corrupt_backup';
const MAX_SAVED_COMPUTERS = 128;
const MAX_HOST_FIELD_LEN = 256;
const MAX_URL_FIELD_LEN = 2048;
const MAX_CERT_FIELD_LEN = 16384;

function boundedStr(raw: Object | undefined, maxLen: number): string {
  if (typeof raw !== 'string') return '';
  return raw.length > maxLen ? raw.substring(0, maxLen) : raw;
}

// =============================================================================
// ComputerPersistence
// =============================================================================

/**
 * 电脑数据持久化工具类
 *
 * 提供纯静态方法，无内部状态：
 * - 深拷贝 ComputerInfo
 * - 保存 / 加载电脑列表（Preferences）
 * - 兼容旧版数据格式（配对状态字符串、地址中嵌入端口等）
 */
export class ComputerPersistence {

  // ---------------------------------------------------------------------------
  // 深拷贝
  // ---------------------------------------------------------------------------

  /**
   * 深拷贝电脑对象，确保 ArkUI @State 能检测到变化
   */
  static cloneComputer(computer: ComputerInfo): ComputerInfo {
    return {
      uuid: computer.uuid,
      name: computer.name,
      address: computer.address,
      localAddress: computer.localAddress,
      remoteAddress: computer.remoteAddress,
      manualAddress: computer.manualAddress,
      ipv6Address: computer.ipv6Address,
      preferredAddress: computer.preferredAddress,
      macAddress: computer.macAddress,
      state: computer.state,
      pairState: computer.pairState,
      runningGameId: computer.runningGameId,
      serverCert: computer.serverCert,
      pairName: computer.pairName,
      gpuType: computer.gpuType,
      maxSupportedResolution: {
        width: computer.maxSupportedResolution.width,
        height: computer.maxSupportedResolution.height
      },
      isNvidiaSoftware: computer.isNvidiaSoftware,
      boxArtUrl: computer.boxArtUrl,
      httpPort: computer.httpPort,
      httpsPort: computer.httpsPort,
      companionPort: computer.companionPort,
      inviteLink: computer.inviteLink,
      lastSeenAt: computer.lastSeenAt
    };
  }

  // ---------------------------------------------------------------------------
  // 保存
  // ---------------------------------------------------------------------------

  /**
   * 保存电脑列表到持久化存储
   */
  static async saveComputers(computers: Map<string, ComputerInfo>): Promise<void> {
    try {
      const persistable: ComputerInfo[] = [];
      computers.forEach((computer) => {
        // 永不持久化未确认的 discovered-* 临时条目
        if (isDiscoveredUuid(computer.uuid)) {
          return;
        }
        persistable.push(ComputerPersistence.cloneComputer(computer));
      });

      const deduped = deduplicateComputers(persistable);
      const computerList: SavedComputerData[] = [];
      for (const computer of deduped) {
        if (isDiscoveredUuid(computer.uuid)) {
          continue;
        }
        let pairStateStr: string = 'NOT_PAIRED';
        if (computer.pairState === PairState.PAIRED) {
          pairStateStr = 'PAIRED';
        } else if (computer.pairState === PairState.PIN_WRONG) {
          pairStateStr = 'PIN_WRONG';
        } else if (computer.pairState === PairState.FAILED) {
          pairStateStr = 'FAILED';
        }

        const savedData: SavedComputerData = {
          uuid: computer.uuid,
          name: computer.name,
          address: computer.address,
          localAddress: computer.localAddress,
          remoteAddress: computer.remoteAddress,
          manualAddress: computer.manualAddress,
          ipv6Address: computer.ipv6Address,
          preferredAddress: computer.preferredAddress,
          macAddress: computer.macAddress,
          serverCert: computer.serverCert,
          pairState: pairStateStr,
          runningGameId: computer.runningGameId,
          boxArtUrl: computer.boxArtUrl || '',
          httpPort: computer.httpPort,
          httpsPort: computer.httpsPort,
          companionPort: computer.companionPort,
          inviteLink: computer.inviteLink,
          lastSeenAt: computer.lastSeenAt
        };
        computerList.push(savedData);
      }

      await PreferencesUtil.put(STORAGE_KEY, JSON.stringify(computerList));
      SettingsBackupService.scheduleAutoSave();
      Logger.info('ComputerPersistence', `ComputerPersistence: 保存 ${computerList.length} 台电脑`);
    } catch (err) {
      Logger.error('ComputerPersistence', 'ComputerPersistence: 保存电脑列表失败', err);
    }
  }

  // ---------------------------------------------------------------------------
  // 加载
  // ---------------------------------------------------------------------------

  private static async backupCorruptBlob(rawJson: string): Promise<void> {
    try {
      await PreferencesUtil.put(CORRUPT_BACKUP_KEY, rawJson);
      Logger.warn('ComputerPersistence', `ComputerPersistence: 已备份异常的电脑持久化数据到 ${CORRUPT_BACKUP_KEY} (len=${rawJson.length})`);
    } catch (backupErr) {
      Logger.error('ComputerPersistence', 'ComputerPersistence: 备份异常持久化数据失败', backupErr);
    }
  }

  /**
   * 从持久化存储加载电脑列表
   */
  static async loadComputers(): Promise<Map<string, ComputerInfo>> {
    const computers = new Map<string, ComputerInfo>();

    let savedJson = '';
    try {
      savedJson = await PreferencesUtil.get<string>(STORAGE_KEY, '');
      if (!savedJson) {
        Logger.info('ComputerPersistence', 'ComputerPersistence: 没有保存的电脑');
        return computers;
      }

      let parsed: Object;
      try {
        parsed = JSON.parse(savedJson) as Object;
      } catch (parseErr) {
        Logger.error('ComputerPersistence', 'ComputerPersistence: 解析电脑列表 JSON 失败', parseErr);
        await ComputerPersistence.backupCorruptBlob(savedJson);
        return computers;
      }

      if (!Array.isArray(parsed)) {
        Logger.error('ComputerPersistence', 'ComputerPersistence: 电脑列表持久化数据不是数组');
        await ComputerPersistence.backupCorruptBlob(savedJson);
        return computers;
      }

      const rawList = parsed as SavedComputerData[];
      const rawCount = rawList.length;
      if (rawCount > MAX_SAVED_COMPUTERS) {
        Logger.warn('ComputerPersistence', `ComputerPersistence: 电脑数量 (${rawCount}) 超出上限 ${MAX_SAVED_COMPUTERS}，截断保留前 ${MAX_SAVED_COMPUTERS} 条`);
      }
      const computerList = rawCount > MAX_SAVED_COMPUTERS ? rawList.slice(0, MAX_SAVED_COMPUTERS) : rawList;
      Logger.info('ComputerPersistence', `ComputerPersistence: 解析到 ${computerList.length} 台电脑`);

      const loadedList: ComputerInfo[] = [];
      let skippedCount = 0;
      for (const saved of computerList) {
        try {
          if (!saved || typeof saved !== 'object' || typeof saved.uuid !== 'string' ||
              saved.uuid.trim().length === 0 || saved.uuid.length > MAX_HOST_FIELD_LEN) {
            skippedCount++;
            Logger.warn('ComputerPersistence', 'ComputerPersistence: 跳过无效的电脑条目（缺少或过长 uuid）');
            continue;
          }

          const safeName = boundedStr(saved.name as Object, MAX_HOST_FIELD_LEN);
          // 解析配对状态（兼容旧格式数字字符串 "1" 和新格式 "PAIRED"）
          const pairState = ComputerPersistence.parsePairState(boundedStr(saved.pairState as Object, 32));

          // 兼容旧数据：从地址中提取端口
          let httpPort = saved.httpPort;
          let addressHost = boundedStr(saved.address as Object, MAX_HOST_FIELD_LEN);
          if (!httpPort && addressHost) {
            const parsedAddr = parseAddressAndPort(addressHost);
            if (parsedAddr.port && parsedAddr.port !== NvHttp.DEFAULT_HTTP_PORT) {
              httpPort = parsedAddr.port;
              addressHost = parsedAddr.host;
            }
          }

          const safeServerCert = boundedStr(saved.serverCert as Object, MAX_CERT_FIELD_LEN);
          Logger.info('ComputerPersistence', `ComputerPersistence: 加载 ${safeName} (pairState=${pairState}, httpPort=${httpPort}, cert=${safeServerCert ? '有' : '无'})`);

          // 过滤持久化中遗留的回环地址（127.x / ::1 / localhost）
          const rawLocalAddr = boundedStr(saved.localAddress as Object, MAX_HOST_FIELD_LEN);
          const cleanLocalAddr = (rawLocalAddr && !isLoopbackAddress(rawLocalAddr))
            ? rawLocalAddr : '';
          const cleanAddressHost = (addressHost && !isLoopbackAddress(addressHost))
            ? addressHost : '';
          const rawManualAddr = boundedStr(saved.manualAddress as Object, MAX_HOST_FIELD_LEN);
          const cleanManualAddr = (rawManualAddr && !isLoopbackAddress(rawManualAddr))
            ? rawManualAddr : undefined;
          const rawIpv6 = boundedStr(saved.ipv6Address as Object, MAX_HOST_FIELD_LEN);
          const rawPreferred = boundedStr(saved.preferredAddress as Object, MAX_HOST_FIELD_LEN);
          const rawInvite = boundedStr(saved.inviteLink as Object, MAX_URL_FIELD_LEN);
          const computer = new ComputerInfoBuilder()
            .setUuid(saved.uuid.trim())
            .setName(safeName)
            .setAddress(cleanAddressHost || addressHost)
            .setLocalAddress(cleanLocalAddr || cleanAddressHost)
            .setRemoteAddress(boundedStr(saved.remoteAddress as Object, MAX_HOST_FIELD_LEN))
            .setManualAddress(cleanManualAddr)
            .setIpv6Address(rawIpv6 || undefined)
            .setPreferredAddress(rawPreferred || undefined)
            .setMacAddress(boundedStr(saved.macAddress as Object, 64))
            .setServerCert(safeServerCert)
            .setState(ComputerState.UNKNOWN)
            .setPairState(pairState)
            .setRunningGameId(typeof saved.runningGameId === 'number' && Number.isFinite(saved.runningGameId) ? saved.runningGameId : 0)
            .setBoxArtUrl(boundedStr(saved.boxArtUrl as Object, MAX_URL_FIELD_LEN))
            .setHttpPort(httpPort)
            .setHttpsPort(saved.httpsPort)
            .setCompanionPort(saved.companionPort)
            .setInviteLink(rawInvite || undefined)
            .setLastSeenAt(saved.lastSeenAt)
            .build();

          loadedList.push(computer);
        } catch (entryErr) {
          skippedCount++;
          Logger.warn('ComputerPersistence', 'ComputerPersistence: 跳过解析失败的电脑条目', entryErr);
        }
      }

      if (skippedCount > 0) {
        await ComputerPersistence.backupCorruptBlob(savedJson);
      }

      // 启动时折叠历史遗留的重复条目（同名/同证书/大小写 UUID 差异/临时 discovered-*）
      const deduped = deduplicateComputers(loadedList).filter(c => !isDiscoveredUuid(c.uuid));
      for (const computer of deduped) {
        computers.set(computer.uuid, computer);
      }

      if (skippedCount === 0 && deduped.length < rawCount) {
        Logger.info('ComputerPersistence', `ComputerPersistence: 启动去重折叠 ${rawCount} -> ${deduped.length} 台电脑，立即回写持久化`);
        await ComputerPersistence.saveComputers(computers);
      }

      Logger.info('ComputerPersistence', `ComputerPersistence: 加载完成，共 ${computers.size} 台电脑`);
    } catch (err) {
      Logger.error('ComputerPersistence', 'ComputerPersistence: 加载电脑列表失败', err);
      if (savedJson) {
        await ComputerPersistence.backupCorruptBlob(savedJson);
      }
    }

    return computers;
  }

  // ---------------------------------------------------------------------------
  // 兼容性工具
  // ---------------------------------------------------------------------------

  /**
   * 解析配对状态字符串（兼容旧版数字格式和新版字符串格式）
   */
  static parsePairState(stateStr: string): PairState {
    if (stateStr === 'PAIRED' || stateStr === '1') return PairState.PAIRED;
    if (stateStr === 'FAILED' || stateStr === '3') return PairState.FAILED;
    if (stateStr === 'PIN_WRONG' || stateStr === '2') return PairState.PIN_WRONG;
    return PairState.NOT_PAIRED;
  }
}
