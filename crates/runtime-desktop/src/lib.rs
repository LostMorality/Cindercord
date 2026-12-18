//! phoenix on Desktop Phoenix: the access gate, the HTTP transport hooks, the
//! Cindercord pages in User Settings, message accessories, member list
//! decorations and the tray.

#![cfg(any(windows, target_os = "macos", target_os = "linux"))]

mod accessories;
mod alt_krisp;
mod avatar_viewer;
mod backdrop;
mod badges;
mod builtins;
mod cache;
mod call_buttons;
mod call_idle;
mod channel_gate;
mod channels;
mod client_commands;
mod commands;
mod completions;
mod composer;
mod config;
mod context_menu;
mod counts;
mod cred_watch;
#[cfg(any(x86_desktop, target_os = "macos"))]
mod ctrl_enter;
mod discord;
mod discord_pins;
#[cfg(any(windows, target_os = "linux"))] mod discord_prompt;
#[cfg(any(windows, target_os = "linux"))] mod discord_update;
mod discord_version;
mod edge_scroll;
mod double_click;
mod emoji;
mod equicord_import;
#[cfg(x86_desktop)]
mod favorite_media;
mod fetch;
mod floor_relative_time;
mod folder_icons;
mod forward;
mod forward_to_self;
mod frames;
mod gateway_send;
mod gif_menu;
mod hover_bar;
#[cfg(any(x86_desktop, arm64_desktop))]
mod gif_paste;
mod gif_picker;
mod gif_search_label;
mod gpui;
#[cfg(any(x86_desktop, target_os = "macos"))]
mod gpui_shortcuts;
#[cfg(all(x86_desktop, windows))]
mod clipboard_paste;
mod gpui_font;
mod gpui_theme;
mod headers;
mod health;
mod holds;
mod icons;
mod js;
mod keep_image_links;
#[cfg(target_os = "macos")]
mod krisp;
#[cfg(windows)]
mod link_open;
mod located;
mod looks;
pub mod mana_theme;
mod media_viewer;
mod managed;
mod markup;
mod members;
mod message;
#[cfg(x86_desktop)]
mod message_fade;
mod modal;
mod no_onboarding_delay;
mod no_push_to_talk;
mod no_unblock_to_jump;
mod notices;
mod observers;
mod onboarding;
mod os;
mod patch_hold;
mod pending_delete;
mod reactions;
mod ready;
mod recovery;
#[cfg(any(x86_desktop, target_os = "macos"))]
mod redraw;
#[cfg(windows)]
mod restart;
mod roles;
mod rows;
mod safe_mode;
mod selectable;
mod server_list;
mod server_tooltip;
mod settings;
mod shortcuts;
mod sidebar;
mod sound_volume;
mod spotify;
mod staff;
mod sticker;
mod stream;
mod super_reactions;
#[cfg(target_os = "linux")]
mod titlebar;
mod toolbar;
mod user_link;
mod user_panel;
#[cfg(windows)]
#[path = "../../inject/src/channel.rs"]
mod channel;
#[cfg(windows)]
#[path = "../../inject/src/version_info.rs"]
mod version_info;
mod views;
#[cfg(all(target_os = "linux", x86_desktop))] mod wheel;

// Round 2 tweaks, registered in `tweak_patches`.
mod advanced_permissions;
mod audio;
mod menus;
mod plugin_store;
mod presence;
mod profile;
mod settings_pages;
mod surfaces;
mod bypass_pin_prompt;
mod cancel_friend_request;
mod menu_quick_reactions;
mod more_user_tags;
mod muted_servers_activity_badge;
mod no_adopt_tag_prompt;
mod no_default_hang_status;
mod no_forward_nsfw_check;
mod no_modal_animation;
mod no_onboarding_requirements;
mod no_permission_lockout;
mod no_quests_on_startup;
mod normalize_message_links;
mod plain_typing_dots;
mod show_poll_vote_counts;
mod skip_blocked_profile_prompt;
mod spotify_premium;
mod tweak_patches;
#[cfg(windows)]
mod window_size;

use std::{
   collections::HashMap,
   ffi::c_void,
   path::{
      Path,
      PathBuf,
   },
   sync::{
      Arc,
      LazyLock,
      Mutex,
      PoisonError,
   },
   time::Duration,
};

use phoenix_hook::image::Image;
use phoenix_runtime::{
   ButtonSpec,
   ButtonStyle,
   ChoiceSpec,
   Decoration,
   Error,
   Here,
   Holding,
   IconSpec,
   Look,
   LookError,
   MediaItem,
   MediaLens,
   MountSlot,
   Notice,
   PageEvent,
   PageControl,
   PageKind,
   PageNode,
   PageSpec,
   PanelSpec,
   Picker,
   Platform,
   Plugin,
   ShortcutSpec,
   Started,
   SurfaceCall,
   SurfaceError,
   SurfaceListener,
   ThemeInfo,
   Tweak,
   UiRefusal,
   WasmAction,
   WasmCompletions,
   WasmDecorator,
   WasmGifAction,
   WasmHoverButton,
   WasmTab,
   account::FrontAccount,
   discord::{
      Authorization,
      DiscordError,
   },
   fetch::{
      FetchError,
      Request,
      Response,
   },
   permissions::{
      Permission,
      Permissions,
   },
   remote::{
      self,
      Done,
   },
   store::{
      self,
      Rows,
      StoreError,
   },
};
use phoenix_sigs::registry::GatewayRegistry;
use rquickjs::{
   Ctx,
   Object,
};

use crate::{
   call_idle::Timer,
   composer::buttons,
   counts::Count,
   holds::Hold,
   tweak_patches::Patch,
};
use crate::os::{
   DesktopOs,
   Os,
};

struct Desktop;

/// The slot each mounted wasm button is drawn in, by its id.
static MOUNTED: LazyLock<Mutex<HashMap<u64, MountSlot>>> = LazyLock::new(Mutex::default);

/// The modal each open wasm page is drawn in, by the page's id.
static PAGES: LazyLock<Mutex<HashMap<u64, u64>>> = LazyLock::new(Mutex::default);

/// Wasm page `id` as a modal page holding its tree.
fn page_modal(id: u64, page: &PageSpec) -> modal::PageModalSpec {
   let mut root = page.root.clone();
   let mut sections = Vec::with_capacity(3);
   // A page's last child, when it is a primary button, is its main action:
   // drawn in the footer as Discord's dialogs do, and run by Enter. A dialog
   // has a footer of its own.
   let main = root.children.last().filter(|_| page.dialog.is_none()).and_then(|last| {
      match &last.kind {
         PageKind::Button {
            label,
            style: ButtonStyle::Primary,
            disabled: false,
            ..
         } => Some((last.key, label.clone())),
         _ => None,
      }
   });
   if let Some((key, label)) = main {
      root.children.pop();
      sections.push(modal::ModalSection::Footer(vec![modal::ModalButton {
         label,
         danger: false,
         primary: true,
         on_press: Arc::new(move || {
            phoenix_runtime::wasm_page_event(id, PageEvent::Pressed(key));
         }),
      }]));
   }
   if let Some(dialog) = &page.dialog {
      sections.push(modal::ModalSection::Dialog {
         subtitle: dialog.subtitle.clone(),
         size:     dialog.size,
      });
      let mut buttons = Vec::new();
      if let Some(footer) = &dialog.footer {
         footer_buttons(id, footer, &mut buttons);
      }
      sections.push(modal::ModalSection::Footer(buttons));
   }
   sections.insert(0, modal::ModalSection::Tree {
      page: id,
      root,
      on_event: Arc::new(move |event| phoenix_runtime::wasm_page_event(id, event)),
   });
   modal::PageModalSpec {
      title: page.title.clone(),
      sections,
   }
}

/// The buttons in a dialog's `footer` tree, in order. A disabled one draws as
/// a secondary button and does nothing, so Enter skips it.
fn footer_buttons(id: u64, node: &PageNode, buttons: &mut Vec<modal::ModalButton>) {
   if let PageKind::Button {
      label,
      style,
      active,
      disabled,
      ..
   } = &node.kind
   {
      let (key, disabled) = (node.key, *disabled);
      buttons.push(modal::ModalButton {
         label:    label.clone(),
         danger:   *style == ButtonStyle::Danger && !disabled,
         primary:  (*style == ButtonStyle::Primary || *active) && !disabled,
         on_press: Arc::new(move || {
            if !disabled {
               phoenix_runtime::wasm_page_event(id, PageEvent::Pressed(key));
            }
         }),
      });
   }
   for child in &node.children {
      footer_buttons(id, child, buttons);
   }
}

/// A `POST /ui/choose` or `POST /ui/sheet` body.
#[derive(serde::Deserialize)]
struct DialogRequest {
   title:     Option<String>,
   message:   Option<String>,
   text:      Option<String>,
   monospace: Option<bool>,
   highlight: Option<bool>,
   options:   Option<Vec<DialogItem>>,
}

#[derive(serde::Deserialize)]
#[serde(untagged)]
enum DialogItem {
   Label(String),
   Item {
      label:  String,
      #[serde(default)]
      danger: bool,
   },
}

#[derive(serde::Serialize)]
struct DialogAnswer {
   index: i32,
}

/// `GET /health`: what each patch came to, and whether the first-launch
/// modal's watchdog saw Discord draw.
#[derive(serde::Serialize)]
struct HealthReply {
   patches:        Vec<health::Patch>,
   window_seen:    bool,
   modal_rendered: bool,
}

/// Whether Discord's code is x86-64, which every locator in
/// `phoenix_sigs::desktop` and `http` decodes. On arm64 they are never run, so
/// an x86 patch can never land in arm64 code, and what they locate stays off.
pub(crate) const X86_CODE: bool = cfg!(target_arch = "x86_64");

/// The hooked function `hooked` returned as `F`, or `None` after logging the
/// error after `what`.
///
/// # Safety
///
/// `hooked` runs the hooked code with `F`'s ABI.
unsafe fn typed<F: Copy>(hooked: Result<usize, phoenix_hook::Error>, what: &str) -> Option<F> {
   const { assert!(size_of::<F>() == size_of::<usize>()) };
   match hooked {
      // SAFETY: forwarded from the caller.
      Ok(orig) => Some(unsafe { std::mem::transmute_copy::<usize, F>(&orig) }),
      Err(err) => {
         log::warn!("{what}: {err}");
         None
      },
   }
}

/// Hooks `target` with `detour` and returns the trampoline as `F`, or logs the
/// error after `what`.
///
/// # Safety
///
/// Runs before Discord's threads reach `target`, `detour` has its ABI, and `F`
/// is its function pointer type.
pub(crate) unsafe fn hook<F: Copy>(
   image: &Image<'static>,
   target: usize,
   detour: usize,
   what: &str,
) -> Option<F> {
   // SAFETY: forwarded from the caller, and the trampoline runs `target`'s
   // displaced instructions.
   unsafe { typed(image.hook_entry(target, detour), what) }
}

/// Points the one call at `site` to `detour` and returns the call's original
/// target as `F`, or logs the error after `what`.
///
/// # Safety
///
/// Runs before Discord's threads reach `site`, `detour` takes the target's
/// arguments, and `F` is the target's function pointer type.
pub(crate) unsafe fn hook_call<F: Copy>(
   image: &Image<'static>,
   site: usize,
   detour: usize,
   what: &str,
) -> Option<F> {
   // SAFETY: forwarded from the caller.
   unsafe { typed(image.hook_call(site, &[], detour), what) }
}

/// Hooks an sret function `target` with `detour` (written in the x86-64
/// convention where the return slot is the first argument) and returns the
/// trampoline as `F`, wrapping both ends with arm64 sret thunks on macOS.
///
/// # Safety
///
/// Runs before Discord's threads reach `target`, `detour` has its x86-style
/// sret ABI, and `F` is its function pointer type.
pub(crate) unsafe fn hook_sret<F: Copy>(
   image: &Image<'static>,
   target: usize,
   detour: usize,
   what: &str,
) -> Option<F> {
   // SAFETY: forwarded from the caller.
   #[cfg(arm64_desktop)]
   let hooked = unsafe { image.hook_sret_entry(target, detour, None) };
   // SAFETY: forwarded from the caller.
   #[cfg(not(arm64_desktop))]
   let hooked = unsafe { image.hook_entry(target, detour) };
   // SAFETY: the trampoline runs `target`'s displaced instructions with `F`'s
   // ABI.
   unsafe { typed(hooked, what) }
}

/// `addr` callable the x86 way with its return slot first, through an
/// `sret_caller` thunk on arm64, where the slot goes in `x8`.
pub(crate) fn sret_wrap(addr: usize) -> Result<usize, &'static str> {
   if X86_CODE {
      Ok(addr)
   } else {
      phoenix_hook::image::sret_caller(addr).ok_or("no memory for sret caller thunk")
   }
}

/// The target and its swapped gateway registry, once [`prepare`] hooked them.
static PREPARED: Mutex<Option<(Image<'static>, &'static GatewayRegistry)>> = Mutex::new(None);

/// Hooks Discord from an APC queued by `DllMain` on Windows (outside the
/// loader lock, since indexing joins threads) or the constructor on Linux and
/// macOS, before its own code runs.
///
/// Desktop Phoenix settles on the access gate in its first frames and stops
/// reading the gateway registry and HTTP vtables once started, so hooks swapped
/// later from [`start`]'s thread never run. [`start`] picks up what this
/// hooked.
#[expect(clippy::too_many_lines, reason = "one line per feature, in install order")]
pub fn prepare(home: &Path) -> Result<(), Error> {
   use health::{
      critical,
      feature,
      require,
   };

   phoenix_runtime::set_platform(&Desktop);
   let image = phoenix_runtime::target()?;
   located::load(&image, home);
   let ix = located::LazyIndex::new(&image);
   located::prefetch(&ix);
   critical("access_gate", open_access_gate(&image, &ix));
   open_gate_extras(&image, &ix);
   match config::read(home) {
      Some(config) if config.patch_build_expiry => {
         feature("build_expiry", || remove_build_expiry(&image, &ix));
      },
      Some(_) => {},
      None => log::warn!(
         "launcher.conf exists but cannot be read, leaving build expiry as shipped"
      ),
   }
   settings::install(&image, &ix);
   critical(
      "gpui",
      require(gpui::located(), "GPUI builders did not decode"),
   );
   critical(
      "settings",
      require(
         settings::hooked(),
         "the User Settings section render is not hooked",
      ),
   );
   #[cfg(windows)]
   feature("restart", || restart::install(&image));
   feature("staff", || staff::prepare(&ix));
   #[cfg(windows)]
   modal::install_redraw(&ix);
   #[cfg(any(x86_desktop, target_os = "macos"))]
   feature("targeted_redraw", || redraw::install(&image, &ix));
   modal::install(&image, &ix);
   #[cfg(any(x86_desktop, target_os = "macos"))]
   feature("gpui_shortcuts", || gpui_shortcuts::install(&image, &ix));
   #[cfg(any(x86_desktop, target_os = "macos"))]
   feature("ctrl_enter", || ctrl_enter::install(&image, &ix));
   feature("modal_dismiss", || modal::install_dismiss(&ix));
   if X86_CODE {
      selectable::install(&ix);
      edge_scroll::install(&ix);
   }
   let modal = require(modal::hooked(), "Workspace::render_overlays is not hooked");
   health::record("notices", health::Kind::Feature, modal.clone());
   critical("modal", modal);
   feature("context_menu", || context_menu::install(&image, &ix));
   feature("gif_menu", || gif_menu::install(&image, &ix));
   feature("completions", || completions::install(&image, &ix));
   feature("double_click", || double_click::pane::install(&ix));
   feature("client_commands", || client_commands::install(&image, &ix));
   feature("builtin_commands", || builtins::install(&image, &ix));
   let header = X86_CODE.then(|| headers::locate(&image, &ix));
   feature("accessories", || accessories::install(&image, &ix));
   feature("profile_roles", || roles::install(&ix));
   feature("members", || members::install(&image, &ix));
   feature("channels", || channels::install(&image, &ix));
   if let Some(header) = header {
      feature("headers", || headers::install(&image, header));
      feature("message", || message::install(&ix));
   } else {
      #[cfg(arm64_desktop)]
      feature("headers", || headers::arm64::install(&image, &ix));
   }
   feature("counts", || counts::install(&image, &ix));
   feature("server_tooltip", || server_tooltip::install(&image, &ix));
   feature("folder_icons", || folder_icons::install(&image, &ix));
   feature("server_list", || server_list::install(&image, &ix));
   feature("avatar_viewer", || avatar_viewer::install(&image, &ix));
   #[cfg(x86_desktop)]
   feature("favorite_media", || favorite_media::install(&image, &ix));
   feature("icons", || icons::install(&image, &ix));
   feature("composer", || composer::install(&ix));
   feature("composer_buttons", || composer::buttons::install(&image, &ix));
   feature("gif_picker", || gif_picker::install(&image, &ix));
   feature("gif_search_label", || gif_search_label::install(&image, &ix));
   feature("user_panel", || user_panel::install(&image, &ix));
   if X86_CODE {
      views::install(&ix);
   }
   feature("spotify", || spotify::install(&ix));
   feature("sidebar", || sidebar::install(&image, &ix));
   feature("forward", || forward::install(&ix));
   feature("forward_to_self", || forward_to_self::install(&ix));
   feature("no_onboarding_delay", || no_onboarding_delay::install(&ix));
   feature("no_push_to_talk", || no_push_to_talk::install(&ix));
   feature("no_unblock_to_jump", || no_unblock_to_jump::install(&ix));
   feature("keep_image_links", || keep_image_links::install(&ix));
   feature("floor_relative_time", || floor_relative_time::install(&ix));
   feature("alt_krisp", || alt_krisp::install(&image, &ix));
   tweak_patches::install(&ix);
   feature("hover_bar", || hover_bar::install(&ix));
   feature("user_link", || user_link::install(&ix));
   feature("reactions", || reactions::install(&ix));
   feature("super_reactions", || super_reactions::install(&image, &ix));
   #[cfg(target_os = "linux")]
   feature("titlebar", || titlebar::install(&image, &ix));
   feature("toolbar", || toolbar::install(&image, &ix));
   feature("badges", || badges::install(&image, &ix));
   feature("profile", || profile::install(&image, &ix));
   feature("emoji", || emoji::install(&image, &ix));
   feature("sticker", || sticker::install(&image, &ix));
   #[cfg(any(x86_desktop, arm64_desktop))]
   feature("gif_paste", || gif_paste::install(&image, &ix));
   #[cfg(all(x86_desktop, windows))]
   feature("clipboard_paste", || clipboard_paste::install(&image, &ix));
   feature("stream", || stream::install(&image, &ix));
   #[cfg(all(target_os = "linux", x86_desktop))]
   feature("wheel", || wheel::install(&image, &ix));
   #[cfg(x86_desktop)]
   feature("message_fade", || message_fade::install(&image, &ix));
   feature("call_buttons", || call_buttons::install(&image, &ix));
   feature("call_idle_dm", || call_idle::install_dm(&image, &ix));
   feature("call_idle_afk", || call_idle::install_guild_afk(&image, &ix));
   feature("sound_volume", || sound_volume::install(&image, &ix));
   feature("gpui_font", || gpui_font::install(&image, &ix));
   feature("mana_theme", || mana_theme::install(&image, &ix));
   feature("gpui_theme", || gpui_theme::install(&image, &ix));
   feature("window_frames", || frames::install(&ix));
   feature("os_redraw", || Os::install(&image, &ix));
   #[cfg(target_os = "macos")]
   feature("krisp", || krisp::install(&image));
   #[cfg(target_os = "linux")]
   feature("shortcuts", shortcuts::linux::install);
   let walked = located::get("registry::gateway", || {
      GatewayRegistry::locate(&image)
         .map(|walked| walked.entries().to_vec())
         .map_err(|err| err.to_string())
   });
   let registry = walked.map_or_else(
      // Walked again for the runtime's own error.
      |_| phoenix_runtime::hook(&image),
      |entries| phoenix_runtime::hook_walked(&image, GatewayRegistry::from_entries(entries)),
   );
   critical(
      "gateway",
      registry.as_ref().map(|_| ()).map_err(ToString::to_string),
   );
   if registry.is_ok() {
      // Before the direct-call hooks: READY is found from the handler's first
      // call, which reads as the hook's jump once the handler is hooked.
      feature("ready", || ready::install(&image, &ix));
      #[cfg(arm64_desktop)]
      feature("direct_calls", || route_direct_calls(&image));
      discord::install(&image, &ix);
      critical(
         "discord",
         require(discord::hooked(), "the HTTP transport is not hooked"),
      );
      feature("gateway_send", || gateway_send::install(&image, &ix));
      feature("dispatch_observers", || observers::install(&image, &ix));
      feature("optimistic_delete", || {
         accessories::install_optimistic_delete(&image, &ix);
      });
      feature("pending_delete", || pending_delete::install(&image, &ix));
   }
   #[cfg(arm64_desktop)]
   feature("message_writer", || message::writer::install(&ix));
   health::log_summary();
   located::save();
   // The indexes are tens of MB and nothing reads them after startup.
   drop(ix);
   *PREPARED.lock().unwrap_or_else(PoisonError::into_inner) = Some((image, registry?));
   Ok(())
}

/// Opens the access gate for testing Discord without the plugin runtime.
pub fn open_gate_only(home: &Path) -> Result<(), Error> {
   phoenix_runtime::set_platform(&Desktop);
   let image = phoenix_runtime::target()?;
   let ix = located::LazyIndex::new(&image);
   let _ = open_access_gate(&image, &ix);
   open_gate_extras(&image, &ix);
   match config::read(home) {
      Some(config) if config.patch_build_expiry => {
         remove_build_expiry(&image, &ix);
      },
      Some(_) => {},
      None => log::warn!(
         "launcher.conf exists but cannot be read, leaving build expiry as shipped"
      ),
   }
   #[cfg(windows)]
   restart::install(&image);
   Ok(())
}

/// Starts phoenix inside Desktop Phoenix, on what [`prepare`] hooked.
pub fn start(home: PathBuf, bundled: Vec<Plugin>) -> Result<Started, Error> {
   cred_watch::install(&home);
   #[cfg(windows)]
   link_open::install();
   safe_mode::begin(&home);
   mana_theme::load_persisted(&home);
   // `recovery` stages plugins for the loader it installs on every OS.
   phoenix_runtime::update::adopt_staged(&home, &home.join("plugins"));
   if let Err(err) = phoenix_runtime::initial_plugins::prepare_desktop(&home) {
      log::warn!("default plugins: {err}");
   }
   let prepared = PREPARED
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .take();
   if let Some((image, registry)) = prepared {
      return phoenix_runtime::start_hooked(&Desktop, image, registry, home, bundled);
   }
   let started = (|| {
      let image = phoenix_runtime::target()?;
      let registry = phoenix_runtime::hook(&image)?;
      let ix = located::LazyIndex::new(&image);
      discord::install(&image, &ix);
      gateway_send::install(&image, &ix);
      observers::install(&image, &ix);
      phoenix_runtime::start_hooked(&Desktop, image, registry, home, bundled)
   })();
   // Without a runtime `started` never runs, so the offer to update is made
   // here.
   if started.is_err() && !health::snapshot().critical_failures().is_empty() {
      recovery::start();
   }
   started
}

/// Desktop Phoenix shows "This app isn't available for your account" from
/// `libdiscord_ops_surfaces::client_access::ClientAccessGate`, and blocks the
/// login on it. One function reads it (1 blocked, 2 no gate, also what a
/// missing value reads as), and the gate is only considered while it is not 2:
/// its small caller is `signed_in && access(..) != 2`. This makes it return 2.
/// Discord settles on the gate within its first frames, so the loader calls
/// this from `DllMain` or the constructor, before Discord's own code.
fn open_access_gate(
   image: &Image<'static>,
   ix: &crate::located::LazyIndex<'_>,
) -> Result<(), String> {
   /// `mov al, 2; ret`
   const ALLOWED: [u8; 3] = [0xB0, 0x02, 0xC3];

   let allowed = if X86_CODE {
      &ALLOWED[..]
   } else {
      &phoenix_sigs::locate::NO_GATE[..]
   };
   let access = located::ACCESS_GATE
      .get(ix)
      .inspect_err(|err| log::warn!("access gate: {err}, leaving it"))?;
   // SAFETY: Discord's own code, written from `DllMain` or the constructor
   // before it runs.
   match unsafe { image.write_code(access, allowed) } {
      Ok(()) => {
         log::info!("access gate: open");
         Ok(())
      },
      Err(err) => {
         log::error!("access gate: {err}");
         Err(err.to_string())
      },
   }
}

/// What opens beside the gate: message alerts a gated client drops, and on
/// macOS the webview stacking hCaptcha needs.
fn open_gate_extras(image: &Image<'static>, ix: &located::LazyIndex<'_>) {
   health::feature("notification_gate", || close_enforced(image, ix));
   // Linux's webviews have no frame to order under.
   #[cfg(target_os = "macos")]
   if !X86_CODE {
      health::feature("webview_pages", || keep_pages_over_frame(image, ix));
   }
}

/// Makes `client_access::enforced` answer false, so no check drops message
/// alerts for a gated account, notifications and their sounds included.
fn close_enforced(image: &Image<'static>, ix: &located::LazyIndex<'_>) {
   use phoenix_sigs::locate::{RETURN_FALSE, X86_RETURN_FALSE};
   let answer: &[u8] = if X86_CODE { &X86_RETURN_FALSE } else { &RETURN_FALSE };
   let enforced = located::get("locate::access_enforced", || {
      phoenix_sigs::locate::access_enforced(ix).map(|func| func.start)
   });
   // SAFETY: as for the access function in `open_access_gate`.
   match enforced.map(|at| unsafe { image.write_code(at, answer) }) {
      Ok(Ok(())) => log::info!("access gate: not enforced, message alerts are on"),
      Ok(Err(err)) => log::error!("access gate: {err}"),
      Err(err) => log::warn!("access gate: {err}, message alerts stay off"),
   }
}

/// Keeps macOS embedded webviews above `GPUIView` so mouse clicks reach
/// interactive modals like hCaptcha (release builds ignore
/// `LIBDISCORD_MAC_PAGES_OVER_FRAME`).
#[cfg(target_os = "macos")]
fn keep_pages_over_frame(image: &Image<'static>, ix: &located::LazyIndex<'_>) {
   let func = match located::get("macos::pages_under_frame", || {
      phoenix_sigs::locate::macos::pages_under_frame(ix)
   }) {
      Ok(func) => func,
      Err(err) => {
         log::warn!("webview pages_under_frame: {err}, leaving it");
         return;
      },
   };
   // SAFETY: Discord's own code, written from the constructor before it runs.
   match unsafe { image.write_code(func, &phoenix_sigs::locate::RETURN_FALSE) } {
      Ok(()) => log::info!("webview: pages_under_frame disabled @ {func:#x}"),
      Err(err) => log::error!("webview pages_under_frame: {err}"),
   }
}

/// Hooks every gateway handler's entry directly on arm64: some hosts call a
/// handler directly past the registry (macOS deletes your own message that
/// way). Each stub passes its own trampoline in `x3` so events missing from the
/// registry still fall back to Discord's original handler.
#[cfg(arm64_desktop)]
fn route_direct_calls(image: &Image<'static>) {
   let detour = phoenix_runtime::gateway::entry_detour_with_fallback();
   let handlers = phoenix_runtime::gateway::handlers();
   let mut hooked = 0;
   for &handler in &handlers {
      // SAFETY: runs from `prepare` before Discord's threads; the fallback
      // stub passes `trampoline` in `x3` and preserves `x0..=x2`, and the
      // registry is pointed at the trampoline before anything can call either.
      match unsafe { image.hook_entry_with_fallback(handler, detour) } {
         Ok(trampoline) => {
            phoenix_runtime::gateway::call_handler_through(handler, trampoline);
            hooked += 1;
         },
         Err(err) => log::warn!("desktop: gateway handler {handler:#x} not hooked: {err}"),
      }
   }
   log::info!(
      "desktop: {hooked} of {} gateway handlers hooked for direct calls",
      handlers.len()
   );
}

/// Rewrites `build_expiry`'s state to its own "not expiring" path, so a build
/// past its 14-day window keeps connecting instead of dropping the gateway
/// and blocking on "Build expired".
fn remove_build_expiry(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let found = match located::BUILD_EXPIRY.get(ix) {
      Ok(found) => found,
      Err(err) => {
         log::warn!("build expiry: {err}, leaving it");
         return;
      },
   };
   // The function's own "not expiring" tail, which reads nothing relative to
   // where it runs.
   let Some(never) = image.read(found.tail, found.len).map(<[u8]>::to_vec) else {
      log::warn!("build expiry: the tail at {:#x} is not mapped, leaving it", found.tail);
      return;
   };
   // SAFETY: Discord's own code, written from `DllMain` or the constructor
   // before it runs.
   match unsafe { image.write_code(found.state, &never) } {
      Ok(()) => log::info!("build expiry: off"),
      Err(err) => log::error!("build expiry: {err}"),
   }
}

/// The server `channel` is in, remembered for the last channel asked about,
/// since `here` runs on every draw. A miss is asked again after a while, as
/// the channel may not be cached yet.
fn here_guild(database: &Path, channel: u64) -> Option<u64> {
   const RETRY: Duration = Duration::from_secs(3);
   static LAST: Mutex<Option<(PathBuf, u64, Option<u64>, std::time::Instant)>> = Mutex::new(None);
   let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
   if let Some((path, known, guild, at)) = last.as_ref()
      && *known == channel
      && path == database
      && (guild.is_some() || at.elapsed() < RETRY)
   {
      return *guild;
   }
   let guild = phoenix_runtime::markup::channel_guild(database, channel);
   *last = Some((database.to_path_buf(), channel, guild, std::time::Instant::now()));
   guild
}

/// Opens Cindercord's settings on the tab named in `body` (its id or title;
/// empty opens the first tab), for the debug shell's `POST /ui/settings`.
fn open_settings_tab(body: &[u8]) -> remote::Reply {
   let tab = String::from_utf8_lossy(body).trim().to_owned();
   let tab = if tab.is_empty() {
      "plugins"
   } else {
      tab.as_str()
   };
   match settings_pages::open_tab(tab) {
      Ok(()) => {
         crate::modal::force_redraw();
         remote::ok_json(&Done::Started)
      },
      Err(SurfaceError::Invalid) => {
         remote::err(
            "400 Bad Request",
            "unknown tab; try themes, plugins, catalog, equicord, general, updater",
         )
      },
      Err(_) => {
         remote::err(
            "503 Service Unavailable",
            "the settings window can't open in this build",
         )
      },
   }
}

impl Platform for Desktop {
   fn send(&self, request: &Request) -> Result<Response, FetchError> {
      fetch::send(request)
   }

   fn query(&self, database: &Path, sql: &str, args: &[String]) -> Result<Rows, StoreError> {
      phoenix_runtime::store::sqlite(database, sql, args)
   }

   fn discord(
      &self,
      method: &str,
      path: &str,
      headers: Vec<(String, String)>,
      body: Vec<u8>,
   ) -> Result<Response, DiscordError> {
      discord::send(method, path, headers, body)
   }

   fn authorize(&self, request: &Authorization) -> Result<String, DiscordError> {
      discord::authorize(request)
   }

   fn command(&self, name: &str, request: &str) -> Result<String, DiscordError> {
      client_commands::run(request).map_err(|err| {
         match err {
            client_commands::Error::Unavailable => DiscordError::NoCommands,
            client_commands::Error::Pending => {
               DiscordError::CommandPending {
                  name: name.to_owned(),
               }
            },
            client_commands::Error::Reply => {
               DiscordError::Command {
                  name:    name.to_owned(),
                  message: "the reply is not UTF-8".to_owned(),
               }
            },
         }
      })
   }

   fn front_account(&self) -> FrontAccount {
      // Discord's own record of the account switched to last, a file it
      // writes on every switch. Asking a client instead runs Discord's
      // command runner, which takes the store's lock and panics on a thread
      // already holding it for write, as a plugin's gateway hook does.
      let Some(state) = phoenix_runtime::state() else {
         return FrontAccount::NotReady;
      };
      phoenix_runtime::store::main_account(&state.files_dir())
         .and_then(|id| id.parse().ok())
         .map_or(FrontAccount::Untracked, FrontAccount::User)
   }

   fn mount_button(
      &self,
      _plugin: &str,
      slot: MountSlot,
      id: u64,
      button: &ButtonSpec,
   ) -> Result<(), UiRefusal> {
      let drawn = match slot {
         MountSlot::ComposerActions => buttons::hooked(),
         MountSlot::AccountActions => buttons::account_hooked(),
         MountSlot::HeaderActions => toolbar::ready(),
         MountSlot::ServerList => server_list::ready(),
         MountSlot::GifPicker => gif_picker::buttons_ready(),
      };
      if !drawn {
         return Err(UiRefusal::NotFoundInThisBuild);
      }
      MOUNTED
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .insert(id, slot);
      self.update_button(id, button);
      Ok(())
   }

   fn update_button(&self, id: u64, button: &ButtonSpec) {
      const ACCENT: u32 = 0xFF58_65F2;
      // Danger looks like the account row's muted mic: a `status-danger` icon
      // on a box that darkens the panel by about 22% (measured, no Mana token
      // holds it).
      const DIMMED: u32 = 0x3800_0000;

      let slot = MOUNTED
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .get(&id)
         .copied();
      let label = button.label.clone();
      let danger = button.style == ButtonStyle::Danger;
      let tint = if danger {
         Some(mana_theme::color_to_argb(
            mana_theme::read_token("status-danger")
               .unwrap_or_else(|| mana_theme::sunbird_palette().danger),
         ))
      } else {
         button.active.then_some(ACCENT)
      };
      let background = danger.then_some(DIMMED);
      match slot {
         Some(slot @ (MountSlot::ComposerActions | MountSlot::AccountActions)) => {
            let place = if slot == MountSlot::AccountActions {
               buttons::Place::Account
            } else {
               buttons::Place::Composer
            };
            let icon = button.icon.as_ref().and_then(icons::path);
            buttons::set(place, buttons::Button {
               id,
               label,
               tint,
               background,
               icon,
            });
         },
         Some(MountSlot::HeaderActions) => {
            let name = match &button.icon {
               Some(IconSpec::Mana(name)) => Some(name.as_str()),
               Some(IconSpec::Svg(_) | IconSpec::Url(_)) | None => None,
            };
            // The toolbar draws only Mana icons, so anything else shows the
            // plugin glyph.
            let icon = context_menu::map_icon(name).or_else(|| context_menu::map_icon(None));
            if let Some(icon) = icon {
               toolbar::set(id, icon, label, 0);
            }
         },
         Some(MountSlot::ServerList) => server_list::set(server_list::Button {
            id,
            label,
            icon: button.icon.as_ref().and_then(icons::path),
         }),
         Some(MountSlot::GifPicker) => gif_picker::set_button(
            buttons::Button {
               id,
               label,
               tint,
               background,
               icon: button.icon.as_ref().and_then(icons::path),
            },
            button.menu.clone(),
         ),
         None => {},
      }
   }

   fn unmount(&self, id: u64) {
      let slot = MOUNTED
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .remove(&id);
      match slot {
         Some(MountSlot::ComposerActions | MountSlot::AccountActions) => buttons::remove(&[id]),
         Some(MountSlot::HeaderActions) => toolbar::remove(id),
         Some(MountSlot::ServerList) => server_list::remove(&[id]),
         Some(MountSlot::GifPicker) => gif_picker::remove(id),
         None => folder_icons::remove(id),
      }
   }

   fn set_folder_icon(&self, id: u64, folder: u64, url: &str) -> Result<(), UiRefusal> {
      if folder_icons::set(id, folder, url) {
         Ok(())
      } else {
         Err(UiRefusal::NotFoundInThisBuild)
      }
   }

   fn add_shortcut(&self, id: u64, mut shortcut: ShortcutSpec) -> Result<(), UiRefusal> {
      shortcut.key = shortcuts::key_name(&shortcut.key).ok_or(UiRefusal::NotFoundInThisBuild)?;
      shortcuts::hold_wasm(id, shortcut);
      Ok(())
   }

   fn remove_shortcut(&self, id: u64) {
      shortcuts::release_wasm(id);
   }

   fn user_panels(&self) -> Result<(), UiRefusal> {
      if user_panel::hooked() {
         Ok(())
      } else {
         Err(UiRefusal::NotFoundInThisBuild)
      }
   }

   fn show_user_panel(&self, id: u64, panel: Option<&PanelSpec>) {
      let Some(panel) = panel else {
         user_panel::remove(&[id]);
         return;
      };
      user_panel::set(user_panel::Panel {
         id,
         image: panel.image.clone(),
         title: panel.title.clone(),
         subtitle: panel.subtitle.clone(),
         progress: panel.progress.as_ref().map(|progress| {
            user_panel::Progress {
               value: progress.value,
               start: progress.start.clone(),
               end:   progress.end.clone(),
            }
         }),
         buttons: panel
            .buttons
            .iter()
            .map(|button| {
               user_panel::Button {
                  id:     button.id,
                  label:  button.label.clone(),
                  icon:   button.icon.as_ref().and_then(icons::path),
                  active: button.active,
               }
            })
            .collect(),
      });
   }

   fn remove_user_panel(&self, id: u64) {
      user_panel::remove(&[id]);
   }

   fn open_page(&self, id: u64, page: &PageSpec) -> Result<(), UiRefusal> {
      if !modal::hooked() {
         return Err(UiRefusal::NotFoundInThisBuild);
      }
      let dismissed: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
         PAGES
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&id);
         modal::recycle_sliders(id);
         phoenix_runtime::wasm_page_event(id, PageEvent::Dismissed);
      });
      let shown = modal::open_page_closing(page_modal(id, page), Some(dismissed));
      PAGES
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .insert(id, shown);
      Ok(())
   }

   fn update_page(&self, id: u64, page: &PageSpec) {
      let shown = PAGES
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .get(&id)
         .copied();
      if let Some(shown) = shown {
         modal::replace_page(shown, page_modal(id, page));
      }
   }

   fn close_page(&self, id: u64) {
      let shown = PAGES
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .remove(&id);
      if let Some(shown) = shown {
         modal::close_page(shown);
      }
      modal::recycle_sliders(id);
   }

   fn take(&self, plugin: &str, tweak: Tweak) -> Result<Holding, UiRefusal> {
      let hold = match tweak {
         Tweak::HideFriendRequestCount => Hold::HiddenCount(Count::FriendRequests),
         Tweak::HideMessageRequestCount => Hold::HiddenCount(Count::MessageRequests),
         Tweak::KeepDmCalls => Hold::CallIdleOff(Timer::DmCall),
         Tweak::NoAfkMove => Hold::CallIdleOff(Timer::GuildAfk),
         Tweak::SaveAvatars => Hold::AvatarViewer,
         Tweak::FavoriteMedia => Hold::FavoriteMedia,
         Tweak::CollapseChannels => Hold::CollapsedChannels,
         Tweak::ExpandProfileRoles => Hold::ExpandRoles,
         Tweak::StayAfterForward => Hold::StayAfterForward,
         Tweak::OpenUnloadedUsers => Hold::OpenUnloadedUsers,
         Tweak::SuperReactions => Hold::SuperReactions,
         Tweak::SpotifyKeepPlayingInVoice => Hold::Spotify(spotify::Tweak::NoAutoPause),
         Tweak::SpotifyKeepActivityWhenIdle => Hold::Spotify(spotify::Tweak::IdleActivity),
         Tweak::UnlockStreamQuality => Hold::StreamQuality,
         Tweak::WheelLineHeight if cfg!(all(target_os = "linux", x86_desktop)) => {
            Hold::WheelLineHeight
         },
         Tweak::NativeTitlebar if cfg!(target_os = "linux") => Hold::NativeTitlebar,
         Tweak::NoAnimationMessageFade if cfg!(x86_desktop) => Hold::NoMessageFade,
         Tweak::CtrlEnterSend if cfg!(any(x86_desktop, target_os = "macos")) => Hold::CtrlEnterSend,
         Tweak::GifPaste => Hold::GifPaste,
         Tweak::QuickReactions(count) if (1..=reactions::MOST).contains(&count) => {
            Hold::QuickReactions(count)
         },
         Tweak::SoundVolume(percent) if percent <= 100 => Hold::SoundVolume(percent),
         Tweak::QuickReactions(_) | Tweak::SoundVolume(_) => return Err(UiRefusal::Failed),
         Tweak::NoHaptics
         | Tweak::WheelLineHeight
         | Tweak::NativeTitlebar
         | Tweak::NoAnimationMessageFade
         | Tweak::CtrlEnterSend => {
            return Err(UiRefusal::NotOnThisPlatform);
         },
         Tweak::NoF1 => Hold::NoF1,
         Tweak::SolidSurfaces => Hold::SolidSurfaces,
         Tweak::NoOnboardingDelay => Hold::NoOnboardingDelay,
         Tweak::NoPushToTalk => Hold::NoPushToTalk,
         Tweak::NoUnblockToJump => Hold::NoUnblockToJump,
         Tweak::KeepImageLinks => Hold::KeepImageLinks,
         Tweak::FloorRelativeTime => Hold::FloorRelativeTime,
         Tweak::ForwardToSelf => Hold::ForwardToSelf,
         Tweak::AltKrisp => Hold::AltKrisp,
         Tweak::GifSearchTenor => Hold::GifSearchLabel(gif_search_label::Label::Tenor),
         Tweak::GifSearchGiphy => Hold::GifSearchLabel(gif_search_label::Label::Giphy),
         Tweak::BypassPinPrompt => Hold::Patch(Patch::BypassPinPrompt),
         Tweak::SkipBlockedProfilePrompt => Hold::Patch(Patch::SkipBlockedProfilePrompt),
         Tweak::CancelFriendRequest => Hold::Patch(Patch::CancelFriendRequest),
         Tweak::NoForwardNsfwCheck => Hold::Patch(Patch::NoForwardNsfwCheck),
         Tweak::ShowPollVoteCounts => Hold::Patch(Patch::ShowPollVoteCounts),
         Tweak::AdvancedPermissions => Hold::Patch(Patch::AdvancedPermissions),
         Tweak::NoPermissionLockout => Hold::Patch(Patch::NoPermissionLockout),
         Tweak::NoOnboardingRequirements => Hold::Patch(Patch::NoOnboardingRequirements),
         Tweak::SpotifyPremium => Hold::Patch(Patch::SpotifyPremium),
         Tweak::NormalizeMessageLinks => Hold::Patch(Patch::NormalizeMessageLinks),
         Tweak::MoreUserTags => Hold::Patch(Patch::MoreUserTags),
         Tweak::NoDefaultHangStatus => Hold::Patch(Patch::NoDefaultHangStatus),
         Tweak::MutedServersActivityBadge => Hold::Patch(Patch::MutedServersActivityBadge),
         Tweak::NoModalAnimation => Hold::Patch(Patch::NoModalAnimation),
         Tweak::NoAdoptTagPrompt => Hold::Patch(Patch::NoAdoptTagPrompt),
         Tweak::NoQuestsOnStartup => Hold::Patch(Patch::NoQuestsOnStartup),
         Tweak::PlainTypingDots => Hold::Patch(Patch::PlainTypingDots),
         Tweak::NoSettingsAnimation => Hold::Patch(Patch::NoSettingsAnimation),
         // Not located in any build yet: answered without a patch module.
         Tweak::FixCodeblockGap
         | Tweak::HideSimplifiedPermissions
         | Tweak::NoMaskedUrlPaste
         | Tweak::NoMirroredCamera
         | Tweak::RemoveActivitySection
         | Tweak::ShowAllBadges
         | Tweak::HideMutedVoiceIndicator
         | Tweak::RemoveChannelSuggestions
         | Tweak::RestoreFileDownloadButton
         | Tweak::ForceRoleIcon
         | Tweak::AccountStandingButton
         | Tweak::ForceOwnerCrown
         | Tweak::SortFriendRequests
         | Tweak::FriendRequestDates => {
            return Err(UiRefusal::NotFoundInThisBuild);
         },
         Tweak::MenuQuickReactions(count) if (1..=menu_quick_reactions::MOST).contains(&count) => {
            Hold::Patch(Patch::MenuQuickReactions(count))
         },
         Tweak::MenuQuickReactions(_) => return Err(UiRefusal::Failed),
      };
      holds::take(plugin, hold)
         .map(Holding::Tweak)
         .ok_or(UiRefusal::NotFoundInThisBuild)
   }

   fn hide(&self, plugin: &str, id: &str) -> Result<Holding, UiRefusal> {
      let hold = match id {
         "composer.gift" => Hold::HiddenGift,
         "dm.call" => Hold::HiddenCalls,
         _ => {
            let row = composer::Row::named(id).ok_or(UiRefusal::NotOnThisPlatform)?;
            Hold::HiddenRow(row)
         },
      };
      holds::take(plugin, hold)
         .map(Holding::Hidden)
         .ok_or(UiRefusal::NotFoundInThisBuild)
   }

   fn let_go(&self, holding: Holding) {
      match holding {
         Holding::Tweak(id) | Holding::Hidden(id) => holds::release(id),
      }
   }

   fn pickers(&self, picker: Picker, on: bool) {
      match picker {
         Picker::Emoji => emoji::unlock_wasm(on),
         Picker::Sticker => sticker::set_wasm(on),
      }
   }

   fn here(&self) -> Here {
      #[derive(serde::Deserialize)]
      struct Me {
         id: String,
      }

      #[derive(serde::Deserialize)]
      struct Selected {
         channel_id: Option<String>,
      }

      let Some(files) = phoenix_runtime::state().map(phoenix_runtime::State::files_dir) else {
         return Here::default();
      };
      let Ok(database) = store::database(&files) else {
         return Here::default();
      };
      #[cfg(any(x86_desktop, arm64_desktop))]
      let drawn = composer::input::drawn_channel();
      #[cfg(not(any(x86_desktop, arm64_desktop)))]
      let drawn = None::<u64>;
      let meta = |key| store::meta(&database, key).ok().flatten();
      let selected = || {
         meta("selected")
            .and_then(|raw| serde_json::from_str::<Selected>(&raw).ok())
            .map(|selected| selected.channel_id.filter(|id| !id.is_empty()))
      };
      // Windows reads the store with its WAL, so `selected` is the channel
      // open right now, and none on Friends or Home. The message box drawn
      // last can be a profile's "Message @user" box (a DM) or one left
      // behind, so it only stands in where `selected` lags.
      let channel = if cfg!(windows) {
         selected().unwrap_or_else(|| drawn.map(|channel| channel.to_string()))
      } else {
         drawn.map(|channel| channel.to_string()).or_else(|| selected().flatten())
      };
      let guild = channel
         .as_deref()
         .and_then(|channel| channel.parse().ok())
         .and_then(|channel| here_guild(&database, channel))
         .map(|guild| guild.to_string());
      Here {
         channel,
         guild,
         me:      meta("me")
            .and_then(|raw| serde_json::from_str::<Me>(&raw).ok())
            .map(|me| me.id),
      }
   }

   #[cfg(any(x86_desktop, arm64_desktop))]
   fn insert_composer(&self, text: &str) -> Result<(), UiRefusal> {
      composer::input::insert(self, text)
   }

   fn double_taps(&self, on: bool) -> Result<(), UiRefusal> {
      double_click::set_wasm_active(on);
      Ok(())
   }

   fn command_added(
      &self,
      command: &phoenix_runtime::WasmCommand,
   ) -> Result<(), phoenix_runtime::CommandRefusal> {
      commands::add_wasm(command)
   }

   fn command_removed(&self, id: u64) {
      commands::remove_wasm(id);
   }

   fn themes(&self) -> Result<Vec<ThemeInfo>, LookError> {
      if !gpui_theme::is_supported() {
         return Err(LookError::NotOnThisPlatform);
      }
      Ok(gpui_theme::list(&looks::themes_dir())
         .into_iter()
         .map(|theme| {
            ThemeInfo {
               file:        theme.file,
               name:        theme.name,
               description: theme.description,
               author:      theme.author,
            }
         })
         .collect())
   }

   fn set_look(&self, id: u64, look: &Look) -> Result<(), LookError> {
      let owner = looks::Owner::Wasm(id);
      match look {
         Look::ThemeFile(file) => looks::apply_file(owner, file).map_err(LookError::Failed),
         Look::ThemeCss(css) => {
            if !gpui_theme::is_supported() {
               return Err(LookError::NotOnThisPlatform);
            }
            looks::set_css(owner, css)
               .then_some(())
               .ok_or_else(|| LookError::Failed("the CSS sets no supported tokens".to_owned()))
         },
         Look::Fonts { main, mono } => {
            if !gpui_font::is_supported() {
               return Err(LookError::NotOnThisPlatform);
            }
            looks::set_fonts(owner, main, mono);
            Ok(())
         },
      }
   }

   fn drop_look(&self, id: u64) {
      looks::release(&looks::Owner::Wasm(id));
   }

   fn open_themes_folder(&self) -> Result<(), LookError> {
      let dir = looks::themes_dir();
      std::thread::spawn(move || gpui_theme::open_dir(&dir));
      Ok(())
   }

   fn font_families(&self) -> Result<Vec<String>, LookError> {
      if !gpui_font::is_supported() {
         return Err(LookError::NotOnThisPlatform);
      }
      Ok(gpui_font::families())
   }

   fn restart(&self) -> Result<(), LookError> {
      recovery::restart().map_err(LookError::Failed)
   }

   fn drawn_message(&self, id: u64) -> Option<Arc<str>> {
      rows::json(id)
   }

   fn native_query(&self, what: &str) -> Option<String> {
      #[cfg(target_os = "linux")]
      if let Some(target) = what.strip_prefix("window-input:") {
         return shortcuts::linux::query_window_input(target);
      }
      match what {
         "draw-hooked" => Some(gpui_theme::draw_hooked().to_string()),
         "frames" => Some(frames::available().to_string()),
         _ => None,
      }
   }

   fn request_frames(&self) {
      Os::request_frames();
   }

   fn animate_frames(&self, on: bool) -> bool {
      frames::set_animating(on)
   }

   fn present_again(&self, pace_with_display: bool) {
      frames::present_again(pace_with_display);
   }

   fn copy(&self, text: &str) -> Result<(), UiRefusal> {
      phoenix_ui_desktop::copy(text).map_err(|err| {
         log::warn!("copy: {err}");
         UiRefusal::Failed
      })
   }

   fn open_url(&self, url: &str) -> Result<(), UiRefusal> {
      phoenix_ui_desktop::open_url(url).map_err(|err| {
         log::warn!("open {url}: {err}");
         UiRefusal::Failed
      })
   }

   fn init(&self, ctx: &Ctx<'_>) -> rquickjs::Result<()> {
      ctx.store_userdata(js::Desktop::default())
         .map_err(|err| rquickjs::Exception::throw_internal(ctx, &err.to_string()))?;
      Ok(())
   }

   fn api<'js>(
      &self,
      ctx: &Ctx<'js>,
      plugin: &str,
      permissions: &Permissions,
      api: &Object<'js>,
      messages: &Object<'js>,
   ) -> rquickjs::Result<()> {
      // The console holds every permission, so it gets this too.
      if permissions.allows(Permission::Native) {
         api.set("native", js::native::object(ctx)?)?;
      }
      js::ui::desktop_patch_api(ctx, plugin, api, messages)
   }

   fn unload(&self, ctx: &Ctx<'_>, plugin: &str) {
      js::unload(ctx, plugin);
   }

   fn staff(&self, image: &'static Image<'static>) {
      staff::start(image);
   }

   fn gateway(&self, store: *mut c_void) {
      // SAFETY: every registry handler takes the store state first, and this
      // runs inside one.
      unsafe { staff::apply(store) };
   }

   fn before_plugins(&self, home: &Path) {
      equicord_import::run(home);
   }

   fn started(&self, _first_run: bool, _plugins: &[String]) {
      // The start thread usually gets here before Discord's first frame, so a
      // hidden saved theme doesn't flash.
      looks::follow_theme_plugins();
      let Some(state) = phoenix_runtime::state() else {
         return;
      };
      let _ = std::fs::create_dir_all(state.plugins_dir());
      phoenix_runtime::initial_plugins::start_downloads();
      // Equicord theme sync reads its folder and fetches theme links off the
      // UI thread, so the Themes tab is current before it is first opened.
      gpui::themes::sync_on_start();
      // Any local process could reach the shell's `/eval` and the session, so
      // it only listens once DevTools is opened, and only for holders of this
      // start's token. `SUNBIRD_DEVTOOLS` starts it at launch, for `dev.ps1`.
      remote::require_token(&state.plugins_dir().with_file_name("debug-shell-token"));
      if std::env::var_os("SUNBIRD_DEVTOOLS").is_some() {
         start_shell();
      }
      phoenix_ui_desktop::start_tray(phoenix_ui_desktop::TrayConfig {
         devtools_url:     Arc::new(start_shell),
         plugins_dir:      state.plugins_dir(),
         on_reload_all:    Some(Arc::new(phoenix_runtime::reload_all)),
         on_check_updates: Some(Arc::new(phoenix_runtime::update::check_now)),
         on_safe_restart:  Some(Arc::new(safe_mode::restart_without_plugins)),
      });
      if let Some(reason) = safe_mode::reason() {
         let why = match reason {
            safe_mode::Reason::Asked => "You restarted without plugins.",
            safe_mode::Reason::Unclean => "Discord crashed or froze twice in a row.",
         };
         phoenix_ui_desktop::notify(
            "Cindercord safe mode",
            Some(&format!(
               "{why} Plugins are off for this start. Restart Discord to load them again."
            )),
         );
      } else {
         let ready_body = format!(
            "Open User Settings -> Cindercord, or press {} for DevTools",
            phoenix_ui_desktop::DEVTOOLS_SHORTCUT
         );
         if phoenix_runtime::first_time("ready-notice", &ready_body) {
            phoenix_ui_desktop::notify("Cindercord ready", Some(&ready_body));
         }
      }
      std::thread::spawn(discord_version::check);
      // An Equicord build whose start() failed is stopped for this run, not left
      // half running; its failure shows once plugins had time to report.
      std::thread::spawn(|| {
         std::thread::sleep(std::time::Duration::from_secs(5));
         gpui::turn_off_failed_equicord();
      });
      match phoenix_ui_desktop::claim_links() {
         Ok(()) | Err(phoenix_ui_desktop::Error::Unsupported) => {},
         Err(err) => log::info!("discord links stay with Discord: {err}"),
      }
      match phoenix_ui_desktop::claim_startup() {
         Ok(()) | Err(phoenix_ui_desktop::Error::Unsupported) => {},
         Err(err) => log::info!("discord startup stays with Discord: {err}"),
      }
      // Read before an update this start installs replaces what it compares.
      let _ = managed::applied();
      let config = config::load();
      if config.auto_update {
         std::thread::spawn(|| {
            phoenix_runtime::update::check_and_notify();
            recovery::refresh_launcher();
         });
      }
      if !health::snapshot().critical_failures().is_empty() {
         recovery::start();
      } else if !config.onboarded {
         onboarding::start();
      }
   }

   fn plugins_changed(&self) {
      looks::follow_theme_plugins();
      backdrop::check_soon();
      plugin_store::plugins_changed();
   }

   fn backdrop_changed(&self) {
      backdrop::changed();
   }

   fn refresh(&self) {
      settings::refresh();
   }

   fn toast(&self, message: &str) {
      phoenix_ui_desktop::toast(message);
   }

   fn banner(
      &self,
      plugin: &str,
      title: &str,
      body: Option<&str>,
      sticky: bool,
      picture: Option<phoenix_runtime::BannerPicture<'_>>,
   ) {
      let shown = notices::show(notices::Notice {
         source:    plugin.to_owned(),
         title:     title.to_owned(),
         body:      body.map(str::to_owned),
         accent:    None,
         duration:  (!sticky).then_some(notices::DURATION),
         pressable: false,
         picture:   picture.map(|picture| {
            notices::Picture {
               url:   picture.url.to_owned(),
               round: picture.round,
            }
         }),
         actions:   Vec::new(),
      });
      if shown.is_none() {
         phoenix_ui_desktop::notify(title, body);
      }
   }

   fn notify(&self, notice: Notice<'_>) {
      match notice {
         Notice::UpdateAvailable(update) => {
            let mut parts = Vec::new();
            if let Some(version) = &update.loader {
               if let Some(why) = managed::kept(version)
                  && !loader_is_installed(version)
               {
                  parts.push(format!(
                     "Cindercord {version} did not apply: {}",
                     why.describe()
                  ));
               } else {
                  let hint = if loader_is_installed(version) {
                     "restart to apply"
                  } else if recovery::installs_loader() {
                     "apply in Cindercord Settings"
                  } else {
                     "restart to update"
                  };
                  parts.push(format!("Cindercord {version} ({hint})"));
               }
            }
            if !update.plugins.is_empty() {
               parts.push(format!("plugins: {}", update.plugins.join(", ")));
            }
            let body = if parts.is_empty() {
               "Open Settings -> Cindercord".to_owned()
            } else {
               parts.join(" · ")
            };
            phoenix_ui_desktop::notify("Cindercord update available", Some(&body));
         },
         Notice::PluginsUpdated(names) if !names.is_empty() => {
            let body = format!("Reloaded: {}", names.join(", "));
            phoenix_ui_desktop::notify("Plugins updated", Some(&body));
         },
         Notice::PluginsUpdated(_) => {},
      }
   }

   fn loader_updates(&self) -> phoenix_runtime::update::LoaderUpdates {
      managed::loader().updates()
   }

   fn discord_build(&self) -> Option<String> {
      discord_version::installed()
   }

   fn update_loader(
      &self,
      slot: phoenix_runtime::update::Slot,
      version: &str,
      update: &phoenix_runtime::update::Update,
   ) {
      let msg = install_update(&slot, version, update).unwrap_or_else(|msg| {
         log::error!("loader update: {msg}");
         format!("Loader update failed: {msg}")
      });
      slot.finish(Some(msg.clone()));
      phoenix_ui_desktop::toast(&msg);
   }

   fn route(&self, request: &remote::Request) -> Option<remote::Reply> {
      let html = || {
         (
            "200 OK",
            "text/html; charset=utf-8",
            phoenix_ui_desktop::DASHBOARD_HTML.as_bytes().to_vec(),
         )
      };
      match (request.method.as_str(), request.path.as_str()) {
         ("GET", "/ui") => Some(html()),
         ("GET", "/") if request.accept.contains("text/html") => Some(html()),
         ("POST", "/ui/devtools") => {
            phoenix_ui_desktop::open_devtools();
            Some(remote::ok_json(&Done::Started))
         },
         ("POST", "/ui/settings") => Some(open_settings_tab(&request.body)),
         ("POST", "/ui/choose") => Some(dialog(&request.body, false)),
         ("POST", "/ui/sheet") => Some(dialog(&request.body, true)),
         ("GET", "/health") => {
            Some(remote::ok_json(&HealthReply {
               patches:        health::snapshot().patches,
               window_seen:    modal::window_seen(),
               modal_rendered: modal::rendered(),
            }))
         },
         // A libdiscord command (`{"type": name, ...args}`) and its JSON reply,
         // for developing plugins. Like `/eval`, it acts as the account.
         ("POST", "/commands") => Some(command_route(&request.body)),
         ("GET", "/themes/tokens") => {
            let names = remote::query_param(&request.query, "names").and_then(|raw| {
               let list: Vec<String> = raw
                  .split(',')
                  .map(|part| part.trim().to_owned())
                  .filter(|part| !part.is_empty())
                  .collect();
               (!list.is_empty()).then_some(list)
            });
            Some(remote::ok_json(&mana_theme::debug_tokens(names.as_deref())))
         },
         ("POST", "/themes/reload") => {
            #[derive(serde::Serialize)]
            struct ReloadReply {
               reloaded: bool,
               active:   bool,
            }
            if mana_theme::is_supported() {
               match mana_theme::reload_active() {
                  Ok(reloaded) => {
                     Some(remote::ok_json(&ReloadReply {
                        reloaded: reloaded.is_some(),
                        active:   reloaded.unwrap_or(false),
                     }))
                  },
                  Err(err) => Some(remote::err("400 Bad Request", &err)),
               }
            } else {
               Some(remote::err(
                  "503 Service Unavailable",
                  "themes are not supported on this build",
               ))
            }
         },
         ("GET", "/themes/quick-css") => {
            #[derive(serde::Serialize)]
            struct QuickCssReply {
               quick_css: String,
            }
            Some(remote::ok_json(&QuickCssReply {
               quick_css: mana_theme::quick_css(),
            }))
         },
         ("POST", "/themes/quick-css") => {
            #[derive(serde::Deserialize)]
            struct QuickCssBody {
               css: String,
            }
            #[derive(serde::Serialize)]
            struct QuickCssSaved {
               saved: bool,
            }
            if !mana_theme::is_supported() {
               return Some(remote::err(
                  "503 Service Unavailable",
                  "themes are not supported on this build",
               ));
            }
            let Ok(parsed) = serde_json::from_slice::<QuickCssBody>(&request.body) else {
               return Some(remote::err(
                  "400 Bad Request",
                  "expected JSON body {\"css\": \"...\"}",
               ));
            };
            match mana_theme::set_quick_css(&parsed.css) {
               Ok(()) => Some(remote::ok_json(&QuickCssSaved { saved: true })),
               Err(err) => Some(remote::err("409 Conflict", &err)),
            }
         },
         #[cfg(windows)]
         ("GET", "/ui/screen") => {
            let holes = remote::query_param(&request.query, "holes").is_some_and(|v| v == "1");
            Some(grab_png(holes))
         },
         #[cfg(windows)]
         ("GET", "/ui/holes") => Some(grab_holes()),
         #[cfg(all(target_os = "macos", debug_assertions))]
         ("GET", "/ui/screen") => Some(screen()),
         #[cfg(all(target_os = "macos", debug_assertions))]
         ("POST", "/ui/input") => Some(input(&request.body)),
         _ => None,
      }
   }

   fn routes(&self) -> &'static str {
      if cfg!(all(target_os = "macos", debug_assertions)) {
         ", GET /ui, POST /ui/devtools, POST /ui/settings, POST /ui/{choose,sheet}, GET /health, \
          POST /commands, GET /themes/tokens, POST /themes/reload, GET /themes/quick-css, POST \
          /themes/quick-css, GET /ui/screen, POST /ui/input"
      } else if cfg!(windows) {
         ", GET /ui, POST /ui/devtools, POST /ui/settings, POST /ui/{choose,sheet}, GET /health, \
          POST /commands, GET /themes/tokens, POST /themes/reload, GET /themes/quick-css, POST \
          /themes/quick-css, GET /ui/screen[?holes=1], GET /ui/holes"
      } else {
         ", GET /ui, POST /ui/devtools, POST /ui/settings, POST /ui/{choose,sheet}, GET /health, \
          POST /commands, GET /themes/tokens, POST /themes/reload, GET /themes/quick-css, POST \
          /themes/quick-css"
      }
   }

   fn about(&self) -> Vec<(&'static str, String)> {
      let health = health::snapshot();
      let failed = health
         .critical_failures()
         .into_iter()
         .chain(health.feature_failures())
         .map(|patch| patch.name)
         .collect::<Vec<_>>();
      let patches = if failed.is_empty() {
         format!("all {} ok", health.patches.len())
      } else {
         format!(
            "{} of {} failed: {}",
            failed.len(),
            health.patches.len(),
            failed.join(", ")
         )
      };
      let mut info = vec![
         ("System", format!("{} ({})", Os::system(), std::env::consts::ARCH)),
         (
            "Discord",
            discord_version::installed().unwrap_or_else(|| "unknown".to_owned()),
         ),
         ("Patches", patches),
      ];
      if config::load().developer_mode {
         info.push(("Cindercord developer mode", "on".to_owned()));
      }
      info
   }

   fn choose(
      &self,
      title: Option<&str>,
      message: Option<&str>,
      options: &[ChoiceSpec],
   ) -> Result<Option<u32>, UiRefusal> {
      let body = message.map(|text| {
         modal::ModalSection::Text {
            title: None,
            text:  text.to_owned(),
         }
      });
      let items = options
         .iter()
         .map(|option| {
            modal::ChoiceOption {
               label:  option.label.clone(),
               danger: option.danger,
            }
         })
         .collect();
      let title = title.unwrap_or("Cindercord").to_owned();
      let picked = modal::ask(title, body, items, Duration::from_secs(600));
      Ok(u32::try_from(picked).ok())
   }

   fn page_control(&self, control: PageControl) -> Result<(), UiRefusal> {
      let drawn = match control {
         PageControl::Segmented => gpui::hosted::has_segmented(),
         PageControl::Progress => gpui::hosted::has_progress(),
         PageControl::Slider => gpui::hosted::has_slider() && modal::has_entities(),
         PageControl::Radio => gpui::hosted::has_radio(),
         PageControl::Checkbox => gpui::hosted::has_checkbox(),
         PageControl::Badge => gpui::hosted::has_badge(),
      };
      if drawn && modal::hooked() && gpui::supports_push_any() {
         Ok(())
      } else {
         Err(UiRefusal::NotFoundInThisBuild)
      }
   }

   fn action_added(&self, action: &WasmAction) -> Result<(), UiRefusal> {
      if !context_menu::supports(action.target) {
         return Err(UiRefusal::NotOnThisPlatform);
      }
      context_menu::wasm_added(action);
      Ok(())
   }

   fn action_removed(&self, action: &WasmAction) {
      context_menu::wasm_removed(action.id);
   }

   fn gif_action_added(&self, action: &WasmGifAction) -> Result<(), UiRefusal> {
      gif_menu::added(action)
   }

   fn gif_action_removed(&self, action: &WasmGifAction) {
      gif_menu::removed(action.id);
   }

   fn hover_button_added(&self, button: &WasmHoverButton) -> Result<(), UiRefusal> {
      hover_bar::added(button)
   }

   fn hover_button_removed(&self, id: u64) {
      hover_bar::removed(id);
   }

   fn surface_call(&self, call: &SurfaceCall<'_>) -> Result<String, SurfaceError> {
      surfaces::call(call)
   }

   fn surface_listened(&self, listener: &SurfaceListener) -> Result<(), SurfaceError> {
      surfaces::listened(listener)
   }

   fn surface_unlistened(&self, listener: &SurfaceListener) {
      surfaces::unlistened(listener);
   }

   fn open_media(&self, items: &[MediaItem], index: usize) -> Result<(), UiRefusal> {
      media_viewer::open(items, index)
   }

   fn media_lens_added(&self, id: u64, lens: MediaLens) -> Result<(), UiRefusal> {
      media_viewer::lens_added(id, lens)
   }

   fn media_lens_removed(&self, id: u64) {
      media_viewer::lens_removed(id);
   }

   fn completions_added(&self, rows: WasmCompletions) -> Result<(), UiRefusal> {
      completions::added(rows)
   }

   fn completions_removed(&self, id: u64) {
      completions::removed(id);
   }

   fn decorator_added(&self, decorator: &WasmDecorator) {
      redecorate(decorator.decoration, None);
   }

   fn decorator_removed(&self, decorator: &WasmDecorator) {
      redecorate(decorator.decoration, None);
   }

   fn pressable_decorations(&self, decoration: Decoration) -> bool {
      matches!(decoration, Decoration::ChannelStart | Decoration::ChannelEnd)
         && channels::hooked()
         && modal::can_listen()
   }

   fn tab_added(&self, tab: &WasmTab) -> Result<(), UiRefusal> {
      context_menu::tab_added(tab);
      Ok(())
   }

   fn tab_removed(&self, tab: &WasmTab) {
      context_menu::tab_removed(tab.id);
   }

   fn show_tab(
      &self,
      _tab: &WasmTab,
      _user: u64,
      id: u64,
      page: &PageSpec,
   ) -> Result<(), UiRefusal> {
      self.open_page(id, page)
   }

   fn redecorate(&self, decorator: &WasmDecorator, id: Option<u64>) {
      redecorate(decorator.decoration, id);
   }
}

/// Forgets what was drawn at `decoration` for `id`, or for every item.
fn redecorate(decoration: Decoration, id: Option<u64>) {
   match decoration {
      Decoration::MessageContent
      | Decoration::MessageHeader
      | Decoration::MessageContentMarkup
      | Decoration::MessageText => accessories::redecorate(id),
      Decoration::ServerTooltip => server_tooltip::redecorate(id),
      Decoration::ProfileSection => profile::redecorate(id),
      Decoration::MemberName
      | Decoration::AuthorName
      | Decoration::ChannelStart
      | Decoration::ChannelEnd => {
         if let Some(place) = members::Place::of(decoration) {
            place.decorations().redecorate(id);
         }
      },
   }
}

/// Below this alpha a pixel of the window lets what's behind it through.
#[cfg(windows)]
const SEE_THROUGH: u8 = 250;

/// `GET /ui/screen`: the window's last whole frame as GPUI drew it, alpha
/// included, so it works while the window is covered. With `holes`, every
/// see-through pixel is painted magenta.
#[cfg(windows)]
fn grab_png(holes: bool) -> remote::Reply {
   let grab = match backdrop::d3d::grab(std::time::Duration::from_secs(3)) {
      Ok(grab) => grab,
      Err(err) => return remote::err("503 Service Unavailable", &err),
   };
   let mut rgba = Vec::with_capacity(grab.bgra.len());
   for pixel in grab.bgra.as_chunks::<4>().0 {
      let [b, g, r, a] = [pixel[0], pixel[1], pixel[2], pixel[3]];
      if holes && a < SEE_THROUGH {
         rgba.extend_from_slice(&[255, 0, 255, 255]);
         continue;
      }
      let straight = |c: u8| {
         if a == 0 {
            0
         } else {
            ((u32::from(c) * 255 + u32::from(a) / 2) / u32::from(a)).min(255) as u8
         }
      };
      rgba.extend_from_slice(&[straight(r), straight(g), straight(b), a]);
   }
   match phoenix_themes::decode::encode_png(grab.width, grab.height, &rgba) {
      Ok(png) => ("200 OK", "image/png", png),
      Err(err) => remote::err("500 Internal Server Error", &err),
   }
}

/// `GET /ui/holes`: where the window's last frame lets the desktop through,
/// as 16-pixel cells joined into rectangles.
#[cfg(windows)]
fn grab_holes() -> remote::Reply {
   const CELL: usize = 16;
   #[derive(serde::Serialize)]
   struct Region {
      x:      usize,
      y:      usize,
      w:      usize,
      h:      usize,
      pixels: usize,
   }
   #[derive(serde::Serialize)]
   struct Holes {
      width:              u32,
      height:             u32,
      see_through_pixels: usize,
      regions:            Vec<Region>,
   }
   let grab = match backdrop::d3d::grab(std::time::Duration::from_secs(3)) {
      Ok(grab) => grab,
      Err(err) => return remote::err("503 Service Unavailable", &err),
   };
   let (width, height) = (grab.width as usize, grab.height as usize);
   let (cols, rows) = (width.div_ceil(CELL), height.div_ceil(CELL));
   let mut counts = vec![0usize; cols * rows];
   let mut total = 0;
   for y in 0..height {
      for x in 0..width {
         if grab.bgra[(y * width + x) * 4 + 3] < SEE_THROUGH {
            counts[(y / CELL) * cols + x / CELL] += 1;
            total += 1;
         }
      }
   }
   let mut seen = vec![false; counts.len()];
   let mut regions = Vec::new();
   for start in 0..counts.len() {
      if counts[start] == 0 || seen[start] {
         continue;
      }
      seen[start] = true;
      let mut stack = vec![start];
      let (mut x0, mut y0, mut x1, mut y1, mut pixels) = (usize::MAX, usize::MAX, 0, 0, 0);
      while let Some(cell) = stack.pop() {
         let (cx, cy) = (cell % cols, cell / cols);
         x0 = x0.min(cx);
         y0 = y0.min(cy);
         x1 = x1.max(cx);
         y1 = y1.max(cy);
         pixels += counts[cell];
         let mut visit = |nx: usize, ny: usize| {
            let next = ny * cols + nx;
            if counts[next] > 0 && !seen[next] {
               seen[next] = true;
               stack.push(next);
            }
         };
         if cx > 0 {
            visit(cx - 1, cy);
         }
         if cx + 1 < cols {
            visit(cx + 1, cy);
         }
         if cy > 0 {
            visit(cx, cy - 1);
         }
         if cy + 1 < rows {
            visit(cx, cy + 1);
         }
      }
      let (x, y) = (x0 * CELL, y0 * CELL);
      regions.push(Region {
         x,
         y,
         w: ((x1 + 1) * CELL).min(width) - x,
         h: ((y1 + 1) * CELL).min(height) - y,
         pixels,
      });
   }
   regions.sort_by(|a, b| b.pixels.cmp(&a.pixels));
   regions.truncate(64);
   remote::ok_json(&Holes {
      width: grab.width,
      height: grab.height,
      see_through_pixels: total,
      regions,
   })
}

#[cfg(all(target_os = "macos", debug_assertions))]
fn screen() -> remote::Reply {
   phoenix_ui_desktop::input::screenshot().map_or_else(
      || remote::err("503 Service Unavailable", "no window to capture"),
      |png| ("200 OK", "image/png", png),
   )
}

/// One input for `POST /ui/input`, in points from the window's top left.
#[cfg(all(target_os = "macos", debug_assertions))]
#[derive(serde::Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum Input {
   Click {
      x:     f64,
      y:     f64,
      #[serde(default)]
      count: u8,
      #[serde(default)]
      right: bool,
   },
   Scroll {
      x:  f64,
      y:  f64,
      #[serde(default)]
      dx: i32,
      dy: i32,
   },
   Text {
      text: String,
   },
   Key {
      key:  KeyName,
      #[serde(default)]
      mods: Vec<Modifier>,
   },
}

#[cfg(all(target_os = "macos", debug_assertions))]
#[derive(Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
enum Modifier {
   Shift,
   Control,
   Option,
   Command,
}

/// A named key, or one character like `"k"`.
#[cfg(all(target_os = "macos", debug_assertions))]
#[derive(serde::Deserialize)]
#[serde(untagged)]
enum KeyName {
   Named(NamedKey),
   Char(char),
}

#[cfg(all(target_os = "macos", debug_assertions))]
#[derive(Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
enum NamedKey {
   Return,
   Tab,
   Escape,
   Backspace,
   Delete,
   Left,
   Right,
   Down,
   Up,
   Home,
   End,
   PageUp,
   PageDown,
}

#[cfg(all(target_os = "macos", debug_assertions))]
fn input(body: &[u8]) -> remote::Reply {
   use phoenix_ui_desktop::input::{
      Key,
      modifier,
   };
   let Ok(input) = serde_json::from_slice::<Input>(body) else {
      return remote::err(
         "400 Bad Request",
         "expected a click, scroll, text or key input",
      );
   };
   let done = match input {
      Input::Click { x, y, count, right } => phoenix_ui_desktop::input::click(x, y, count, right),
      Input::Scroll { x, y, dx, dy } => phoenix_ui_desktop::input::scroll(x, y, dx, dy),
      Input::Text { text } => phoenix_ui_desktop::input::type_text(&text),
      Input::Key { key, mods } => {
         let key = match key {
            KeyName::Char(char) => Key::Char(char),
            KeyName::Named(named) => {
               match named {
                  NamedKey::Return => Key::Return,
                  NamedKey::Tab => Key::Tab,
                  NamedKey::Escape => Key::Escape,
                  NamedKey::Backspace => Key::Backspace,
                  NamedKey::Delete => Key::Delete,
                  NamedKey::Left => Key::Left,
                  NamedKey::Right => Key::Right,
                  NamedKey::Down => Key::Down,
                  NamedKey::Up => Key::Up,
                  NamedKey::Home => Key::Home,
                  NamedKey::End => Key::End,
                  NamedKey::PageUp => Key::PageUp,
                  NamedKey::PageDown => Key::PageDown,
               }
            },
         };
         let flags = mods.into_iter().fold(0, |flags, held| {
            flags
               | match held {
                  Modifier::Shift => modifier::SHIFT,
                  Modifier::Control => modifier::CONTROL,
                  Modifier::Option => modifier::OPTION,
                  Modifier::Command => modifier::COMMAND,
               }
         });
         phoenix_ui_desktop::input::press(key, flags)
      },
   };
   if done {
      remote::ok_json(&Done::Started)
   } else {
      remote::err("503 Service Unavailable", "no window to send input to")
   }
}

/// Opens a native choose or sheet dialog for the dashboard and blocks this
/// request's thread until it is answered.
/// Starts the debug shell if it isn't running and returns the `DevTools` URL.
fn start_shell() -> String {
   remote::set_flag(true);
   remote::ensure_started();
   remote::dashboard_url()
}

fn dialog(body: &[u8], sheet: bool) -> remote::Reply {
   let Ok(request) = serde_json::from_slice::<DialogRequest>(body) else {
      return remote::err("400 Bad Request", "expected a JSON dialog request");
   };
   let options = request
      .options
      .unwrap_or_default()
      .into_iter()
      .map(|item| {
         match item {
            DialogItem::Label(label) => {
               modal::ChoiceOption {
                  label,
                  danger: false,
               }
            },
            DialogItem::Item { label, danger } => modal::ChoiceOption { label, danger },
         }
      })
      .collect::<Vec<_>>();
   let content = if sheet {
      request.text.map(|text| {
         modal::ModalSection::Code {
            title: None,
            text,
            monospace: request.monospace.unwrap_or_default(),
            highlight: request.highlight.unwrap_or_default(),
         }
      })
   } else {
      request
         .message
         .map(|text| modal::ModalSection::Text { title: None, text })
   };
   if content.is_none() && options.is_empty() {
      return remote::err(
         "400 Bad Request",
         if sheet {
            "a sheet needs text"
         } else {
            "a choose dialog needs a message or options"
         },
      );
   }
   let title = request.title.unwrap_or_else(|| "Cindercord".to_owned());
   let index = modal::ask(title, content, options, Duration::from_secs(120));
   remote::ok_json(&DialogAnswer { index })
}

// Only record successful in-app installs. The launcher's version file can
// disagree with the loader on disk after a failed replacement.
static INSTALLED_UPDATE: Mutex<Option<InstalledUpdate>> = Mutex::new(None);

struct InstalledUpdate {
   version: String,
   staged:  Option<phoenix_runtime::update::Update>,
}

impl InstalledUpdate {
   fn ready_for(&self, update: &phoenix_runtime::update::Update) -> bool {
      self.staged.as_ref().is_some_and(|staged| {
         staged.loader == update.loader
            && update.plugin_crcs.iter().all(|(name, crc)| {
               staged.plugin_crcs.get(name) == Some(crc)
                  && staged.wasm.contains(name) == update.wasm.contains(name)
            })
      })
   }
}

fn loader_is_installed(version: &str) -> bool {
   INSTALLED_UPDATE
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .as_ref()
      .is_some_and(|installed| installed.version.as_str() >= version)
}

fn update_is_staged(update: &phoenix_runtime::update::Update) -> bool {
   INSTALLED_UPDATE
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .as_ref()
      .is_some_and(|installed| installed.ready_for(update))
}

fn restart_after_update() {
   let Some(slot) = phoenix_runtime::update::begin("Restarting Discord...") else {
      return;
   };
   std::thread::spawn(move || {
      if let Err(err) = recovery::restart() {
         let msg = format!("Couldn't restart Discord: {err}");
         slot.finish(Some(msg.clone()));
         phoenix_ui_desktop::toast(&msg);
      }
   });
}

fn install_update(
   slot: &phoenix_runtime::update::Slot,
   version: &str,
   update: &phoenix_runtime::update::Update,
) -> Result<String, String> {
   use phoenix_runtime::update;

   let ready = format!("Updated to Cindercord {version}. Restart Discord to apply.");
   if update_is_staged(update) {
      return Ok(ready);
   }
   if !loader_is_installed(version) {
      // The new loader runs with the Discord its release pins, which the
      // restart installs together with it.
      #[cfg(any(windows, target_os = "linux"))]
      discord_update::stage_for_loader(&|step| slot.step(step))?;
      slot.step(format!("Downloading Cindercord {version}..."));
      recovery::install_loader(version, update)?;
      *INSTALLED_UPDATE
         .lock()
         .unwrap_or_else(PoisonError::into_inner) = Some(InstalledUpdate {
         version: version.to_owned(),
         staged:  None,
      });
   }

   slot.step("Staging plugin updates...");
   // Staging replaces the previous batch, so its record is no longer valid
   // even if the new batch fails partway through.
   if let Some(installed) = INSTALLED_UPDATE
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .as_mut()
   {
      installed.staged = None;
   }
   let failed_plugins = update::stage_plugins(version, update);
   Ok(if failed_plugins.is_empty() {
      if let Some(installed) = INSTALLED_UPDATE
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .as_mut()
      {
         installed.staged = Some(update.clone());
      }
      ready
   } else {
      format!(
         "Updated loader to Cindercord {version}, but failed to stage {} plugin(s) ({}). Restart \
          Discord to apply.",
         failed_plugins.len(),
         failed_plugins.join("; ")
      )
   })
}

/// Runs the JSON command in `body` for the debug shell's `POST /commands`.
fn command_route(body: &[u8]) -> remote::Reply {
   match client_commands::run(&String::from_utf8_lossy(body)) {
      Ok(reply) => {
         serde_json::from_str::<serde_json::Value>(&reply).map_or_else(
            |_| remote::err("502 Bad Gateway", "the command answered with invalid JSON"),
            |reply| remote::ok_json(&reply),
         )
      },
      Err(err) => remote::err("409 Conflict", &format!("{err:?}")),
   }
}
