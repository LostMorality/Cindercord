// SPDX-License-Identifier: GPL-3.0-or-later
// @api/PluginManager. Each built Equicord plugin is its own pu plugin, and a bundle cannot see
// which others are on, so the only plugin known to be enabled is this bundle's own (once its
// definePlugin ran). Sibling plugins linked as source are not running here.

import { runningPluginName } from "./runtime";

export function isPluginEnabled(name: string): boolean {
  const own = runningPluginName();
  return !!own && name === own;
}

export function isPluginRequired(_name: string): boolean {
  return false;
}

export const plugins: Record<string, unknown> = {};
