//! High-level `.theme.css` palette aliases expanded into Discord Mana semantic
//! token families, aware of dark vs light lightness direction and WCAG contrast.

use std::collections::BTreeMap;

use crate::{
   color::{
      Color,
      parse_css_color,
   },
   css::{
      LINKS,
      PAGE_BACKGROUND,
      ThemeMode,
   },
};

/// Non-color control variables that must never be passed as Mana color tokens.
pub(crate) fn is_control_var(name: &str) -> bool {
   matches!(
      name,
      "--radius-scale"
         | "--background-image"
         | "--background-filter"
         | "--background-position"
         | "--background-size"
         | "--background-attachment"
         | "--background-shading-percent"
         | "--main-font"
         | "--code-font"
         | "--font"
         | "--colors"
         | "--background-image-url"
         | "--app-bg"
         | PAGE_BACKGROUND
   )
}

/// High-level shorthand aliases that expand to semantic families rather than
/// naming a Mana token directly.
fn is_alias_only(name: &str) -> bool {
   matches!(
      name,
      "--bg-1"
         | "--bg-2"
         | "--bg-3"
         | "--bg-4"
         | "--bg-tertiary"
         | "--bg-secondary"
         | "--bg-primary"
         | "--bg-elevated"
         | "--accent-color"
         | "--accent"
         | "--accent-1"
         | "--accent-2"
         | "--accent-3"
         | "--accent-4"
         | "--accent-5"
         | "--text-0"
         | "--text-5"
         | "--ui-border-color"
         | "--text-1"
         | "--text-2"
         | "--text-3"
         | "--text-4"
         | "--main-color"
         | "--hover-color"
         | "--success-color"
         | "--danger-color"
         | "--online-color"
         | "--idle-color"
         | "--dnd-color"
         | "--streaming-color"
         | "--offline-color"
         | "--normal-text"
         | "--muted-text"
         | "--focus-color"
         | "--background-shading"
         | "--card-shading"
         | "--popout-shading"
         | "--modal-shading"
         | "--input-shading"
   )
}

fn pick(vars: &BTreeMap<String, String>, keys: &[&str]) -> Option<Color> {
   keys.iter().find_map(|key| parse_css_color(vars.get(*key)?))
}

fn expand_surfaces(
   vars: &BTreeMap<String, String>,
   mode: ThemeMode,
   tokens: &mut BTreeMap<String, Color>,
) {
   let tertiary = pick(vars, &[
      "--bg-tertiary",
      "--background-tertiary",
      "--bg-base-tertiary",
      "--bg-1",
   ]);
   let secondary = pick(vars, &[
      "--bg-secondary",
      "--background-secondary",
      "--bg-base-secondary",
      "--bg-2",
   ]);
   let primary = pick(vars, &[
      "--bg-primary",
      "--background-primary",
      "--bg-base-primary",
      "--bg-3",
   ]);
   let elevated = pick(vars, &[
      "--bg-elevated",
      "--background-floating",
      "--background-modifier-hover",
      "--bg-4",
   ]);

   if let Some(base) = primary.or(secondary).or(tertiary).or(elevated) {
      let step = match mode {
         ThemeMode::Dark => 1.0_f32,
         ThemeMode::Light => -1.0_f32,
      };
      let primary = primary.unwrap_or(base);
      let secondary = secondary.unwrap_or_else(|| primary.shift_lightness(-0.03));
      let tertiary = tertiary.unwrap_or_else(|| secondary.shift_lightness(-0.03));
      let elevated = elevated.unwrap_or_else(|| primary.shift_lightness(0.05 * step));
      let highest = elevated.shift_lightness(0.04 * step);
      let hover = primary.shift_lightness(0.04 * step);
      let active = primary.shift_lightness(0.07 * step);
      let subtle = primary.mix(elevated, 0.55);

      for (name, color) in [
         ("background-base-lowest", tertiary),
         ("bg-base-tertiary", tertiary),
         ("background-tertiary", tertiary),
         ("background-base-lower", secondary),
         ("bg-base-secondary", secondary),
         ("background-secondary", secondary),
         ("background-secondary-alt", tertiary.mix(secondary, 0.5)),
         ("background-base-low", primary),
         ("bg-base-primary", primary),
         ("background-primary", primary),
         ("chat-background-default", primary),
         ("home-background", primary),
         ("background-surface-high", elevated),
         ("background-surface-higher", highest),
         (
            "background-surface-highest",
            highest.shift_lightness(0.03 * step),
         ),
         ("background-floating", elevated),
         ("bg-surface-overlay", elevated),
         ("bg-surface-raised", elevated),
         ("card-background-default", secondary),
         ("card-primary-bg", secondary),
         ("card-secondary-bg", tertiary),
         ("modal-background", primary),
         ("modal-footer-background", secondary),
         ("input-background-default", tertiary.mix(secondary, 0.5)),
         ("background-mod-subtle", subtle.with_alpha(128)),
         ("background-mod-normal", hover.with_alpha(170)),
         ("background-mod-strong", active.with_alpha(200)),
         ("background-modifier-hover", hover.with_alpha(128)),
         ("background-modifier-active", active.with_alpha(165)),
         ("background-modifier-selected", active.with_alpha(180)),
      ] {
         tokens.insert(name.to_owned(), color);
      }

      let chat_input =
         pick(vars, &["--channeltextarea-background"]).unwrap_or_else(|| primary.mix(elevated, 0.65));
      tokens.insert("chat-input-container-background".to_owned(), chat_input);
      tokens.insert("channeltextarea-background".to_owned(), chat_input);
   } else if let Some(chat_input) = pick(vars, &["--channeltextarea-background"]) {
      tokens.insert("chat-input-container-background".to_owned(), chat_input);
      tokens.insert("channeltextarea-background".to_owned(), chat_input);
   }
}

fn expand_accent(vars: &BTreeMap<String, String>, tokens: &mut BTreeMap<String, Color>) {
   let Some(accent) = pick(vars, &[
      "--accent-color",
      "--accent",
      "--brand-experiment",
      "--brand-500",
      "--accent-1",
      "--accent-2",
      "--main-color",
   ]) else {
      return;
   };
   let dir = if accent.to_hsla().l > 0.55 { -1.0 } else { 1.0 };
   let hover = pick(vars, &["--hover-color"]).unwrap_or_else(|| accent.shift_lightness(0.06 * dir));
   let active = accent.shift_lightness(0.11 * dir);
   let on_accent = accent.readable_foreground();
   let mention_bg = accent.with_alpha(52);

   for (name, color) in [
      ("background-brand", accent),
      ("brand-500", accent),
      ("brand-560", hover),
      ("brand-600", active),
      ("button-filled-brand-background", accent),
      ("button-filled-brand-background-hover", hover),
      ("button-filled-brand-background-active", active),
      ("button-filled-brand-text", on_accent),
      ("control-primary-background-default", accent),
      ("control-primary-background-hover", hover),
      ("control-primary-background-active", active),
      ("control-primary-text-default", on_accent),
      ("text-brand", accent),
      ("icon-brand", accent),
      ("text-link", accent),
      ("mention-foreground", accent),
      ("mention-background", mention_bg),
      ("focus-primary", accent),
      ("icon-link", accent),
      ("border-focus", accent),
   ] {
      tokens.insert(name.to_owned(), color);
   }
}

/// Inserts `color` (when set) under every token in `names`.
fn put(tokens: &mut BTreeMap<String, Color>, color: Option<Color>, names: &[&str]) {
   if let Some(color) = color {
      for name in names {
         tokens.insert((*name).to_owned(), color);
      }
   }
}

/// `ClearVision`'s settings and the status/feedback colors other
/// `BetterDiscord` themes set: success, danger, focus, and the four statuses
/// Discord's native client has tokens for (it has none for streaming).
fn expand_status_and_feedback(vars: &BTreeMap<String, String>, tokens: &mut BTreeMap<String, Color>) {
   let positive = pick(vars, &["--success-color", "--text-positive", "--status-positive"]);
   put(tokens, positive, &[
      "status-positive",
      "text-feedback-positive",
      "icon-feedback-positive",
      "background-feedback-positive",
      "border-feedback-positive",
   ]);

   if let Some(danger) = pick(vars, &["--danger-color", "--status-danger", "--text-danger"]) {
      let dir = if danger.to_hsla().l > 0.55 { -1.0 } else { 1.0 };
      let on_danger = danger.readable_foreground();
      for (name, color) in [
         ("status-danger", danger),
         ("text-feedback-critical", danger),
         ("icon-feedback-critical", danger),
         ("background-feedback-critical", danger),
         ("border-feedback-critical", danger),
         ("background-feedback-notification", danger),
         ("badge-critical-background", danger),
         ("control-critical-primary-background-default", danger),
         ("control-critical-primary-background-hover", danger.shift_lightness(0.06 * dir)),
         ("control-critical-primary-background-active", danger.shift_lightness(0.11 * dir)),
         ("control-critical-primary-text-default", on_danger),
         ("control-critical-primary-text-hover", on_danger),
         ("control-critical-primary-text-active", on_danger),
         ("control-critical-primary-icon-default", on_danger),
         ("control-critical-primary-icon-hover", on_danger),
         ("control-critical-primary-icon-active", on_danger),
      ] {
         tokens.insert(name.to_owned(), color);
      }
   }

   put(tokens, pick(vars, &["--text-warning", "--status-warning"]), &[
      "status-warning",
      "text-feedback-warning",
      "icon-feedback-warning",
   ]);

   for (keys, names) in [
      (
         &["--online-color", "--status-online", "--status-green-560"][..],
         &["status-online", "icon-status-online", "text-status-online"][..],
      ),
      (
         &["--idle-color", "--status-idle", "--status-yellow-500"],
         &["icon-status-idle", "text-status-idle"],
      ),
      (
         &["--dnd-color", "--status-dnd", "--status-red-500"],
         &["icon-status-dnd", "text-status-dnd"],
      ),
      (
         &["--offline-color", "--status-offline", "--status-grey-500"],
         &["icon-status-offline", "text-status-offline"],
      ),
   ] {
      put(tokens, pick(vars, keys), names);
   }

   put(tokens, pick(vars, &["--focus-color", "--focus-primary"]), &["border-focus"]);
}

/// `ClearVision`'s channel list colours (`--channel-*`), which its `main.css`
/// paints on channel and DM rows. Its defaults name Discord's own web
/// variables, which the native client's rows don't use, so they count too. The
/// native client has no separate unread channel colour, so `--channel-unread`
/// and `--channel-unread-hover` are not mapped.
fn expand_channels(vars: &BTreeMap<String, String>, tokens: &mut BTreeMap<String, Color>) {
   put(tokens, pick(vars, &["--channel-normal"]), &["channels-default", "channel-icon"]);
   put(tokens, pick(vars, &["--channel-muted"]), &["redesign-channel-name-muted-text"]);
   put(tokens, pick(vars, &["--channel-hover"]), &[
      "interactive-text-hover",
      "interactive-icon-hover",
   ]);
   put(tokens, pick(vars, &["--channel-selected"]), &[
      "interactive-text-active",
      "interactive-icon-active",
      "redesign-channel-name-text",
   ]);
   put(tokens, pick(vars, &["--channel-selected-bg"]), &["interactive-background-selected"]);
}

/// Discord web variable names `BetterDiscord` and Vencord themes set that the
/// native client names differently, onto its Mana tokens.
fn expand_discord_vars(vars: &BTreeMap<String, String>, tokens: &mut BTreeMap<String, Color>) {
   const MAP: &[(&str, &[&str])] = &[
      ("--interactive-normal", &[
         "interactive-text-default",
         "interactive-icon-default",
      ]),
      ("--interactive-hover", &[
         "interactive-text-hover",
         "interactive-icon-hover",
      ]),
      ("--interactive-active", &[
         "interactive-text-active",
         "interactive-icon-active",
      ]),
      ("--header-primary", &["text-strong"]),
      ("--text-link", &["icon-link"]),
      ("--background-modifier-hover", &["interactive-background-hover"]),
      ("--background-modifier-active", &["interactive-background-active"]),
      ("--background-modifier-selected", &["interactive-background-selected"]),
      ("--background-mentioned", &["message-mentioned-background-default"]),
      ("--background-mentioned-hover", &["message-mentioned-background-hover"]),
      ("--input-background", &["input-background-default"]),
      ("--deprecated-card-bg", &["card-background-default"]),
      ("--modal-footer-background", &["modal-footer-background"]),
      ("--button-danger-background", &["control-critical-primary-background-default"]),
      ("--button-danger-background-hover", &["control-critical-primary-background-hover"]),
      ("--button-danger-background-active", &["control-critical-primary-background-active"]),
   ];
   for (key, names) in MAP {
      put(tokens, pick(vars, &[key]), names);
   }
}

/// `ClearVision`'s shading: translucent tints its `main.css` lays over the
/// wallpaper. The app shading is laid by the element rules read for it, so the
/// backgrounds, which Discord paints over each other, stay clear; cards,
/// popouts, modals and inputs add their own. With no wallpaper drawing, the
/// host flattens these over Discord's own lowest background.
fn expand_shading(vars: &BTreeMap<String, String>, tokens: &mut BTreeMap<String, Color>) {
   if let Some(app) = pick(vars, &["--background-shading"]) {
      for name in [
         "background-base-lowest",
         "background-base-lower",
         "background-base-low",
         "background-secondary",
         "chat-background-default",
         "home-background",
      ] {
         tokens.insert(name.to_owned(), app.with_alpha(0));
      }
   }
   put(tokens, pick(vars, &["--card-shading"]), &[
      "card-background-default",
      "background-surface-high",
   ]);
   put(tokens, pick(vars, &["--popout-shading"]), &[
      "background-surface-higher",
      "background-surface-highest",
   ]);
   put(tokens, pick(vars, &["--modal-shading"]), &[
      "modal-background",
      "modal-footer-background",
   ]);
   put(tokens, pick(vars, &["--input-shading"]), &[
      "input-background-default",
      "channeltextarea-background",
   ]);
}

fn expand_text(
   vars: &BTreeMap<String, String>,
   mode: ThemeMode,
   tokens: &mut BTreeMap<String, Color>,
) {
   if let Some(normal) = pick(vars, &[
      "--text-normal",
      "--text-primary",
      "--normal-text",
      "--text-1",
      "--text-2",
   ]) {
      let strong = match mode {
         ThemeMode::Dark => normal.shift_lightness(0.06),
         ThemeMode::Light => normal.shift_lightness(-0.06),
      };
      put(tokens, Some(normal), &["text-default", "text-normal"]);
      if is_clearvision(vars) {
         // Its stylesheet sets these two alone, and the rest stay Discord's.
         put(tokens, pick(vars, &["--text-muted", "--muted-text"]), &["text-muted"]);
         return;
      }
      for (name, color) in [
         ("text-strong", strong),
         ("header-primary", strong),
         ("interactive-text-default", normal),
         ("interactive-text-active", strong),
         ("icon-default", normal),
         ("icon-strong", strong),
      ] {
         tokens.insert(name.to_owned(), color);
      }

      // Discord's dark table keeps these white over surfaces themes recolor.
      if mode == ThemeMode::Light || normal.to_hsla().l < 0.5 {
         for (name, color) in [
            ("control-secondary-text-default", normal),
            ("control-secondary-text-hover", strong),
            ("control-secondary-text-active", strong),
            ("control-secondary-icon-default", normal),
            ("control-secondary-icon-hover", strong),
            ("control-secondary-icon-active", strong),
            ("button-outline-primary-text", normal),
            ("control-icon-only-icon-hover", strong),
            ("control-icon-only-icon-active", strong),
            ("interactive-text-hover", strong),
            ("interactive-icon-hover", strong),
            ("interactive-icon-active", strong),
            ("tab-label-text-focused", strong),
            ("redesign-channel-name-text", strong),
            ("badge-secondary-text", normal),
            ("badge-common-text", normal),
         ] {
            tokens.insert(name.to_owned(), color);
         }
      }
   }

   if let Some(muted) = pick(vars, &[
      "--text-muted",
      "--text-secondary",
      "--muted-text",
      "--header-secondary",
      "--text-3",
      "--text-4",
   ]) {
      let subtle = match mode {
         ThemeMode::Dark => muted.shift_lightness(-0.05),
         ThemeMode::Light => muted.shift_lightness(0.05),
      };
      for (name, color) in [
         ("text-muted", muted),
         ("text-subtle", subtle),
         ("header-secondary", muted),
         ("channels-default", muted),
         ("interactive-text-muted", muted),
         ("icon-muted", muted),
         ("icon-subtle", subtle),
         ("input-placeholder-text-default", muted),
      ] {
         tokens.insert(name.to_owned(), color);
      }
   }
}

fn expand_borders(
   vars: &BTreeMap<String, String>,
   mode: ThemeMode,
   tokens: &mut BTreeMap<String, Color>,
) {
   if let Some(border) = pick(vars, &[
      "--ui-border-color",
      "--background-modifier-accent",
      "--border-subtle",
   ]) {
      let strong = match mode {
         ThemeMode::Dark => border.shift_lightness(0.08),
         ThemeMode::Light => border.shift_lightness(-0.08),
      };
      let faint = border.with_alpha(border.a / 2);
      for (name, color) in [
         ("border-subtle", border),
         ("border-normal", border),
         ("border-faint", faint),
         ("border-strong", strong),
         ("app-border-frame", border),
         ("background-modifier-accent", border),
         ("input-border-default", border),
      ] {
         tokens.insert(name.to_owned(), color);
      }
   }
}

/// Whether `vars` are the settings of `ClearVision` or a theme made from it.
fn is_clearvision(vars: &BTreeMap<String, String>) -> bool {
   vars.contains_key("--normal-text") && vars.contains_key("--muted-text")
}

/// Whether `vars` follow refact0r's `midnight`/`system24` palette, where
/// `--bg-4` is the darkest frame, `--bg-3` the chat and `--text-0`..`--text-5`
/// run from inverse to faintest. Its numbering runs opposite to the generic
/// `--bg-1`..`--bg-4` aliases.
fn is_midnight_family(vars: &BTreeMap<String, String>) -> bool {
   vars.contains_key("--bg-4")
      && vars.contains_key("--bg-3")
      && (vars.contains_key("--text-5") || vars.contains_key("--text-0"))
}

/// `midnight.css`'s own mapping of its palette onto Discord's surfaces, for
/// when its stylesheet is not cached (its rules sit behind
/// `@container root style(--colors: on)`, which overrides these when read).
fn expand_midnight(vars: &BTreeMap<String, String>, tokens: &mut BTreeMap<String, Color>) {
   let Some(frame) = pick(vars, &["--bg-4"]) else {
      return;
   };
   let chat = pick(vars, &["--bg-3"]).unwrap_or(frame);
   let raised = pick(vars, &["--bg-2"]).unwrap_or_else(|| chat.shift_lightness(0.05));
   let clicked = pick(vars, &["--bg-1"]).unwrap_or_else(|| raised.shift_lightness(0.05));
   let hover = pick(vars, &["--hover"]).unwrap_or_else(|| raised.with_alpha(170));
   let active = pick(vars, &["--active"]).unwrap_or_else(|| clicked.with_alpha(200));
   put(tokens, Some(frame), &[
      "background-base-lowest",
      "bg-base-tertiary",
      "background-tertiary",
      "background-base-lower",
      "bg-base-secondary",
      "background-secondary",
      "background-secondary-alt",
      "background-base-low",
      "home-background",
      "modal-background",
      "modal-footer-background",
      "card-secondary-bg",
   ]);
   put(tokens, Some(chat), &[
      "background-primary",
      "bg-base-primary",
      "chat-background-default",
      "background-surface-high",
      "background-surface-higher",
      "background-surface-highest",
      "background-floating",
      "bg-surface-overlay",
      "bg-surface-raised",
      "input-background-default",
      "card-background-default",
      "card-primary-bg",
      "channeltextarea-background",
      "chat-input-container-background",
      "background-code",
   ]);
   put(tokens, Some(raised.with_alpha(128)), &["background-mod-subtle"]);
   put(tokens, Some(raised), &["background-mod-normal"]);
   put(tokens, Some(clicked), &["background-mod-strong"]);
   put(tokens, Some(hover), &["background-modifier-hover"]);
   put(tokens, Some(active), &["background-modifier-active", "background-modifier-selected"]);
}

fn expand_midnight_text(vars: &BTreeMap<String, String>, tokens: &mut BTreeMap<String, Color>) {
   let strong = pick(vars, &["--text-2", "--text-1"]);
   let normal = pick(vars, &["--text-3", "--text-2"]);
   let subtle = pick(vars, &["--text-4", "--text-3"]);
   let muted = pick(vars, &["--text-5", "--text-4"]);
   put(tokens, strong, &[
      "text-strong",
      "header-primary",
      "interactive-text-active",
      "interactive-text-hover",
      "interactive-icon-hover",
      "interactive-icon-active",
      "icon-strong",
      "redesign-channel-name-text",
      "tab-label-text-focused",
   ]);
   put(tokens, normal, &["text-default", "text-normal", "control-secondary-text-default"]);
   put(tokens, subtle, &[
      "text-subtle",
      "header-secondary",
      "icon-default",
      "interactive-text-default",
      "channels-default",
      "icon-subtle",
   ]);
   put(tokens, muted, &[
      "text-muted",
      "interactive-text-muted",
      "icon-muted",
      "input-placeholder-text-default",
   ]);
   put(tokens, pick(vars, &["--accent-1"]), &["text-link", "text-brand", "icon-link"]);
   if let Some(accent) = pick(vars, &["--accent-2"]) {
      let hover = pick(vars, &["--accent-3"]).unwrap_or(accent);
      put(tokens, Some(accent), &[
         "background-brand",
         "brand-500",
         "button-filled-brand-background",
         "control-primary-background-default",
      ]);
      put(tokens, Some(hover), &[
         "brand-560",
         "button-filled-brand-background-hover",
         "control-primary-background-hover",
      ]);
   }
   if let Some(border) = pick(vars, &["--border", "--border-light"]) {
      put(tokens, Some(border), &[
         "border-subtle",
         "border-normal",
         "app-border-frame",
         "background-modifier-accent",
         "input-border-default",
      ]);
      put(tokens, Some(border.with_alpha(border.a / 2)), &["border-faint"]);
      put(tokens, pick(vars, &["--border-hover"]).or(Some(border)), &["border-strong"]);
   }
}

/// Expands high-level aliases first, then applies every explicit `--<token>`
/// color override on top so direct Mana tokens always take precedence.
#[must_use]
pub fn build_token_map(
   resolved_vars: &BTreeMap<String, String>,
   mode: ThemeMode,
) -> BTreeMap<String, Color> {
   let mut tokens = BTreeMap::new();
   if is_midnight_family(resolved_vars) {
      expand_midnight(resolved_vars, &mut tokens);
      expand_shading(resolved_vars, &mut tokens);
      expand_accent(resolved_vars, &mut tokens);
      expand_midnight_text(resolved_vars, &mut tokens);
   } else {
      expand_surfaces(resolved_vars, mode, &mut tokens);
      expand_shading(resolved_vars, &mut tokens);
      expand_accent(resolved_vars, &mut tokens);
      expand_text(resolved_vars, mode, &mut tokens);
      expand_borders(resolved_vars, mode, &mut tokens);
   }
   expand_channels(resolved_vars, &mut tokens);
   expand_status_and_feedback(resolved_vars, &mut tokens);
   expand_discord_vars(resolved_vars, &mut tokens);

   for (raw_key, raw_val) in resolved_vars {
      if is_control_var(raw_key) || is_alias_only(raw_key) {
         continue;
      }
      let Some(token_name) = raw_key.strip_prefix("--") else {
         continue;
      };
      if let Some(color) = parse_css_color(raw_val) {
         tokens.insert(token_name.to_owned(), color);
      }
   }
   tokens.remove(&LINKS[2..]);
   put(&mut tokens, pick(resolved_vars, &[LINKS]), &["text-link"]);

   tokens
}

#[cfg(test)]
mod tests {
   use crate::{
      Color,
      ThemeMode,
      ThemeSpec,
      parse_css_color,
   };

   /// `ClearVision` v7's settings blocks, as its `BetterDiscord` theme file ships
   /// them (comments dropped).
   const CLEARVISION: &str = r#"
@import url("https://clearvision.github.io/ClearVision-v7/main.css");
:root {
  --main-color: #2780e6;
  --hover-color: #1e63b3;
  --success-color: #43b581;
  --danger-color: #982929;
  --online-color: #43b581;
  --idle-color: #faa61a;
  --dnd-color: #982929;
  --streaming-color: #593695;
  --offline-color: #808080;
  --background-shading-percent: 100%;
  --background-image: url(https://clearvision.github.io/images/sapphire.jpg);
  --background-position: center;
  --background-size: cover;
  --background-attachment: fixed;
  --background-filter: saturate(calc(var(--saturation-factor, 1) * 1));
  --user-popout-image: var(--background-image);
  --home-icon: url(https://clearvision.github.io/icons/discord.svg);
  --home-size: cover;
  --main-font: "gg sans", "Helvetica Neue", Helvetica, Arial, sans-serif;
  --code-font: Consolas, "gg mono", "Liberation Mono", Menlo, Courier, monospace;
  --channel-normal: var(--interactive-text-default);
  --channel-selected-bg: var(--main-color);
  --channel-unread: var(--main-color);
  --focus-color: var(--main-color);
}
:is(.theme-light, .theme-dark .theme-light) {
  --background-shading: rgba(252, 252, 252, 0.3);
  --card-shading: rgba(252, 252, 252, 0.3);
  --popout-shading: rgba(252, 252, 252, 0.7);
  --modal-shading: rgba(252, 252, 252, 0.5);
  --input-shading: rgba(0, 0, 0, 0.3);
  --normal-text: #36363c;
  --muted-text: #75757e;
}
:is(.theme-dark, .theme-light .theme-dark) {
  --background-shading: rgba(0, 0, 0, 0.4);
  --card-shading: rgba(0, 0, 0, 0.2);
  --popout-shading: rgba(0, 0, 0, 0.6);
  --modal-shading: rgba(0, 0, 0, 0.4);
  --input-shading: rgba(255, 255, 255, 0.05);
  --normal-text: #d8d8db;
  --muted-text: #aeaeb4;
}
:is(.theme-darker, .theme-light .theme-darker) {
  --background-shading: rgba(0, 0, 0, 0.6);
  --normal-text: #fbfbfb;
}
:is(.theme-midnight, .theme-light .theme-midnight) {
  --background-shading: rgba(0, 0, 0, 0.8);
  --normal-text: #dcdcde;
}
"#;

   fn hex(value: &str) -> Color {
      parse_css_color(value).unwrap()
   }

   #[test]
   fn clearvision_settings_reach_mana_tokens() {
      let spec = ThemeSpec::parse_css(CLEARVISION);
      let dark = spec.resolve(ThemeMode::Dark);
      let t = &dark.tokens;
      assert_eq!(t["background-brand"], hex("#2780e6"));
      assert_eq!(t["text-link"], hex("#2780e6"));
      assert_eq!(t["control-primary-background-hover"], hex("#1e63b3"));
      assert_eq!(t["border-focus"], hex("#2780e6"));
      assert_eq!(t["text-feedback-positive"], hex("#43b581"));
      assert_eq!(t["status-danger"], hex("#982929"));
      assert_eq!(t["control-critical-primary-background-default"], hex("#982929"));
      assert_eq!(t["icon-status-online"], hex("#43b581"));
      assert_eq!(t["icon-status-idle"], hex("#faa61a"));
      assert_eq!(t["text-status-dnd"], hex("#982929"));
      assert_eq!(t["icon-status-offline"], hex("#808080"));
      // The plain `.theme-dark` (Ash) block wins over Dark and Onyx.
      assert_eq!(t["text-default"], hex("#d8d8db"));
      assert_eq!(t["text-muted"], hex("#aeaeb4"));
      assert_eq!(t["background-base-lowest"], hex("rgba(0, 0, 0, 0)"));
      assert_eq!(t["background-base-low"].a, 0);
      assert_eq!(t["background-surface-higher"], hex("rgba(0, 0, 0, 0.6)"));
      assert_eq!(t["modal-background"], hex("rgba(0, 0, 0, 0.4)"));
      assert_eq!(t["input-background-default"], hex("rgba(255, 255, 255, 0.05)"));
      // Settings that aren't colors never become tokens.
      for name in ["main-color", "background-image", "home-icon", "main-font"] {
         assert!(!t.contains_key(name), "{name}");
      }

      let light = spec.resolve(ThemeMode::Light);
      assert_eq!(light.tokens["text-default"], hex("#36363c"));
      assert_eq!(
         light.tokens["background-base-lowest"],
         hex("rgba(252, 252, 252, 0)")
      );

      let wallpaper = dark.wallpaper.as_ref().unwrap();
      assert_eq!(wallpaper.url, "https://clearvision.github.io/images/sapphire.jpg");
      assert_eq!(dark.fonts.main, Vec::<String>::new());
      assert_eq!(dark.fonts.code[0], "Consolas");
   }

   #[test]
   fn clearvision_flattens_opaque_over_discords_lowest() {
      let dark = ThemeSpec::parse_css(CLEARVISION).resolve(ThemeMode::Dark);
      assert!(dark.has_translucent_surfaces());
      let discord_lowest = Color::rgb(0x12, 0x12, 0x14);
      let solid = dark.opaque_surfaces(discord_lowest);
      assert!(!solid.has_translucent_surfaces());
      let lowest = solid.tokens["background-base-lowest"];
      assert_eq!(lowest.a, u8::MAX);
      // Clear panels take Discord's lowest background, not black.
      assert_eq!(lowest, discord_lowest);
      assert_eq!(solid.tokens["background-base-low"], lowest);
      // Overlay tints stay translucent.
      assert!(solid.tokens["mention-background"].a < u8::MAX);
   }

   #[test]
   fn shipped_clearvision_reads_its_settings() {
      let mut spec = ThemeSpec::parse_css(include_str!("../../../web/themes/clearvision.theme.css"));
      assert_eq!(spec.meta.name, "ClearVision V7");
      assert_eq!(spec.meta.params.len(), 5);
      let dark = spec.resolve(ThemeMode::Dark);
      assert_eq!(dark.tokens["background-brand"], hex("#2780e6"));
      assert_eq!(dark.tokens["control-primary-background-hover"], hex("#1e63b3"));
      assert_eq!(
         dark.tokens["background-base-lowest"],
         hex("rgba(0, 0, 0, 0)")
      );
      assert_eq!(
         dark.wallpaper.as_ref().unwrap().url,
         "https://clearvision.github.io/images/sapphire.jpg"
      );

      let before = spec.elements();
      spec.picked.insert("main".to_owned(), serde_json::json!("#ff0000"));
      spec.picked.insert("shading".to_owned(), serde_json::json!(0.8));
      spec.picked.insert("wallpaper".to_owned(), serde_json::json!("none"));
      let picked = spec.resolve(ThemeMode::Dark);
      assert_eq!(picked.tokens["background-brand"], hex("#ff0000"));
      assert_eq!(picked.tokens["border-focus"], hex("#ff0000"));
      assert_ne!(spec.elements().dark, before.dark);
      assert!(picked.wallpaper.is_none());
   }

   #[test]
   fn common_discord_vars_map_to_native_names() {
      let spec = ThemeSpec::parse_css(
         ":root { --interactive-normal: #b9bbbe; --interactive-hover: #dcddde; \
          --interactive-active: #ffffff; --header-primary: #fefefe; --header-secondary: #b0b0b0; \
          --background-modifier-hover: rgba(79, 84, 92, 0.16); --background-modifier-selected: \
          rgba(79, 84, 92, 0.32); --channels-default: #8e9297; --text-link: #00b0f4; }",
      );
      let t = spec.resolve(ThemeMode::Dark).tokens;
      assert_eq!(t["interactive-text-default"], hex("#b9bbbe"));
      assert_eq!(t["interactive-icon-hover"], hex("#dcddde"));
      assert_eq!(t["interactive-text-active"], hex("#ffffff"));
      assert_eq!(t["text-strong"], hex("#fefefe"));
      assert_eq!(t["text-muted"], hex("#b0b0b0"));
      assert_eq!(t["interactive-background-hover"], hex("rgba(79, 84, 92, 0.16)"));
      assert_eq!(t["interactive-background-selected"], hex("rgba(79, 84, 92, 0.32)"));
      assert_eq!(t["channels-default"], hex("#8e9297"));
      assert_eq!(t["text-link"], hex("#00b0f4"));
      assert_eq!(t["icon-link"], hex("#00b0f4"));
   }

   #[test]
   fn a_themes_rule_for_the_links_in_messages_colors_them() {
      let links = |selector: &str| {
         let css = format!("{selector} {{ color: #ff8a99 !important; }}");
         let tokens = ThemeSpec::parse_css(&css).resolve(ThemeMode::Dark).tokens;
         assert!(!tokens.keys().any(|name| name.contains("sunbird")));
         tokens.get("text-link").copied()
      };
      assert_eq!(
         links("[class*=\"markup_\"] a[class*=\"anchor_\"]"),
         Some(hex("#ff8a99"))
      );
      assert_eq!(links(".markup_ku1OHH .anchor_ab12"), Some(hex("#ff8a99")));
      assert_ne!(
         links("[class*=\"markup_\"] a[class*=\"anchor_\"]:hover"),
         Some(hex("#ff8a99"))
      );
      assert_ne!(links("[class*=\"anchor_\"]"), Some(hex("#ff8a99")));
   }

   #[test]
   fn channel_list_colours_reach_native_rows() {
      let spec = ThemeSpec::parse_css(
         ":root { --main-color: #2780e6; --channel-normal: #8a8a90; --channel-muted: #55555a; \
          --channel-hover: #e0e0e4; --channel-selected: #ffffff; \
          --channel-selected-bg: var(--main-color); --channel-unread: var(--main-color); }",
      );
      let t = spec.resolve(ThemeMode::Dark).tokens;
      assert_eq!(t["channels-default"], hex("#8a8a90"));
      assert_eq!(t["channel-icon"], hex("#8a8a90"));
      assert_eq!(t["redesign-channel-name-muted-text"], hex("#55555a"));
      assert_eq!(t["interactive-text-hover"], hex("#e0e0e4"));
      assert_eq!(t["interactive-text-active"], hex("#ffffff"));
      assert_eq!(t["redesign-channel-name-text"], hex("#ffffff"));
      assert_eq!(t["interactive-background-selected"], hex("#2780e6"));
   }

   #[test]
   fn channel_vars_naming_discord_vars_take_the_colours_of_the_web() {
      let spec = ThemeSpec::parse_css(
         ":root { --channel-normal: var(--interactive-text-default); \
          --channel-selected-bg: rgba(214, 51, 74, 0.14); }",
      );
      let t = spec.resolve(ThemeMode::Dark).tokens;
      let web = ThemeSpec::parse_css(":root { --channel-normal: var(--neutral-23); }");
      assert_eq!(
         t["channels-default"],
         web.resolve(ThemeMode::Dark).tokens["channels-default"]
      );
      assert_eq!(t["channel-icon"], t["channels-default"]);
      assert_eq!(t["interactive-background-selected"], hex("rgba(214, 51, 74, 0.14)"));
   }
}
