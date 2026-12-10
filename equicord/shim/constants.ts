// SPDX-License-Identifier: GPL-3.0-or-later
// @utils/constants: Devs roster + a few constants. We don't ship the real roster, so Devs
// resolves any name to a name-only author stub (see runtime.Devs).

export { Devs, EquicordDevs } from "./runtime";

export const Margins = {
  top8: "",
  top16: "",
  top20: "",
  bottom8: "",
  bottom16: "",
  bottom20: "",
  left8: "",
  right8: "",
};

export const SUPPORT_CHANNEL_ID = "0";
export const VENCORD_GUILD_ID = "0";
export const EQUICORD_GUILD_ID = "0";
export const DONOR_ROLE_ID = "0";
export const CONTRIB_ROLE_ID = "0";

// Lists plugins spread or search (support-channel guards); empty, as none apply on Phoenix.
export const SUPPORT_CHANNEL_IDS: string[] = [];
export const VC_SUPPORT_CHANNEL_IDS: string[] = [];
export const GUILD_IDS: string[] = [];
