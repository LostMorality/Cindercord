// SPDX-License-Identifier: GPL-3.0-or-later
// @api/UserSettings: Discord's protobuf-backed account settings. Reading the few Phoenix knows
// (your status, from the live presence) works; changing them is the settings-proto shim
// (PORT-PLAN 2.1 #12), which is not built yet, so updateSetting logs once and does nothing.

import { PresenceStore, UserStore } from "./stores";

const warned = new Set<string>();

function read(group: string, name: string): unknown {
  if (group === "status" && name === "status") {
    const me = UserStore.getCurrentUser()?.id;
    return me ? PresenceStore.getStatus(me) : undefined;
  }
  return undefined;
}

export interface UserSettingDefinition<T> {
  getSetting(): T;
  updateSetting(value: T | ((old: T) => T)): Promise<void>;
  useSetting(): T;
  userSettingsAPIGroup: string;
  userSettingsAPIName: string;
}

export function getUserSetting<T = unknown>(group: string, name: string): UserSettingDefinition<T> {
  const key = `${group}.${name}`;
  return {
    userSettingsAPIGroup: group,
    userSettingsAPIName: name,
    getSetting: () => read(group, name) as T,
    useSetting: () => read(group, name) as T,
    async updateSetting() {
      if (warned.has(key)) return;
      warned.add(key);
      phoenix.log.warn(`[UserSettings] changing ${key} is not supported on Phoenix yet`);
    },
  };
}

export function getUserSettingLazy<T = unknown>(group: string, name: string): UserSettingDefinition<T> {
  return getUserSetting<T>(group, name);
}

export const UserSettings: Record<string, unknown> = {};
