/*
 * Moonlight for HarmonyOS
 * Copyright (C) 2024-2025 Moonlight/AlkaidLab
 *
 * This program is free software: you can redistribute it and/or modify
 * it under the terms of the GNU General Public License as published by
 * the Free Software Foundation, either version 3 of the License, or
 * (at your option) any later version.
 */

import {
  AddressHolder,
  ComputerInfo,
  ComputerState,
  PairState,
  normalizeUuid,
  isGenericHostName,
  isLoopbackAddress
} from '../../model/ComputerInfo';
import { isLoopbackIPv4, parseAddressAndPort } from '../../utils/NetHelper';

export enum ServerIdentityDisposition {
  MATCH = 0,
  RECONCILE_DISCOVERED = 1,
  MISSING = 2,
  MISMATCH = 3
}

export interface AddressCollectionOptions {
  includePreferred?: boolean;
  excludeLoopbackIPv4?: boolean;
}

/** 对服务器返回的 UUID 做无副作用分类（大小写不敏感）。 */
export function classifyServerIdentity(
  computerUuid: string,
  serverUniqueId: string | undefined | null
): ServerIdentityDisposition {
  const normalizedServer = normalizeUuid(serverUniqueId);
  if (!normalizedServer) {
    return ServerIdentityDisposition.MISSING;
  }
  const normalizedComputer = normalizeUuid(computerUuid);
  if (normalizedComputer === normalizedServer) {
    return ServerIdentityDisposition.MATCH;
  }
  if (normalizedComputer.startsWith('discovered-')) {
    return ServerIdentityDisposition.RECONCILE_DISCOVERED;
  }
  return ServerIdentityDisposition.MISMATCH;
}

const ZERO_MAC_ADDRESS = '00:00:00:00:00:00';

/** 判断是否为 mDNS 未确认的临时 discovered-* UUID */
export function isDiscoveredUuid(uuid: string | undefined | null): boolean {
  return normalizeUuid(uuid).startsWith('discovered-');
}

function normalizeServerCert(cert: string | undefined | null): string {
  if (!cert) {
    return '';
  }
  return cert
    .replace(/-----BEGIN CERTIFICATE-----/g, '')
    .replace(/-----END CERTIFICATE-----/g, '')
    .replace(/\s+/g, '');
}

function isPairedEntry(c: ComputerInfo): boolean {
  return c.pairState === PairState.PAIRED || normalizeServerCert(c.serverCert).length > 0;
}

function normalizeNonLoopbackHost(address: string | undefined | null): string {
  if (!address) {
    return '';
  }
  const host = parseAddressAndPort(address).host.trim().toLowerCase();
  if (!host || isLoopbackAddress(host)) {
    return '';
  }
  return host;
}

function collectNonLoopbackPrimaryHosts(c: ComputerInfo): Set<string> {
  const hosts = new Set<string>();
  const localHost = normalizeNonLoopbackHost(c.localAddress);
  if (localHost) {
    hosts.add(localHost);
  }
  const activeHost = normalizeNonLoopbackHost(c.address);
  if (activeHost) {
    hosts.add(activeHost);
  }
  const manualHost = normalizeNonLoopbackHost(c.manualAddress);
  if (manualHost) {
    hosts.add(manualHost);
  }
  return hosts;
}

function sharesNonLoopbackPrimaryAddress(a: ComputerInfo, b: ComputerInfo): boolean {
  const hostsA = collectNonLoopbackPrimaryHosts(a);
  if (hostsA.size === 0) {
    return false;
  }
  const hostsB = collectNonLoopbackPrimaryHosts(b);
  let matched = false;
  hostsA.forEach((h: string) => {
    if (hostsB.has(h)) {
      matched = true;
    }
  });
  return matched;
}

/**
 * 比较两条电脑记录的优先级（>0 表示 a 优先，<0 表示 b 优先，0 表示相等）。
 * 优先级：已配对 > 在线 > 非 discovered-* UUID > 更高 lastSeenAt。
 */
export function compareComputerPriority(a: ComputerInfo, b: ComputerInfo): number {
  const pairedDiff = (isPairedEntry(a) ? 1 : 0) - (isPairedEntry(b) ? 1 : 0);
  if (pairedDiff !== 0) {
    return pairedDiff;
  }
  const onlineDiff = (a.state === ComputerState.ONLINE ? 1 : 0) - (b.state === ComputerState.ONLINE ? 1 : 0);
  if (onlineDiff !== 0) {
    return onlineDiff;
  }
  const realUuidDiff = (isDiscoveredUuid(a.uuid) ? 0 : 1) - (isDiscoveredUuid(b.uuid) ? 0 : 1);
  if (realUuidDiff !== 0) {
    return realUuidDiff;
  }
  return (a.lastSeenAt || 0) - (b.lastSeenAt || 0);
}

function pickNonLoopback(primary: string | undefined, fallback: string | undefined): string {
  if (primary && !isLoopbackAddress(primary)) {
    return primary;
  }
  if (fallback && !isLoopbackAddress(fallback)) {
    return fallback;
  }
  return '';
}

function isValidMac(mac: string | undefined): boolean {
  return !!mac && mac.trim().length > 0 && mac.trim() !== ZERO_MAC_ADDRESS;
}

/**
 * 将 loser 的有效信息合并到 winner 中（原地更新 winner 并返回 winner）。
 * 保留 serverCert、pairState、companionPort、inviteLink、非回环地址、macAddress、boxArtUrl 等。
 */
export function mergeComputerEntries(winner: ComputerInfo, loser: ComputerInfo): ComputerInfo {
  // 若 winner 仍是临时 discovered-* 而 loser 有真实 UUID，采用真实 UUID
  if (isDiscoveredUuid(winner.uuid) && loser.uuid && !isDiscoveredUuid(loser.uuid)) {
    winner.uuid = loser.uuid;
  }

  // 名称：优先保留非泛用名称
  if (isGenericHostName(winner.name) && !isGenericHostName(loser.name)) {
    winner.name = loser.name;
  } else if (!winner.name && loser.name) {
    winner.name = loser.name;
  }

  // 证书与配对状态
  if (!winner.serverCert && loser.serverCert) {
    winner.serverCert = loser.serverCert;
  }
  if (isPairedEntry(winner) || isPairedEntry(loser)) {
    winner.pairState = PairState.PAIRED;
  }
  if (!winner.pairName && loser.pairName) {
    winner.pairName = loser.pairName;
  }

  // 端口与邀请链接
  if ((!winner.companionPort || winner.companionPort <= 0) && loser.companionPort && loser.companionPort > 0) {
    winner.companionPort = loser.companionPort;
  }
  if (!winner.inviteLink && loser.inviteLink) {
    winner.inviteLink = loser.inviteLink;
  }
  if (!winner.httpPort && loser.httpPort) {
    winner.httpPort = loser.httpPort;
  }
  if (!winner.httpsPort && loser.httpsPort) {
    winner.httpsPort = loser.httpsPort;
  }

  // 地址：优先非回环地址
  const bestAddr = pickNonLoopback(winner.address, loser.address);
  if (bestAddr) {
    winner.address = bestAddr;
  } else if (!winner.address && loser.address) {
    winner.address = loser.address;
  }
  const bestLocal = pickNonLoopback(winner.localAddress, loser.localAddress);
  winner.localAddress = bestLocal;
  const bestManual = pickNonLoopback(winner.manualAddress, loser.manualAddress);
  winner.manualAddress = bestManual || undefined;
  if (!winner.remoteAddress && loser.remoteAddress) {
    winner.remoteAddress = loser.remoteAddress;
  }
  if (!winner.ipv6Address && loser.ipv6Address) {
    winner.ipv6Address = loser.ipv6Address;
  }
  const bestPreferred = pickNonLoopback(winner.preferredAddress, loser.preferredAddress);
  winner.preferredAddress = bestPreferred || undefined;

  // MAC / 封面 / GPU / 运行状态 / 最近可见时间
  if (!isValidMac(winner.macAddress) && isValidMac(loser.macAddress)) {
    winner.macAddress = loser.macAddress;
  }
  if (!winner.boxArtUrl && loser.boxArtUrl) {
    winner.boxArtUrl = loser.boxArtUrl;
  }
  if (!winner.gpuType && loser.gpuType) {
    winner.gpuType = loser.gpuType;
  }
  if (winner.state !== ComputerState.ONLINE && loser.state === ComputerState.ONLINE) {
    winner.state = ComputerState.ONLINE;
    winner.runningGameId = loser.runningGameId;
  } else if (!winner.runningGameId && loser.runningGameId) {
    winner.runningGameId = loser.runningGameId;
  }
  const maxSeen = Math.max(winner.lastSeenAt || 0, loser.lastSeenAt || 0);
  if (maxSeen > 0) {
    winner.lastSeenAt = maxSeen;
  }

  return winner;
}

function hasConflictingStrongIdentity(a: ComputerInfo, b: ComputerInfo): boolean {
  const uuidA = normalizeUuid(a.uuid);
  const uuidB = normalizeUuid(b.uuid);
  if (uuidA && uuidB && !isDiscoveredUuid(uuidA) && !isDiscoveredUuid(uuidB) && uuidA !== uuidB) {
    return true;
  }
  const certA = normalizeServerCert(a.serverCert);
  const certB = normalizeServerCert(b.serverCert);
  if (certA && certB && certA !== certB) {
    return true;
  }
  return false;
}

function findMatchingIndex(result: ComputerInfo[], candidate: ComputerInfo): number {
  const candUuid = normalizeUuid(candidate.uuid);
  if (candUuid) {
    for (let i = 0; i < result.length; i++) {
      if (normalizeUuid(result[i].uuid) === candUuid) {
        return i;
      }
    }
  }

  const candCert = normalizeServerCert(candidate.serverCert);
  if (candCert) {
    for (let i = 0; i < result.length; i++) {
      const existingCert = normalizeServerCert(result[i].serverCert);
      if (existingCert && existingCert === candCert && !hasConflictingStrongIdentity(result[i], candidate)) {
        return i;
      }
    }
  }

  // Only reconcile temporary mDNS discovered-* placeholders by shared non-loopback address,
  // never collapsing two distinct hosts solely because they share a display name or DHCP IP.
  const candDiscovered = isDiscoveredUuid(candidate.uuid);
  for (let i = 0; i < result.length; i++) {
    if (
      (candDiscovered || isDiscoveredUuid(result[i].uuid)) &&
      !hasConflictingStrongIdentity(result[i], candidate) &&
      sharesNonLoopbackPrimaryAddress(result[i], candidate)
    ) {
      return i;
    }
  }

  return -1;
}

/**
 * 规范化主机列表去重（仅按强身份匹配：normalized uuid -> normalized serverCert ->
 * 临时 discovered-* 占位条目与共享非回环地址；不按同名折叠独立设备）。
 */
export function deduplicateComputers(list: ComputerInfo[]): ComputerInfo[] {
  const result: ComputerInfo[] = [];

  for (let i = 0; i < list.length; i++) {
    const candidate = list[i];
    const matchIdx = findMatchingIndex(result, candidate);
    if (matchIdx < 0) {
      result.push(candidate);
      continue;
    }

    const existing = result[matchIdx];
    const winner = compareComputerPriority(existing, candidate) >= 0 ? existing : candidate;
    const loser = winner === existing ? candidate : existing;
    result[matchIdx] = mergeComputerEntries(winner, loser);

    // 合并后若获得了新的 uuid/cert/name，顺带向后检查是否还能与已有条目合并
    let mergedIdx = matchIdx;
    for (let j = result.length - 1; j >= 0; j--) {
      if (j === mergedIdx) {
        continue;
      }
      const other = result[j];
      const probeList: ComputerInfo[] = [other];
      if (findMatchingIndex(probeList, result[mergedIdx]) === 0) {
        const w = compareComputerPriority(result[mergedIdx], other) >= 0 ? result[mergedIdx] : other;
        const l = w === result[mergedIdx] ? other : result[mergedIdx];
        result[mergedIdx] = mergeComputerEntries(w, l);
        result.splice(j, 1);
        if (j < mergedIdx) {
          mergedIdx--;
        }
      }
    }
  }

  return result;
}

/**
 * 收集电脑的已知地址并保持稳定顺序。
 * 状态轮询使用默认选项；诊断可额外包含锁定地址并过滤回环 IPv4。
 */
export function collectKnownAddresses(
  computer: AddressHolder,
  options?: AddressCollectionOptions
): string[] {
  const addresses = new Set<string>();
  const add = (address: string | undefined): void => {
    if (!address) return;
    if (options?.excludeLoopbackIPv4 && isLoopbackIPv4(address)) return;
    addresses.add(address);
  };

  if (options?.includePreferred) {
    add(computer.preferredAddress);
  }
  add(computer.manualAddress);
  add(computer.address);
  add(computer.localAddress);
  add(computer.remoteAddress);
  add(computer.ipv6Address);
  return Array.from(addresses);
}
