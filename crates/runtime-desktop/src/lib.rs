//! phoenix on Desktop Phoenix: the access gate, the HTTP transport hooks, the
//! Cindercord pages in User Settings, message accessories, member list
//! decorations and the tray.

#![cfg(any(windows, target_os = "macos", target_os = "linux"))]

mod accessories;
mod account_standing;
#[cfg(all(x86_desktop, windows))]
mod active_badge;
mod alt_krisp;
mod always_expand_profiles;
mod app_icon;
#[cfg(x86_desktop)] mod autocomplete_floor;
#[cfg(any(x86_desktop, target_os = "macos"))]
mod autoscroll;
mod avatar_viewer;
mod avatar_zoom;
mod backdrop;
mod badges;
mod block_krisp;
mod builtins;
mod cache;
mod call_buttons;
mod call_grid;
mod call_idle;
mod channel_gate;
mod channels;
#[cfg(x86_desktop)] mod char_count;
mod clients;
pub mod closing;
mod codecs;
mod commands;
mod completions;
mod component;
mod composer;
mod config;
mod context_menu;
mod counts;
mod crash_note;
mod cred_watch;
#[cfg(any(x86_desktop, target_os = "macos"))]
mod ctrl_enter;
mod custom_sounds;
#[cfg(x86_desktop)] mod dates;
mod deferred;
mod delete_confirm;
mod discord;
mod discord_pins;
#[cfg(any(windows, target_os = "linux"))]
mod discord_prompt;
mod discord_text;
#[cfg(any(windows, target_os = "linux"))]
mod discord_update;
mod discord_version;
#[cfg(any(windows, target_os = "linux"))]
#[path = "../../inject/src/distro.rs"]
mod distro;
mod dm_list;
mod double_click;
mod early_holds;
mod edge_scroll;
#[cfg(x86_desktop)] mod edit_box;
mod edits;
mod elements;
#[cfg(all(x86_desktop, any(windows, target_os = "linux")))]
mod embed_script;
mod emoji;
mod emoji_press;
mod equicord_import;
#[cfg(x86_desktop)] mod favorite_media;
#[cfg(all(windows, x86_desktop))] mod file_cards;
mod file_download;
mod fix_codeblock_gap;
#[cfg(x86_desktop)] mod media_actions;
/// Only x86 builds hook the favorite star the buttons sit beside.
#[cfg(not(x86_desktop))]
mod media_actions {
   pub const fn active() -> bool {
      false
   }

   pub const fn note_row(_message: u64, _event: *const std::ffi::c_void) {}
}
#[cfg(x86_desktop)] mod badge_window;
#[cfg(x86_desktop)] mod blocked_users;
mod bodies;
mod box_trees;
#[cfg(windows)] mod bridge;
#[cfg(windows)]
#[path = "../../inject/src/channel.rs"]
mod channel;
#[cfg(all(x86_desktop, windows))] mod chat_files;
#[cfg(all(x86_desktop, windows))] mod sent_files;
#[cfg(all(x86_desktop, windows))] mod spell_words;
#[cfg(x86_desktop)] mod chat_selection;
#[cfg(all(x86_desktop, windows))] mod clipboard_paste;
#[cfg(all(windows, x86_desktop))] mod downloads;
mod fetch;
mod floating_panels;
mod floor_relative_time;
mod folder_column;
mod folder_icons;
mod folder_toggle;
#[cfg(x86_desktop)] mod folds;
mod forward;
#[cfg(all(windows, x86_desktop))] mod forward_dialog;
#[cfg(all(windows, x86_desktop))] mod forward_footer;
mod forward_to_self;
mod frames;
#[cfg(x86_desktop)] mod friend_requests;
mod games;
mod gateway_requests;
mod gateway_send;
mod connection_links;
mod gif_favorites;
mod gif_menu;
#[cfg(any(x86_desktop, arm64_desktop))] mod gif_paste;
mod gif_picker;
mod gif_search_label;
mod gpui;
#[cfg(any(x86_desktop, target_os = "macos"))]
mod gpui_actions;
mod gpui_font;
#[cfg(any(x86_desktop, target_os = "macos"))]
mod gpui_shortcuts;
mod gpui_theme;
mod headers;
mod health;
mod here_guild;
#[cfg(x86_desktop)] mod hidden_runs;
mod holds;
mod hover_bar;
mod icon_packs;
mod icons;
mod idle_timeout;
mod js;
mod jump_flash;
#[cfg(all(windows, x86_desktop))] mod jump_gate;
mod keep_image_links;
#[cfg(target_os = "macos")] mod krisp;
#[cfg(windows)] mod link_open;
mod located;
mod looks;
mod mana_icons;
pub mod mana_theme;
mod managed;
mod markup;
mod media_viewer;
mod member_list;
mod members;
mod message;
mod message_bounds;
#[cfg(all(windows, x86_desktop))] mod message_alerts;
#[cfg(x86_desktop)] mod message_fade;
#[cfg(x86_desktop)] mod message_toolbar;
#[cfg(any(x86_desktop, target_os = "macos"))] mod mic_test;
mod modal;
mod names;
mod navigate;
mod no_onboarding_delay;
mod no_push_to_talk;
mod no_rpc;
mod no_unblock_to_jump;
mod notice_log;
mod notices;
mod observers;
mod onboarding;
mod os;
mod patch_hold;
mod pictures;
mod popout;
#[cfg(x86_desktop)] mod profiles;
#[cfg(windows)] mod quiet;
mod rail_row;
#[cfg(all(x86_desktop, not(target_os = "macos")))]
mod reaction_pills;
mod reactions;
mod reactors;
#[cfg(any(x86_desktop, target_os = "macos"))]
mod read_state;
mod ready;
mod recovery;
#[cfg(any(x86_desktop, target_os = "macos"))] mod redraw;
mod reply_commands;
#[cfg(windows)] mod restart;
#[cfg(any(x86_desktop, all(target_os = "macos", target_arch = "aarch64")))]
mod role_colors;
mod role_details;
mod role_rows;
mod roles;
mod rows;
mod safe_mode;
mod scrolling;
mod selectable;
#[cfg(all(windows, x86_desktop))]
mod selection;
mod server_button;
mod server_icon;
mod server_list;
mod server_tooltip;
mod settings;
mod shortcuts;
mod sidebar;
#[cfg(x86_desktop)] mod simplified_permissions;
mod slider;
mod sound_clip;
mod sound_files;
mod sound_volume;
mod spotify;
mod stacking;
mod staff;
#[cfg(windows)]
mod start_minimized;
mod sticker;
mod stream;
#[cfg(all(windows, x86_desktop))] mod stream_source;
mod super_reactions;
mod tab_bar;
mod theme_links;
mod timestamps;
#[cfg(target_os = "linux")] mod titlebar;
#[cfg_attr(
   not(any(x86_desktop, target_os = "macos")),
   expect(dead_code, reason = "no way to run on the UI thread there")
)]
mod toasts;
mod toolbar;
#[cfg(all(windows, x86_desktop))] mod typing_dots;
mod user_link;
mod user_panel;
mod user_settings;
#[cfg(windows)]
#[path = "../../inject/src/version_info.rs"]
mod version_info;
mod views;
#[cfg(any(x86_desktop, target_os = "macos"))] mod voice;
#[cfg(any(x86_desktop, arm64_desktop))] mod voice_join;
#[cfg(x86_desktop)] mod voice_places;
mod volume_boost;
#[cfg(all(target_os = "linux", x86_desktop))] mod wheel;
mod window_clicks;
#[cfg(all(target_os = "linux", x86_desktop))]
mod window_track;

// Round 2 tweaks, registered in `tweak_patches`.
mod advanced_permissions;
mod audio;
mod bypass_pin_prompt;
mod cancel_friend_request;
mod force_role_icon;
mod hide_collapsed_channels;
mod hide_muted_voice_indicator;
mod max_accounts;
mod menu_quick_reactions;
mod menu_sliders;
mod menus;
mod more_user_tags;
mod muted_servers_activity_badge;
#[cfg(all(windows, x86_desktop))] mod mutual_rows;
mod never_pause_previews;
mod no_adopt_tag_prompt;
mod no_default_hang_status;
mod no_forward_nsfw_check;
mod no_mirrored_camera;
mod no_modal_animation;
mod no_onboarding_requirements;
mod no_permission_lockout;
mod no_quests_on_startup;
mod normalize_message_links;
mod pins;
mod plain_status_icons;
mod plain_typing_dots;
mod plugin_menu;
mod plugin_links;
mod plugin_store;
mod presence;
#[cfg(windows)] mod presence_refresh;
mod profile;
#[cfg(x86_desktop)] mod profile_badges;
#[cfg(all(windows, x86_desktop))] mod profile_tabs;
mod own_activity_buttons;
mod user_panel_roll;
mod remove_activity_section;
mod remove_channel_suggestions;
mod server_tags;
mod settings_pages;
mod show_all_badges;
mod show_poll_vote_counts;
mod show_resource_channels;
mod skip_blocked_profile_prompt;
mod spotify_premium;
#[cfg(x86_desktop)]
mod status_form;
mod still;
mod still_typing_dots;
mod support_servers;
mod surfaces;
mod tweak_patches;
#[cfg(windows)] mod window_size;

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
   time::{
      Duration,
      Instant,
   },
};

use phoenix_hook::image::Image;
use phoenix_runtime::{
   AccountStatus,
   BoxPlace,
   ButtonSpec,
   ButtonStyle,
   ChoiceSpec,
   Decoration,
   DiscordBuild,
   Error,
   FloatingPanelLook,
   Gesture,
   HeldKeys,
   Here,
   Holding,
   IconSpec,
   Look,
   LookError,
   MediaItem,
   MenuSide,
   MenuTarget,
   MountSlot,
   Notice,
   PageControl,
   PageEvent,
   PageKind,
   PageNode,
   PageSpec,
   PanelSpec,
   Picker,
   Platform,
   Plugin,
   SecretError,
   ShortcutSpec,
   SoundFile,
   SoundSource,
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
   WasmMediaAction,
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
use phoenix_sigs::{
   locate::{
      Family,
      pending,
   },
   registry::GatewayRegistry,
};
use rquickjs::{
   Ctx,
   Object,
};

use crate::{
   call_idle::Timer,
   composer::buttons,
   counts::Count,
   holds::Hold,
   os::{
      DesktopOs,
      Os,
   },
   tweak_patches::Patch,
};

pub use js::ui::intercept_send_body;
#[cfg(target_os = "linux")]
pub use safe_mode::begin as begin_safe_mode;

struct Desktop;

/// The slot each mounted wasm button is drawn in, by its id.
static MOUNTED: LazyLock<Mutex<HashMap<u64, MountSlot>>> = LazyLock::new(Mutex::default);

/// The modal each open wasm page is drawn in, by the page's id.
static PAGES: LazyLock<Mutex<HashMap<u64, u64>>> = LazyLock::new(Mutex::default);

fn secret_error(err: phoenix_ui_desktop::Error) -> SecretError {
   match err {
      phoenix_ui_desktop::Error::Unsupported => SecretError::NotOnThisPlatform,
      phoenix_ui_desktop::Error::Platform { message } => SecretError::Failed(message),
   }
}

/// What a wasm plugin's `floating-panel` record draws around its nodes.
const fn panel_chrome(look: &FloatingPanelLook) -> floating_panels::Chrome {
   floating_panels::Chrome {
      drag_anywhere: look.drag_anywhere,
      minimizable:   look.minimizable,
      closable:      look.closable,
      close_outside: look.close_outside,
      max_height:    look.max_height,
      width:         look.width,
      min_width:     look.min_width,
      max_width:     look.max_width,
      overlay:       look.overlay,
      dim:           look.dim,
   }
}

/// Wasm page `id`'s header tree, which only a floating panel draws.
fn page_header(id: u64, page: &PageSpec) -> Option<Arc<floating_panels::HeaderExtra>> {
   page.header.as_ref().map(|root| {
      Arc::new(floating_panels::HeaderExtra {
         root:     root.clone(),
         on_event: Arc::new(move |event| phoenix_runtime::wasm_page_event(id, event)),
      })
   })
}

/// Wasm page `id` as a modal page holding its tree.
/// `footer` for a page drawn as a modal; a floating panel has none, so its
/// last button stays in the tree.
fn page_modal(id: u64, page: &PageSpec, footer: bool) -> modal::PageModalSpec {
   let mut root = page.root.clone();
   let mut sections = Vec::with_capacity(3);
   // A page's last child, when it is a primary button, is its main action:
   // drawn in the footer as Discord's dialogs do, and run by Enter. A dialog
   // has a footer of its own.
   let main = root
      .children
      .last()
      .filter(|_| footer && page.dialog.is_none())
      .and_then(|last| {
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
         // A footer draws Discord's own dialog button, which takes neither an
         // icon nor a size.
         icon: None,
         size: None,
         danger: false,
         primary: true,
         look: None,
         on_press: Arc::new(move || {
            phoenix_runtime::wasm_page_event(id, PageEvent::Pressed(key));
         }),
      }]));
   }
   if let Some(dialog) = &page.dialog {
      // A panel and a page inside Settings draw no heading apart from the body.
      if footer && page.title.is_empty() && !root.children.is_empty() {
         sections.push(modal::ModalSection::Head {
            page:     id,
            root:     root.children.remove(0),
            on_event: Arc::new(move |event| phoenix_runtime::wasm_page_event(id, event)),
         });
      }
      sections.push(modal::ModalSection::Dialog {
         subtitle: dialog.subtitle.clone(),
         size:     dialog.size,
      });
      if let Some(footer) = &dialog.footer {
         let mut buttons = Vec::new();
         footer_buttons(id, footer, &mut buttons);
         sections.push(modal::ModalSection::Footer(buttons));
      }
   }
   sections.insert(0, modal::ModalSection::Tree {
      label: None,
      page: id,
      root,
      on_event: Arc::new(move |event| phoenix_runtime::wasm_page_event(id, event)),
   });
   modal::PageModalSpec {
      title: page.title.clone(),
      sections,
      // A wasm page lays itself out in its own node tree.
      frames:   Vec::new(),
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
      let danger = *style == ButtonStyle::Danger;
      buttons.push(modal::ModalButton {
         label:    label.clone(),
         // Discord's own dialog button, which takes neither of these.
         icon:     None,
         size:     None,
         danger:   danger && !disabled,
         // Enter never presses a danger button, `active` or not.
         primary:  (*style == ButtonStyle::Primary || *active) && !danger && !disabled,
         look:     (danger && *active && !disabled).then_some(gpui::BtnVariant::CriticalPrimary),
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
   drawn_slots:    Vec<MountSlot>,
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

   #[cfg(windows)]
   crash_note::on_main_thread();
   phoenix_runtime::set_platform(&Desktop);
   icon_packs::load(home);
   let image = phoenix_runtime::target()?;
   located::load(&image, home);
   let ix = located::LazyIndex::new(&image);
   located::prefetch(&ix);
   discord_version::read_date(&ix);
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
   #[cfg(windows)]
   quiet::install(&image);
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
   feature("autoscroll", || autoscroll::install(&image, &ix));
   #[cfg(all(x86_desktop, any(windows, target_os = "linux")))]
   feature("window_clicks", || window_clicks::install(&ix));
   #[cfg(any(x86_desktop, target_os = "macos"))]
   feature("ctrl_enter", || ctrl_enter::install(&image, &ix));
   #[cfg(x86_desktop)]
   feature("text_fields", || composer::fields::install(&image, &ix));
   #[cfg(x86_desktop)]
   feature("status_form", || status_form::install(&image, &ix));
   feature("modal_dismiss", || modal::install_dismiss(&ix));
   feature("windows_over_chat", || deferred::install(&image, &ix));
   if X86_CODE {
      selectable::install(&ix);
      #[cfg(all(windows, x86_desktop))]
      selection::install(&ix);
      scrolling::install(&ix);
      edge_scroll::install(&ix);
   }
   #[cfg(all(target_os = "linux", x86_desktop))]
   feature("window_track", || window_track::install(&ix));
   let modal = require(modal::hooked(), "Workspace::render_overlays is not hooked");
   health::record("notices", health::Kind::Feature, modal.clone());
   critical("modal", modal);
   feature("context_menu", || context_menu::install(&image, &ix));
   feature("menu_icons", || mana_icons::install(&image, &ix));
   if X86_CODE {
      feature("menu_row_colors", || mana_icons::install_rows(&image, &ix));
      feature("menu_sliders", || menu_sliders::install(&ix));
   }
   if X86_CODE {
      feature("search_result_menu", || {
         context_menu::install_search_menu(&image, &ix);
      });
      context_menu::report_hooked();
   }
   #[cfg(x86_desktop)]
   feature("menu_places", || context_menu::places::install(&image, &ix));
   #[cfg(x86_desktop)]
   feature("more_menus", || context_menu::more::install(&image, &ix));
   #[cfg(x86_desktop)]
   feature("badge_window", || badge_window::install(&image, &ix));
   feature("gif_menu", || gif_menu::install(&image, &ix));
   feature("completions", || completions::install(&image, &ix));
   #[cfg(all(x86_desktop, any(windows, target_os = "linux")))]
   feature("embed_script", || embed_script::install(&image, &ix));
   feature("double_click", || double_click::pane::install(&ix));
   feature("clients", || clients::install(&image, &ix));
   feature("user_settings", || user_settings::install(&ix));
   feature("account_status", || user_settings::install_status(&ix));
   feature("account_theme", || user_settings::install_theme(&ix));
   feature("running_games", || games::install(&image, &ix));
   #[cfg(any(x86_desktop, target_os = "macos"))]
   feature("voice", || voice::install(&ix));
   #[cfg(any(x86_desktop, target_os = "macos"))]
   feature("mic_test", || mic_test::install(&ix));
   #[cfg(any(x86_desktop, target_os = "macos"))]
   feature("toasts", || toasts::install(&ix));
   #[cfg(all(windows, x86_desktop))]
   feature("go_live_controls", || stream_source::install(&ix));
   #[cfg(any(x86_desktop, target_os = "macos"))]
   feature("mark_read", || read_state::install(&ix));
   #[cfg(x86_desktop)]
   feature("open_channel", || navigate::install(&ix));
   #[cfg(x86_desktop)]
   feature("chat_selection", || chat_selection::install(&ix));
   #[cfg(x86_desktop)]
   feature("jump_flash", || jump_flash::install(&image, &ix));
   #[cfg(any(x86_desktop, target_os = "macos"))]
   feature("gpui_actions", || gpui_actions::install(&ix));
   feature("builtin_commands", || builtins::install(&image, &ix));
   let header = X86_CODE.then(|| headers::locate(&image, &ix));
   feature("accessories", || accessories::install(&image, &ix));
   feature("message_edits", || edits::install(&image, &ix));
   #[cfg(x86_desktop)]
   feature("message_toolbar", || message_toolbar::install(&image, &ix));
   #[cfg(all(x86_desktop, windows))]
   feature("expanded_message_toolbar", || {
      message_toolbar::expanded::install(&image, &ix);
   });
   #[cfg(x86_desktop)]
   feature("message_folds", || folds::install(&image, &ix));
   #[cfg(any(x86_desktop, all(target_os = "macos", target_arch = "aarch64")))]
   feature("role_colors", || role_colors::install(&image, &ix));
   feature("profile_roles", || roles::install(&image, &ix));
   feature("names", || names::install(&image, &ix));
   feature("members", || members::install(&image, &ix));
   #[cfg(x86_desktop)]
   feature("profiles", || profiles::install(&image, &ix));
   feature("channels", || channels::install(&image, &ix));
   if let Some(header) = header {
      feature("headers", || headers::install(&image, header));
      #[cfg(x86_desktop)]
      feature("timeout_icon", || {
         headers::install_timeout_icon(&image, &ix);
      });
   } else {
      #[cfg(arm64_desktop)]
      feature("headers", || headers::arm64::install(&image, &ix));
   }
   #[cfg(all(x86_desktop, windows))]
   feature("active_account_badge", || active_badge::install(&image, &ix));
   feature("counts", || counts::install(&image, &ix));
   feature("server_tooltip", || server_tooltip::install(&image, &ix));
   #[cfg(x86_desktop)]
   feature("voice_places", || voice_places::install(&image, &ix));
   feature("member_list", || member_list::install(&image, &ix));
   feature("folder_icons", || folder_icons::install(&image, &ix));
   feature("server_list", || server_list::install(&image, &ix));
   feature("dm_list", || dm_list::install(&image, &ix));
   feature("avatar_viewer", || avatar_viewer::install(&image, &ix));
   feature("timestamps", || timestamps::install(&image, &ix));
   #[cfg(x86_desktop)]
   feature("dates", || dates::install(&image, &ix));
   #[cfg(x86_desktop)]
   feature("zoom", || headers::locate_zoom(&ix));
   #[cfg(x86_desktop)]
   feature("favorite_media", || favorite_media::install(&image, &ix));
   feature("icons", || icons::install(&image, &ix));
   feature("composer", || composer::install(&image, &ix));
   feature("composer_buttons", || composer::buttons::install(&image, &ix));
   #[cfg(x86_desktop)]
   feature("edit_box", || edit_box::install(&image, &ix));
   #[cfg(x86_desktop)]
   feature("upload_buttons", || composer::uploads::install(&image, &ix));
   #[cfg(x86_desktop)]
   feature("voice_place_nodes", || voice_places::install_nodes(&image, &ix));
   #[cfg(x86_desktop)]
   feature("message_toolbar_context", || message_toolbar::install_context(&ix));
   // Reads the handlers `gif_picker` hooks.
   feature("connection_links", || connection_links::install(&image, &ix));
   #[cfg(all(x86_desktop, windows))]
   feature("spell_words", || spell_words::install(&ix));
   feature("gif_favorites", || gif_favorites::install(&image, &ix));
   feature("gif_picker", || gif_picker::install(&image, &ix));
   #[cfg(all(windows, x86_desktop))]
   feature("gif_tiles", || elements::gif_tiles::install(&ix));
   #[cfg(all(windows, x86_desktop))]
   feature("downloads", || downloads::install(&image, &ix));
   feature("gif_search_label", || gif_search_label::install(&image, &ix));
   feature("user_panel", || user_panel::install(&image, &ix));
   feature("activity_row", || {
      user_panel::activity::install(&image, &ix);
   });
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
   feature("reply_commands", || reply_commands::install(&image, &ix));
   feature("keep_image_links", || keep_image_links::install(&ix));
   feature("floor_relative_time", || floor_relative_time::install(&ix));
   feature("alt_krisp", || alt_krisp::install(&image, &ix));
   feature("no_rpc", || no_rpc::install(&image, &ix));
   feature("block_krisp", || block_krisp::install(&image, &ix));
   early_holds::load(home);
   tweak_patches::install(&image, &ix);
   feature("avatar_zoom", || avatar_zoom::install(&image, &ix));
   feature("max_accounts", || max_accounts::install(&image, &ix, home));
   feature("always_expand_profiles", || always_expand_profiles::install(&image, &ix));
   feature("hover_bar", || hover_bar::install(&ix));
   feature("delete_confirm", || delete_confirm::install(&image, &ix));
   feature("user_link", || user_link::install(&ix));
   feature("reactions", || reactions::install(&ix));
   feature("super_reactions", || super_reactions::install(&image, &ix));
   #[cfg(target_os = "linux")]
   feature("titlebar", || titlebar::install(&image, &ix));
   feature("toolbar", || toolbar::install(&image, &ix));
   feature("badges", || badges::install(&image, &ix));
   feature("profile", || profile::install(&image, &ix));
   #[cfg(x86_desktop)]
   feature("profile_badges", || profile_badges::install(&image, &ix));
   feature("profile_menu", || context_menu::profile::install(&image, &ix));
   feature("emoji", || emoji::install(&image, &ix));
   feature("sticker", || sticker::install(&image, &ix));
   #[cfg(any(x86_desktop, arm64_desktop))]
   feature("gif_paste", || gif_paste::install(&image, &ix));
   #[cfg(all(x86_desktop, windows))]
   feature("clipboard_paste", || clipboard_paste::install(&image, &ix));
   #[cfg(all(x86_desktop, windows))]
   feature("chat_files", || chat_files::install(&image, &ix));
   #[cfg(any(x86_desktop, arm64_desktop))]
   feature("voice_join", || voice_join::install(&image, &ix));
   feature("stream", || stream::install(&image, &ix));
   #[cfg(all(windows, target_arch = "x86_64"))]
   feature("stream_source", || stream_source::install_sound(&image, &ix));
   feature("codecs", || codecs::install(&image, &ix));
   #[cfg(all(target_os = "linux", x86_desktop))]
   feature("wheel", || wheel::install(&image, &ix));
   #[cfg(all(windows, x86_desktop))]
   feature("message_alerts", || message_alerts::install(&image, &ix));
   #[cfg(all(windows, x86_desktop))]
   feature("forward_dialog", || forward_dialog::install(&image, &ix));
   #[cfg(all(windows, x86_desktop))]
   feature("file_cards", || file_cards::install(&image, &ix));
   #[cfg(all(windows, x86_desktop))]
   feature("forward_footer", || forward_footer::install(&image, &ix));
   #[cfg(x86_desktop)]
   feature("autocomplete_floor", || autocomplete_floor::install(&image, &ix));
   #[cfg(x86_desktop)]
   feature("message_fade", || message_fade::install(&image, &ix));
   feature("typing_dots", || {
      still_typing_dots::install(&ix);
      #[cfg(all(windows, x86_desktop))]
      if !still_typing_dots::found() {
         typing_dots::install(&image, &ix);
      }
   });
   #[cfg(x86_desktop)]
   feature("simplified_permissions", || simplified_permissions::install(&image, &ix));
   #[cfg(x86_desktop)]
   feature("friend_requests", || friend_requests::install(&image, &ix));
   #[cfg(x86_desktop)]
   feature("blocked_users", || blocked_users::install(&image, &ix));
   #[cfg(x86_desktop)]
   feature("hidden_runs", || hidden_runs::install(&image, &ix));
   #[cfg(x86_desktop)]
   feature("char_count", || char_count::install(&image, &ix));
   #[cfg(all(x86_desktop, not(target_os = "macos")))]
   feature("reaction_pills", || reaction_pills::install(&image, &ix));
   feature("call_buttons", || call_buttons::install(&image, &ix));
   feature("call_grid", || call_grid::install(&image, &ix));
   feature("call_idle_dm", || call_idle::install_dm(&image, &ix));
   feature("call_idle_afk", || call_idle::install_guild_afk(&image, &ix));
   feature("sound_volume", || sound_volume::install(&image, &ix));
   feature("volume_boost", || volume_boost::install(&image, &ix));
   feature("custom_sounds", || custom_sounds::install(&image, &ix));
   #[cfg(windows)]
   feature("idle_timeout", idle_timeout::windows::install);
   #[cfg(windows)]
   feature("start_minimized", start_minimized::install);
   feature("gpui_font", || gpui_font::install(&image, &ix));
   feature("mana_theme", || mana_theme::install(&image, &ix));
   feature("gpui_theme", || gpui_theme::install(&image, &ix));
   feature("element_rules", || elements::install(&image, &ix));
   feature("window_frames", || frames::install(&ix));
   feature("os_redraw", || Os::install(&image, &ix));
   #[cfg(target_os = "macos")]
   feature("krisp", || krisp::install(&image));
   #[cfg(target_os = "linux")]
   feature("shortcuts", || {
      // The same Wayland and XCB hooks answer the pointer, which GPUI keeps
      // where no locator reaches and this OS answers nowhere else, so a
      // track is offered only once one of them landed.
      if shortcuts::linux::install() {
         phoenix_ui_desktop::set_pointer_source(shortcuts::linux::pointer_now);
         phoenix_ui_desktop::set_focus_source(shortcuts::linux::focused);
      }
   });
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
      health::record(
         "member_requests",
         health::Kind::Feature,
         require(
            gateway_requests::hooked(),
            "the gateway's socket is not hooked, plugins can't request members",
         ),
      );
      feature("dispatch_observers", || observers::install(&image, &ix));
      feature("optimistic_delete", || {
         accessories::install_optimistic_delete(&image, &ix);
      });
      feature("pending_delete", || {
         match located::get("pending::pending_delete", || {
            pending::pending_delete(&ix, Family::Desktop)
         }) {
            Ok(found) => {
               // SAFETY: `found` is of this client, whose threads have not
               // started, and `hook` returns the trampoline.
               unsafe {
                  phoenix_runtime::pending_delete::install(&found, |target, detour| {
                     hook::<usize>(&image, target, detour, "pending delete hook failed")
                  });
                  #[cfg(all(windows, x86_desktop))]
                  if let pending::Replay::Inline(sites) = &found.replay {
                     phoenix_runtime::pending_delete::install_replay(sites, |site, detour| {
                        hook_call::<usize>(&image, site, detour, "pending replay hook failed")
                     });
                  }
               }
            },
            Err(err) => {
               log::warn!("pending delete: {err}, your own deleted messages leave the screen");
            },
         }
      });
   }
   feature("message", || message::install(&ix));
   health::log_summary();
   located::save();
   // The indexes are tens of MB and nothing reads them after startup.
   drop(ix);
   *PREPARED.lock().unwrap_or_else(PoisonError::into_inner) = Some((image, registry?));
   #[cfg(all(x86_desktop, windows))]
   active_badge::prepare(home);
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
   max_accounts::keep_logins(&image, &ix, home);
   #[cfg(windows)]
   restart::install(&image);
   Ok(())
}

/// Starts phoenix inside Desktop Phoenix, on what [`prepare`] hooked.
pub fn start(home: PathBuf, bundled: Vec<Plugin>) -> Result<Started, Error> {
   crash_note::install(&home);
   cred_watch::install(&home);
   closing::install();
   #[cfg(windows)]
   link_open::install();
   #[cfg(not(target_os = "linux"))]
   safe_mode::begin(&home);
   mana_theme::load_persisted(&home);
   // `recovery` stages plugins for the loader it installs on every OS.
   phoenix_runtime::update::adopt_staged(&home, &home.join("plugins"));
   let prepared = PREPARED
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .take();
   if let Some((image, registry)) = prepared {
      let started = phoenix_runtime::start_hooked(&Desktop, image, registry, home, bundled);
      #[cfg(all(x86_desktop, windows))]
      active_badge::started();
      return started;
   }
   let started = (|| {
      let image = phoenix_runtime::target()?;
      let registry = phoenix_runtime::hook(&image)?;
      let ix = located::LazyIndex::new(&image);
      discord_version::read_date(&ix);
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
/// Builds that inline it get each inlined test's branch rewritten instead.
fn close_enforced(image: &Image<'static>, ix: &located::LazyIndex<'_>) {
   use phoenix_sigs::locate::{RETURN_FALSE, X86_RETURN_FALSE, apply_all};
   let answer: &[u8] = if X86_CODE { &X86_RETURN_FALSE } else { &RETURN_FALSE };
   let enforced = located::get("locate::access_enforced", || {
      phoenix_sigs::locate::access_enforced(ix).map(|func| func.start)
   });
   let written = enforced.map_or_else(
      |_| {
         located::get("locate::access_enforced_inline", || {
            phoenix_sigs::locate::access_enforced_inline(ix)
         })
         .map_err(|err| format!("{err}, message alerts stay off"))
         // SAFETY: each patch rewrites one branch, and a thread at it takes
         // either path, both of which Discord runs.
         .and_then(|patches| {
            unsafe { apply_all(image, &patches, true) }.map_err(|err| err.to_string())
         })
      },
      // SAFETY: as for the access function in `open_access_gate`.
      |at| unsafe { image.write_code(at, answer) }.map_err(|err| err.to_string()),
   );
   match written {
      Ok(()) => log::info!("access gate: not enforced, message alerts are on"),
      Err(err) => log::warn!("access gate: {err}"),
   }
}

/// Keeps macOS embedded webviews above `GPUIView` so mouse clicks reach
/// interactive modals like hCaptcha (release builds ignore
/// `LIBDISCORD_MAC_PAGES_OVER_FRAME`).
#[cfg(target_os = "macos")]
fn keep_pages_over_frame(image: &Image<'static>, ix: &located::LazyIndex<'_>) {
   use phoenix_sigs::locate::macos::PagesGate;

   let gate = match located::get("macos::pages_under_frame", || {
      phoenix_sigs::locate::macos::pages_under_frame(ix)
   }) {
      Ok(gate) => gate,
      Err(err) => {
         log::warn!("webview pages_under_frame: {err}, leaving it");
         return;
      },
   };
   let written = match &gate {
      // SAFETY: Discord's own code, written from the constructor before it runs.
      PagesGate::Func(func) => unsafe {
         image.write_code(*func, &phoenix_sigs::locate::RETURN_FALSE)
      },
      PagesGate::Loads(loads) => loads.iter().try_for_each(|load| {
         let zero = (0x5280_0000_u32 | u32::from(load.reg)).to_le_bytes();
         // SAFETY: as above, `mov w{reg}, #0` in place of the gate byte's `ldrb`.
         unsafe { image.write_code(load.at, &zero) }
      }),
   };
   match written {
      Ok(()) => log::info!("webview: pages_under_frame disabled @ {gate:x?}"),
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

/// Rewrites `build_expiry`'s state functions to their own "not expiring" path,
/// so a build past its 14-day window keeps connecting instead of dropping the
/// gateway, showing expiry banners, or blocking on "Build expired".
fn remove_build_expiry(image: &Image<'static>, ix: &crate::located::LazyIndex<'_>) {
   let found = match located::BUILD_EXPIRY.get(ix) {
      Ok(found) => found,
      Err(err) => {
         log::warn!("build expiry: {err}, leaving it");
         return;
      },
   };
   for entry in found {
      // The function's own "not expiring" tail, which reads nothing relative to
      // where it runs.
      let Some(never) = image.read(entry.tail, entry.len).map(<[u8]>::to_vec) else {
         log::warn!("build expiry: the tail at {:#x} is not mapped, leaving it", entry.tail);
         continue;
      };
      // SAFETY: Discord's own code, written from `DllMain` or the constructor
      // before it runs.
      match unsafe { image.write_code(entry.state, &never) } {
         Ok(()) => log::info!("build expiry: off ({:#x})", entry.state),
         Err(err) => log::error!("build expiry: {err}"),
      }
   }
}

/// The server `channel` is in. `here` runs on every draw, so a channel the
/// cache doesn't hold yet is only looked up again after a while.
fn here_server(database: &Path, channel: u64) -> Option<u64> {
   struct Miss {
      database: PathBuf,
      channel:  u64,
      at:       std::time::Instant,
   }
   const RETRY: Duration = Duration::from_secs(3);
   static MISSED: Mutex<Option<Miss>> = Mutex::new(None);
   let mut missed = MISSED.lock().unwrap_or_else(PoisonError::into_inner);
   if missed.as_ref().is_some_and(|miss| {
      miss.channel == channel && miss.database == database && miss.at.elapsed() < RETRY
   }) {
      return None;
   }
   let guild = here_guild::guild(database, channel);
   *missed = guild.is_none().then(|| {
      Miss {
         database: database.to_path_buf(),
         channel,
         at: std::time::Instant::now(),
      }
   });
   drop(missed);
   guild
}

/// `POST /themes/reload`: reads the active theme again.
fn reload_theme() -> remote::Reply {
   #[derive(serde::Serialize)]
   struct ReloadReply {
      reloaded: bool,
      active:   bool,
   }
   if mana_theme::is_supported() {
      match mana_theme::reload_active() {
         Ok(reloaded) => {
            remote::ok_json(&ReloadReply {
               reloaded: reloaded.is_some(),
               active:   reloaded.unwrap_or(false),
            })
         },
         Err(err) => remote::err("400 Bad Request", &err),
      }
   } else {
      remote::err(
         "503 Service Unavailable",
         "themes are not supported on this build",
      )
   }
}

/// Opens User Settings on the tab of Cindercord named in `body` (its id or title;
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
         if settings::show_cindercord() {
            remote::ok_json(&Done::Started)
         } else {
            remote::err("503 Service Unavailable", "Discord did not open its settings")
         }
      },
      Err(SurfaceError::Invalid) => {
         remote::err(
            "400 Bad Request",
            "unknown tab; try settings, plugins, themes, catalog, equicord, updater",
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

   #[cfg(any(x86_desktop, target_os = "macos"))]
   fn mark_read(&self, guilds: &[u64]) -> Result<(), DiscordError> {
      read_state::mark_read(guilds)
   }

   #[cfg(windows)]
   fn publish_presence(&self, application: &str) -> Result<(), DiscordError> {
      presence_refresh::refresh(application)
   }

   fn set_game_activity(&self, shown: bool) -> Result<(), DiscordError> {
      user_settings::set_switch(user_settings::GAME_ACTIVITY, shown)
   }

   fn set_account_switch(&self, key: &str, on: bool) -> Result<(), DiscordError> {
      user_settings::set_switch(key, on)
   }

   fn set_account_status(&self, status: AccountStatus) -> Result<(), DiscordError> {
      user_settings::set_status(status)
   }

   fn set_account_text(&self, key: &str, text: &str) -> Result<(), DiscordError> {
      user_settings::set_text(key, text)
   }

   #[cfg(any(x86_desktop, target_os = "macos"))]
   fn voice(&self, action: phoenix_runtime::VoiceAction) -> Result<(), DiscordError> {
      voice::run(action)
   }

   #[cfg(all(windows, x86_desktop))]
   fn share_screen(&self, source: &str, sound: Option<bool>) -> Result<(), DiscordError> {
      stream_source::share(source, sound)
   }

   #[cfg(all(windows, x86_desktop))]
   fn stop_stream(&self, key: &str) -> Result<(), DiscordError> {
      stream_source::stop(key)
   }

   #[cfg(all(windows, x86_desktop))]
   fn last_share(&self) -> Option<phoenix_runtime::Share> {
      stream_source::last_share()
   }

   #[cfg(all(windows, x86_desktop))]
   fn share_sources(&self) -> Result<phoenix_runtime::ShareSources, DiscordError> {
      Ok(stream_source::sources())
   }

   #[cfg(all(windows, x86_desktop))]
   fn cursor_screen(&self) -> Option<String> {
      stream_source::cursor_screen()
   }

   fn account_switched(&self) {
      #[cfg(any(x86_desktop, all(target_os = "macos", target_arch = "aarch64")))]
      role_colors::account_switched();
      #[cfg(all(x86_desktop, windows))]
      active_badge::sync_front();
      account_standing::account_switched();
   }

   fn front_account(&self) -> FrontAccount {
      // Discord's own record of the account switched to last, a file it
      // writes on every switch. Asking a client instead runs Discord's
      // command runner, which takes the store's lock and panics on a thread
      // already holding it for write, as a plugin's gateway hook does.
      let Some(state) = phoenix_runtime::state() else {
         return FrontAccount::NotReady;
      };
      let front = phoenix_runtime::store::front_account(&state.files_dir())
         .and_then(|id| id.parse().ok())
         .map_or(FrontAccount::Untracked, FrontAccount::User);
      #[cfg(any(x86_desktop, all(target_os = "macos", target_arch = "aarch64")))]
      if let FrontAccount::User(user) = front {
         role_colors::front_observed(&state.files_dir(), user);
         #[cfg(all(x86_desktop, windows))]
         active_badge::front_ready(user);
      }
      front
   }

   fn only_account(&self, user: u64) -> bool {
      clients::only(user)
   }

   fn account_store(&self, user: u64) -> Option<usize> {
      clients::store_of(user)
   }

   #[cfg(any(x86_desktop, arm64_desktop))]
   fn composes_as(&self, user: u64) -> bool {
      clients::only(user) || clients::draws(composer::input::drawn_pane(), user)
   }

   fn runs_account(&self, user: u64) -> bool {
      clients::runs(user)
   }

   fn signed_in(&self) -> Vec<u64> {
      let Some(state) = phoenix_runtime::state() else {
         return Vec::new();
      };
      let front = phoenix_runtime::account::current_user().filter(|&user| clients::runs(user));
      let mut users = front.into_iter().collect::<Vec<_>>();
      for user in phoenix_runtime::store::listed_accounts(&state.files_dir()) {
         if !users.contains(&user) && clients::runs(user) {
            users.push(user);
         }
      }
      users
   }

   fn discord_as(
      &self,
      user: u64,
      method: &str,
      path: &str,
      headers: Vec<(String, String)>,
      body: Vec<u8>,
   ) -> Result<Response, DiscordError> {
      discord::send_as(user, method, path, headers, body)
   }

   fn mount_button(
      &self,
      plugin: &str,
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
      match slot {
         MountSlot::HeaderActions => toolbar::belongs(id, plugin),
         MountSlot::ComposerActions => buttons::belongs(id, plugin, button.icon.clone()),
         _ => {},
      }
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
         button.active.then(|| button.color.unwrap_or(ACCENT))
      };
      let background = danger.then_some(DIMMED);
      // An icon with a color of its own shows its state by itself.
      let marked = button.icon.as_ref().and_then(icons::marked);
      let tint = tint.filter(|_| danger || marked.is_none());
      match slot {
         Some(slot @ (MountSlot::ComposerActions | MountSlot::AccountActions)) => {
            let place = if slot == MountSlot::AccountActions {
               buttons::Place::Account
            } else {
               buttons::Place::Composer
            };
            let plain = buttons::Button {
               id,
               label,
               tint,
               background,
               ..buttons::Button::default()
            };
            buttons::set(place, plain.drawn(button.icon.as_ref()));
         },
         Some(MountSlot::HeaderActions) => {
            let name = match &button.icon {
               Some(IconSpec::Mana(name)) => Some(name.as_str()),
               Some(IconSpec::Svg(_) | IconSpec::Url(_)) | None => None,
            };
            // Discord's own button builder draws only Mana icons, so there
            // anything else shows the plugin glyph.
            let icon = context_menu::map_icon(name).or_else(|| context_menu::map_icon(None));
            if let Some(icon) = icon {
               let (place, priority) = toolbar::place(id);
               toolbar::set(toolbar::HeaderButton {
                  id,
                  place,
                  icon,
                  art: button.icon.as_ref().and_then(icons::path),
                  hover: None,
                  label,
                  priority,
               });
            }
         },
         Some(MountSlot::ServerList) => server_list::set(server_list::Button {
            id,
            label,
            icon: button.icon.as_ref().and_then(icons::path),
            ghost: button.style == ButtonStyle::Ghost,
         }),
         Some(MountSlot::GifPicker) => gif_picker::set_button(
            buttons::Button {
               id,
               label,
               tint,
               background,
               icon: button.icon.as_ref().and_then(icons::path),
               ..buttons::Button::default()
            },
            button.menu.clone(),
            button.style == ButtonStyle::Secondary,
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
         #[cfg(all(windows, x86_desktop))]
         None if selection::remove(id) => (),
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

   #[cfg(all(windows, x86_desktop))]
   fn add_selection_button(&self, id: u64, icon: &IconSpec) -> Result<(), UiRefusal> {
      selection::add(id, icon)
   }

   fn add_shortcut(&self, id: u64, mut shortcut: ShortcutSpec) -> Result<(), UiRefusal> {
      shortcut.key = shortcuts::key_name(&shortcut.key).ok_or(UiRefusal::NotFoundInThisBuild)?;
      shortcuts::hold_wasm(id, shortcut);
      Ok(())
   }

   fn remove_shortcut(&self, id: u64) {
      shortcuts::release_wasm(id);
   }

   fn voice_status(&self) -> Result<(), UiRefusal> {
      if elements::supports_voice_status() {
         Ok(())
      } else {
         Err(UiRefusal::NotFoundInThisBuild)
      }
   }

   fn show_voice_status(&self, id: u64, text: Option<&str>) {
      elements::voice_status(id, text);
   }

   fn repeat_shortcut(&self, id: u64, on: bool) -> Result<(), UiRefusal> {
      if shortcuts::repeat_wasm(id, on) {
         Ok(())
      } else {
         Err(UiRefusal::NotFoundInThisBuild)
      }
   }

   #[cfg(target_os = "windows")]
   fn add_global_shortcut(&self, id: u64, shortcut: ShortcutSpec) -> Result<(), UiRefusal> {
      shortcuts::global::hold(shortcuts::global::Holder::Wasm(id), shortcut).map_err(|refused| {
         match refused {
            shortcuts::global::Refused::UnknownKey => UiRefusal::NotFoundInThisBuild,
            shortcuts::global::Refused::Unhooked => UiRefusal::Failed,
         }
      })
   }

   #[cfg(target_os = "windows")]
   fn remove_global_shortcut(&self, id: u64) {
      shortcuts::global::release(shortcuts::global::Holder::Wasm(id));
   }

   #[cfg(target_os = "windows")]
   fn record_shortcut(
      &self,
      owner: &str,
      timeout: std::time::Duration,
   ) -> Result<phoenix_runtime::ShortcutWait, UiRefusal> {
      let armed = shortcuts::global::arm(owner, timeout).map_err(|_| UiRefusal::Failed)?;
      Ok((armed.id, Box::new(move || armed.wait())))
   }

   #[cfg(target_os = "windows")]
   fn cancel_shortcut_recording(&self, id: u64) {
      shortcuts::global::end(id);
   }

   fn silence(&self, owner: &str) {
      audio::unload(owner);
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
                  // A URL is a picture, like someone's avatar.
                  avatar: match &button.icon {
                     Some(IconSpec::Url(url)) => Some(url.clone()),
                     _ => None,
                  },
                  active: button.active,
               }
            })
            .collect(),
         place: panel.place,
      });
   }

   fn remove_user_panel(&self, id: u64) {
      user_panel::remove(&[id]);
   }

   fn set_dm_list(
      &self,
      id: u64,
      layout: phoenix_runtime::DmListLayoutSpec,
   ) -> Result<(), UiRefusal> {
      dm_list::set_layout(id, layout)
   }

   fn update_dm_list(&self, id: u64, layout: phoenix_runtime::DmListLayoutSpec) {
      dm_list::update_layout(id, layout);
   }

   fn remove_dm_list(&self, id: u64) {
      dm_list::remove_layout(id);
   }

   fn open_floating_panel(
      &self,
      id: u64,
      page: &PageSpec,
      look: &FloatingPanelLook,
   ) -> Result<(), UiRefusal> {
      // Without the builders a title needs a card draws nothing.
      if !floating_panels::supported() {
         return Err(UiRefusal::NotFoundInThisBuild);
      }
      let dismissed: Arc<dyn Fn() + Send + Sync> =
         Arc::new(move || phoenix_runtime::wasm_page_event(id, PageEvent::Dismissed));
      floating_panels::open(
         id,
         // A wasm plugin's panels close with its page resources, not by
         // owner, and no plugin is named the empty string.
         "",
         page_modal(id, page, false),
         floating_panels::Look {
            // The import refused a corner that is not finite.
            at:        look.at.unwrap_or((24.0, 80.0)),
            minimized: look.minimized,
            chrome:    panel_chrome(look),
            header:    page_header(id, page),
            on_close:  Some(dismissed),
         },
      );
      Ok(())
   }

   fn open_button_menu(&self, id: u64, button: u64, page: &PageSpec) -> Result<(), UiRefusal> {
      if plugin_menu::open(id, button, &page.root) {
         Ok(())
      } else {
         Err(UiRefusal::NotFoundInThisBuild)
      }
   }

   fn set_floating_panel(&self, id: u64, look: &FloatingPanelLook) -> Result<(), UiRefusal> {
      // One change under one lock: the close cross can take the panel away
      // between separate ones.
      if !floating_panels::restyle(id, panel_chrome(look), look.minimized, look.at) {
         return Err(UiRefusal::NotFoundInThisBuild);
      }
      Ok(())
   }

   fn open_page(&self, id: u64, page: &PageSpec) -> Result<(), UiRefusal> {
      if !modal::hooked() {
         return Err(UiRefusal::NotFoundInThisBuild);
      }
      // A settings row's page opens in the settings pane, as Equicord's do.
      let plugin = phoenix_runtime::wasm_page_plugin(id).unwrap_or_default();
      if crate::settings_pages::claim(id, &plugin, || page_modal(id, page, false)) {
         return Ok(());
      }
      let dismissed: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
         PAGES
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&id);
         // Its nodes carry the page's own id, and its boxes are freed once
         // the modal has faded, since its closing frames still draw them.
         modal::recycle_page_later(None, &[id]);
         phoenix_runtime::wasm_page_event(id, PageEvent::Dismissed);
      });
      let look = page_modal(id, page, true);
      let shown = if page.dialog.is_some() {
         modal::open_page_over(look, Some(dismissed))
      } else {
         modal::open_page_closing(look, Some(dismissed))
      };
      PAGES
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .insert(id, shown);
      Ok(())
   }

   fn mount_settings_nodes(
      &self,
      id: u64,
      plugin: &str,
      place: Option<&str>,
      page: &PageSpec,
   ) -> Result<(), UiRefusal> {
      if !modal::hooked() || !gpui::supports_accessories() {
         return Err(UiRefusal::NotFoundInThisBuild);
      }
      crate::settings_pages::mount_nodes(crate::settings_pages::Nodes {
         id,
         plugin: plugin.to_owned(),
         place: place.map(str::to_owned),
         root: page.root.clone(),
      });
      Ok(())
   }

   fn mount_user_panel(&self, id: u64, page: &PageSpec) -> Result<(), UiRefusal> {
      if !user_panel::hooked() || !modal::draws_nodes() || !gpui::supports_push_any() {
         return Err(UiRefusal::NotFoundInThisBuild);
      }
      user_panel::nodes::mount(id, page.root.clone());
      Ok(())
   }

   fn mount_in_box(&self, id: u64, place: &BoxPlace, page: &PageSpec) -> Result<(), UiRefusal> {
      box_trees::mount(id, place, &page.root)
   }

   fn update_page(&self, id: u64, page: &PageSpec) {
      if crate::settings_pages::update_nodes(id, &page.root) {
         // Its settings page is built again on the page worker.
      } else if user_panel::nodes::update(id, &page.root) {
         // The panel draws them on its next frame.
      } else if box_trees::update(id, &page.root) {
         // The box is laid out again with the new nodes.
      } else if crate::settings_pages::update(id, || page_modal(id, page, false)) {
         // The settings pane draws the new page on its next frame.
      } else if plugin_menu::update(id, &page.root) {
         // So does the menu.
      } else if floating_panels::holds(id)
         && floating_panels::update(id, page_modal(id, page, false))
      {
         // A panel's header is its own tree, replaced beside the body.
         floating_panels::set_header(id, page_header(id, page));
      } else {
         let shown = PAGES
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&id)
            .copied();
         if let Some(shown) = shown {
            modal::replace_page(shown, page_modal(id, page, true));
         }
      }
      // After the swap, so the next frame draws only the new trees. A panel's
      // header is drawn as the page outside a modal.
      modal::retire_sliders(id, Some(&page.root));
      modal::retire_sliders(modal::page_outside_modal(id), page.header.as_ref());
   }

   fn close_page(&self, id: u64) {
      if box_trees::close(id)
         || crate::settings_pages::unmount_nodes(id)
         || user_panel::nodes::unmount(id)
         || crate::settings_pages::close(id)
         || floating_panels::close(id)
         || plugin_menu::close_page(id)
      {
         return;
      }
      let shown = PAGES
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .remove(&id);
      if let Some(shown) = shown {
         modal::close_page(shown);
         modal::recycle_page_later(None, &[id]);
      }
   }

   #[expect(clippy::too_many_lines, reason = "one arm for each tweak")]
   fn take(&self, plugin: &str, tweak: Tweak) -> Result<Holding, UiRefusal> {
      tweak.check_desktop(self.host())?;

      let hold = match tweak {
         Tweak::HideFriendRequestCount => Hold::HiddenCount(Count::FriendRequests),
         Tweak::HideMessageRequestCount => Hold::HiddenCount(Count::MessageRequests),
         Tweak::KeepDmCalls => Hold::CallIdleOff(Timer::DmCall),
         Tweak::NoAfkMove => Hold::CallIdleOff(Timer::GuildAfk),
         Tweak::SaveAvatars => Hold::AvatarViewer,
         Tweak::FavoriteMedia => Hold::FavoriteMedia,
         Tweak::CollapseChannels => Hold::CollapsedChannels,
         Tweak::FolderColumn => Hold::FolderColumn,
         Tweak::HorizontalServers(look) => Hold::HorizontalServers(look),
         Tweak::ExpandProfileRoles => Hold::ExpandRoles,
         Tweak::OpenProfileRoles => Hold::OpenRoles,
         Tweak::AlwaysExpandProfiles => Hold::Patch(Patch::AlwaysExpandProfiles),
         Tweak::StayAfterForward => Hold::StayAfterForward,
         Tweak::NoDeleteConfirm => Hold::NoDeleteConfirm,
         Tweak::RepliesWithoutPing => Hold::RepliesWithoutPing,
         Tweak::OpenUnloadedUsers => Hold::OpenUnloadedUsers,
         Tweak::SuperReactions => Hold::SuperReactions,
         Tweak::SpotifyKeepPlayingInVoice => Hold::Spotify(spotify::Tweak::NoAutoPause),
         Tweak::SpotifyKeepActivityWhenIdle => Hold::Spotify(spotify::Tweak::IdleActivity),
         Tweak::SpotifyFreeListenAlong => Hold::SpotifyPremium,
         Tweak::UnlockStreamQuality => Hold::StreamQuality,
         Tweak::WheelLineHeight => Hold::WheelLineHeight,
         Tweak::NativeTitlebar => Hold::NativeTitlebar,
         Tweak::MiddleClickAutoscroll => Hold::Autoscroll,
         Tweak::NoAnimationMessageFade => Hold::NoMessageFade,
         Tweak::NoAnimationTypingDots => Hold::StillTypingDots,
         Tweak::RoleColors(place) => Hold::RoleColors(place),
         Tweak::NoUnblockToJump => Hold::NoUnblockToJump,
         Tweak::CtrlEnterSend => Hold::CtrlEnterSend,
         Tweak::GifPaste => Hold::GifPaste,
         Tweak::GifPickerFavorites => Hold::Patch(Patch::GifFavorites),
         Tweak::ConnectionLinks => Hold::Patch(Patch::ConnectionLinks),
         Tweak::ActiveAccountBadge => Hold::ActiveAccountBadge,
         Tweak::ExpandedMessageToolbar => Hold::ExpandedMessageToolbar,
         Tweak::PlainFolderIcons => Hold::PlainFolders,
         Tweak::Folders(act) => Hold::Folders(act),
         Tweak::VoiceMessageSpectrum => Hold::VoiceSpectrum,
         Tweak::VoiceMessageWave => Hold::VoiceWave,
         Tweak::QuickReactions(count) => Hold::QuickReactions(count),
         Tweak::StreamCodecs(options) => return phoenix_runtime::codecs::take(options),
         Tweak::StreamCodecsOff(disabled) => return phoenix_runtime::codecs::disable(disabled),
         Tweak::SoundVolume(percent) => Hold::SoundVolume(percent),
         Tweak::VolumeBoost(percent) => Hold::VolumeBoost(percent),
         Tweak::MicLoopback => Hold::MicLoopback,
         Tweak::SilenceAlert(message) => Hold::SilentAlert(message),
         Tweak::IdleTimeout(minutes) => Hold::IdleTimeout(minutes),
         // The native client has no masked-paste switch to patch; the no-masked-url-paste plugin
         // swaps the pasted text through the composer `paste` filter instead. The owner's crown
         // is set per member through `decorator.set-owner-crown`, not for a whole server.
         Tweak::NoHaptics | Tweak::NoMaskedUrlPaste | Tweak::ForceOwnerCrown => {
            return Err(UiRefusal::NotOnThisPlatform);
         },
         Tweak::NoF1 => Hold::NoF1,
         Tweak::SolidSurfaces => Hold::SolidSurfaces,
         Tweak::NoOnboardingDelay => Hold::NoOnboardingDelay,
         Tweak::NoPushToTalk => Hold::NoPushToTalk,
         Tweak::CommandsWhileReplying => Hold::Patch(Patch::CommandsWhileReplying),
         Tweak::KeepImageLinks => Hold::KeepImageLinks,
         Tweak::FloorRelativeTime => Hold::FloorRelativeTime,
         Tweak::ForwardToSelf => Hold::ForwardToSelf,
         Tweak::AltKrisp => Hold::AltKrisp,
         Tweak::NoRpc => Hold::NoRpc,
         Tweak::BlockKrisp => Hold::BlockKrisp,
         Tweak::AccountStandingButton => Hold::AccountStanding,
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
         Tweak::NoMirroredCamera => Hold::Patch(Patch::NoMirroredCamera),
         Tweak::NoAdoptTagPrompt => Hold::Patch(Patch::NoAdoptTagPrompt),
         Tweak::NoQuestsOnStartup => Hold::Patch(Patch::NoQuestsOnStartup),
         Tweak::PlainTypingDots => Hold::Patch(Patch::PlainTypingDots),
         Tweak::PlainStatusIcons => Hold::Patch(Patch::PlainStatusIcons),
         Tweak::ColorMobileStatus => Hold::Patch(Patch::ColorMobileStatus),
         Tweak::RemoveActivitySection => Hold::Patch(Patch::RemoveActivitySection),
         Tweak::OwnActivityButtons => Hold::Patch(Patch::OwnActivityButtons),
         Tweak::AlwaysShowUsername => Hold::Patch(Patch::AlwaysShowUsername),
         Tweak::PlainMemberNames => Hold::Patch(Patch::PlainMemberNames),
         Tweak::HideServerTags => Hold::Patch(Patch::HideServerTags),
         Tweak::RemoveChannelSuggestions => Hold::Patch(Patch::RemoveChannelSuggestions),
         Tweak::NeverPausePreviews => Hold::Patch(Patch::NeverPausePreviews),
         Tweak::HideCollapsedChannels => Hold::Patch(Patch::HideCollapsedChannels),
         Tweak::ShowResourceChannels => Hold::Patch(Patch::ShowResourceChannels),
         Tweak::NoSettingsAnimation => Hold::Patch(Patch::NoSettingsAnimation),
         Tweak::ShowAllBadges => Hold::Patch(Patch::ShowAllBadges),
         Tweak::HideMutedVoiceIndicator => Hold::Patch(Patch::HideMutedVoiceIndicator),
         Tweak::ForceRoleIcon => Hold::Patch(Patch::ForceRoleIcon),
         Tweak::FixCodeblockGap => Hold::Patch(Patch::FixCodeblockGap),
         Tweak::HideSimplifiedPermissions => Hold::HiddenSimplePermissions,
         Tweak::CollapseSimplifiedPermissions { closed } => Hold::FoldedSimplePermissions { closed },
         Tweak::SortFriendRequests => Hold::SortedFriendRequests,
         Tweak::FriendRequestDates => Hold::FriendRequestDates,
         Tweak::BlockedUserTools => Hold::BlockedUserTools,
         Tweak::RestoreFileDownloadButton => Hold::FileDownload,
         Tweak::MenuQuickReactions(count) if (1..=menu_quick_reactions::MOST).contains(&count) => {
            Hold::Patch(Patch::MenuQuickReactions(count))
         },
         Tweak::AvatarZoom(zoom) => Hold::Patch(Patch::AvatarZoom(zoom)),
         Tweak::MaxAccounts(count) => Hold::Patch(Patch::MaxAccounts(count)),
         Tweak::MenuQuickReactions(_) => {
            return Err(UiRefusal::Failed);
         },
         Tweak::YoutubeEmbedAds => Hold::YoutubeEmbedAds,
         Tweak::YoutubeEmbedUnblock => Hold::YoutubeEmbedUnblock,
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
         Holding::StreamCodecs(id) => phoenix_runtime::codecs::release(id),
         Holding::Tweak(id) | Holding::Hidden(id) => holds::release(id),
      }
   }

   fn sounds(&self) -> Result<Vec<String>, UiRefusal> {
      custom_sounds::names().ok_or(UiRefusal::NotFoundInThisBuild)
   }

   fn replace_sound(
      &self,
      plugin: &str,
      name: &str,
      source: SoundSource,
      volume: u8,
   ) -> Result<Holding, UiRefusal> {
      custom_sounds::replace(plugin, name, &source, volume)
   }

   fn sound_files(&self, plugin: &str) -> Result<Vec<SoundFile>, UiRefusal> {
      sound_files::list(plugin).ok_or(UiRefusal::Failed)
   }

   fn add_sound_file(&self, plugin: &str) -> Result<Option<SoundFile>, UiRefusal> {
      sound_files::add(plugin)
   }

   fn keep_sound_file(
      &self,
      plugin: &str,
      name: &str,
      bytes: &[u8],
   ) -> Result<SoundFile, UiRefusal> {
      sound_files::keep_sound(plugin, name, bytes)
   }

   fn adopt_sound_file(&self, plugin: &str, name: &str) -> Result<Option<SoundFile>, UiRefusal> {
      custom_sounds::adopt(plugin, name)
   }

   fn delete_sound_file(&self, plugin: &str, id: &str) -> Result<(), UiRefusal> {
      sound_files::delete(plugin, id).ok_or(UiRefusal::Failed)
   }

   fn preview_sound(&self, plugin: &str, source: SoundSource, volume: u8) -> Result<(), UiRefusal> {
      custom_sounds::preview(plugin, &source, volume)
   }

   fn stop_sound_preview(&self) {
      sound_clip::stop();
   }

   fn import_sound(&self, _plugin: &str, name: &str) -> Result<bool, UiRefusal> {
      custom_sounds::import(name)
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
         #[serde(default)]
         favorites: bool,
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
      let selected = std::cell::LazyCell::new(|| {
         meta("selected").and_then(|raw| serde_json::from_str::<Selected>(&raw).ok())
      });
      let saved = || selected.as_ref()?.channel_id.as_deref()?.parse::<u64>().ok();
      let holder = |channel| here_server(&database, channel);
      // Windows reads the store with its WAL, so `selected` is the channel
      // open right now, and none on Friends or Home. The message box drawn
      // last can be a profile's "Message @user" box (a DM) or one left
      // behind, so it only stands in where `selected` lags.
      let mut channel = if cfg!(windows) && selected.is_some() {
         saved()
      } else {
         drawn.or_else(saved)
      };
      let mut guild = channel.and_then(holder);
      // Friends has no composer. Ignore the last server drawn there, but
      // keep a server channel opened through Favorites.
      if guild.is_some()
         && folder_toggle::no_server_selected()
         && !selected.as_ref().is_some_and(|page| page.favorites)
      {
         channel = saved().filter(|&id| holder(id).is_none());
         guild = None;
      }
      Here {
         channel: channel.map(|id| id.to_string()),
         guild:   guild.map(|id| id.to_string()),
         me:      meta("me")
            .and_then(|raw| serde_json::from_str::<Me>(&raw).ok())
            .map(|me| me.id),
      }
   }

   #[cfg(any(x86_desktop, arm64_desktop))]
   fn insert_composer(
      &self,
      target: Option<phoenix_runtime::ComposerTarget>,
      text: &str,
   ) -> Result<(), UiRefusal> {
      composer::input::insert(self, target.map(|t| t.channel), text)
   }

   #[cfg(any(x86_desktop, arm64_desktop))]
   fn composer_text(&self, target: Option<phoenix_runtime::ComposerTarget>) -> Option<String> {
      composer::input::text(self, target.map(|t| t.channel))
   }

   #[cfg(any(x86_desktop, arm64_desktop))]
   fn composer_visible(&self, target: phoenix_runtime::ComposerTarget) -> bool {
      composer::input::visible(self, target.channel)
   }

   #[cfg(any(x86_desktop, target_os = "macos"))]
   fn start_gesture(&self, message: u64, gesture: Gesture) -> Result<(), UiRefusal> {
      double_click::pane::queue(message, gesture)
   }

   #[cfg(not(any(x86_desktop, target_os = "macos")))]
   fn start_gesture(&self, _message: u64, _gesture: Gesture) -> Result<(), UiRefusal> {
      Err(UiRefusal::NotOnThisPlatform)
   }

   #[cfg(all(x86_desktop, any(windows, target_os = "linux")))]
   fn record_voice(&self, channel: u64) -> Result<(), UiRefusal> {
      double_click::pane::queue_voice(channel)
   }

   fn double_taps(&self, on: bool) -> Result<(), UiRefusal> {
      double_click::set_wasm_active(on);
      Ok(())
   }

   fn voice_joins(&self, on: bool) -> Result<(), UiRefusal> {
      #[cfg(any(x86_desktop, arm64_desktop))]
      {
         if on && !voice_join::ready() {
            return Err(UiRefusal::NotFoundInThisBuild);
         }
         voice_join::set_wasm_active(on);
         Ok(())
      }
      #[cfg(not(any(x86_desktop, arm64_desktop)))]
      {
         let _ = on;
         Err(UiRefusal::NotOnThisPlatform)
      }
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

   #[cfg(all(x86_desktop, any(windows, target_os = "linux")))]
   fn edited_clicks(&self, on: bool) -> Result<(), UiRefusal> {
      edits::set_clicks(on)
   }

   #[cfg(all(x86_desktop, any(windows, target_os = "linux")))]
   fn image_lens(&self, lens: Option<(u64, phoenix_runtime::ImageLens)>) -> Result<(), UiRefusal> {
      elements::lens::set(lens)
   }

   fn message_clicks(&self, on: bool) -> Result<(), UiRefusal> {
      double_click::set_wasm_clicks(on);
      Ok(())
   }

   fn keys_held(&self) -> Option<HeldKeys> {
      Os::keys_held()
   }

   fn window_focused(&self) -> Option<bool> {
      phoenix_ui_desktop::focused()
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
         Look::ElementRules(css) => {
            if !gpui_theme::is_supported() || !elements::supported() {
               return Err(LookError::NotOnThisPlatform);
            }
            mana_theme::add_rules(id, css).map_err(LookError::Failed)
         },
         Look::Fonts { main, mono } => {
            if !gpui_font::is_supported() {
               return Err(LookError::NotOnThisPlatform);
            }
            looks::set_fonts(owner, main, mono);
            Ok(())
         },
         Look::Timestamps(formats) => {
            timestamps::set(id, formats.clone())
               .then_some(())
               .ok_or_else(|| LookError::Failed("message timestamps aren't found".to_owned()))
         },
      }
   }

   fn drop_look(&self, id: u64) {
      looks::release(&looks::Owner::Wasm(id));
      mana_theme::drop_rules(id);
      timestamps::release(id);
   }

   fn open_themes_folder(&self) -> Result<(), LookError> {
      let dir = looks::themes_dir();
      std::thread::spawn(move || gpui_theme::open_dir(&dir));
      Ok(())
   }

   fn show_folder(&self, dir: &Path) -> Result<(), UiRefusal> {
      gpui_theme::show_dir(dir).map_err(|_| UiRefusal::Failed)
   }

   fn secret(&self, plugin: &str, name: &str) -> Result<Option<String>, SecretError> {
      phoenix_ui_desktop::secret(plugin, name).map_err(secret_error)
   }

   fn set_secret(
      &self,
      plugin: &str,
      name: &str,
      value: Option<&str>,
   ) -> Result<(), SecretError> {
      phoenix_ui_desktop::set_secret(plugin, name, value).map_err(secret_error)
   }

   fn save_path(&self, suggested: &str) -> Result<Option<PathBuf>, UiRefusal> {
      phoenix_ui_desktop::save_path(suggested).map_err(|_| UiRefusal::Failed)
   }

   fn font_families(&self) -> Result<Vec<String>, LookError> {
      if !gpui_font::is_supported() {
         return Err(LookError::NotOnThisPlatform);
      }
      Ok(gpui_font::families())
   }

   fn load_font(&self, bytes: Vec<u8>) -> Result<Vec<String>, LookError> {
      if !gpui_font::takes_files() {
         return Err(LookError::NotOnThisPlatform);
      }
      let families = gpui_font::load_bytes(bytes).map_err(LookError::Failed)?;
      // The flush on the UI thread hands it over and lays text out again.
      mana_theme::request_apply();
      Ok(families)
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
      open_url(url).map_err(|err| {
         log::warn!("open URL: {err}");
         UiRefusal::Failed
      })
   }

   fn discord_texts(&self, asked: &[(String, String)]) -> Vec<String> {
      discord_text::texts(asked)
   }

   fn open_file(&self, title: &str, extensions: &[String]) -> Result<Option<PathBuf>, UiRefusal> {
      let extensions = extensions.iter().map(String::as_str).collect::<Vec<_>>();
      Ok(phoenix_ui_desktop::pick_path(&phoenix_ui_desktop::Pick {
         title,
         label: if extensions.is_empty() { "All Files" } else { "Files" },
         extensions: &extensions,
      }))
   }

   fn show_picture(&self, bytes: Vec<u8>) -> Result<String, UiRefusal> {
      icons::show_picture(bytes).ok_or(UiRefusal::NotFoundInThisBuild)
   }

   fn draw_emoji(&self, emoji: &str, side: u32) -> Result<phoenix_runtime::EmojiPicture, String> {
      phoenix_themes::decode::draw_emoji(emoji, side).map(|drawn| {
         phoenix_runtime::EmojiPicture {
            png:      drawn.png,
            width:    drawn.width,
            baseline: drawn.baseline,
         }
      })
   }

   fn open_image(&self, url: &str) -> Result<(), UiRefusal> {
      avatar_viewer::open(url)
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
      clients::note_store(store.addr());
      // SAFETY: every registry handler takes the store state first, and this
      // runs inside one.
      unsafe { staff::apply(store) };
   }

   fn before_plugins(&self, home: &Path) {
      // First: the import writes files a home that ran before has too.
      if let Err(err) = phoenix_runtime::initial_plugins::prepare_new_install(home) {
         log::warn!("plugins for a new install: {err}");
      }
      equicord_import::run(home);
   }

   fn deliver(&self, event: &str, data: &str, expires: Instant) {
      gateway_send::inject_raw(event, data, expires);
   }

   fn started(&self, _first_run: bool, plugins: &[String]) {
      early_holds::settle(plugins);
      backdrop::started();
      let Some(state) = phoenix_runtime::state() else {
         return;
      };
      let _ = std::fs::create_dir_all(state.plugins_dir());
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
         show_icon:        config::load().tray_icon,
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
      plugin_store::plugins_changed();
      if safe_mode::reason().is_none() {
         phoenix_runtime::initial_plugins::start_downloads();
      }
      app_icon::start();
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
            /// How often a running Cindercord looks for a new release.
            const EVERY: Duration = Duration::from_mins(30);
            phoenix_runtime::update::check_and_apply();
            recovery::refresh_launcher();
            loop {
               std::thread::sleep(EVERY);
               if config::load().auto_update {
                  phoenix_runtime::update::check_and_apply();
               }
            }
         });
      }
      if config.update_themes {
         std::thread::spawn(theme_links::update_all);
      }
      if !health::snapshot().critical_failures().is_empty() {
         recovery::start();
      } else if !config.onboarded {
         onboarding::start();
      }
   }

   fn plugins_changed(&self) {
      early_holds::plugins_changed();
      backdrop::check_soon();
      plugin_store::plugins_changed();
      notices::plugins_changed();
      crate::settings_pages::plugins_changed();
   }

   fn backdrop_changed(&self) {
      backdrop::changed();
   }

   fn refresh(&self) {
      settings::refresh();
      gpui::plugin_page::refresh_open();
   }

   fn toast(&self, message: &str) {
      phoenix_ui_desktop::toast(message);
   }

   fn banner(&self, plugin: &str, banner: phoenix_runtime::Banner<'_>) {
      let phoenix_runtime::Banner {
         title,
         body,
         sticky,
         picture,
         link,
      } = banner;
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
         actions:   link
            .map(|link| {
               let url = link.url.to_owned();
               notices::NoticeAction {
                  session: Some(link.session),
                  ..notices::NoticeAction::new("Open", true, move || {
                     if let Err(err) = open_url(&url) {
                        log::warn!("open a notice's link: {err}");
                        phoenix_ui_desktop::toast("Could not open the link");
                     }
                  })
               }
            })
            .into_iter()
            .collect(),
      });
      if shown.is_none() {
         phoenix_ui_desktop::notify(title, body);
      }
   }

   fn forget_banner_links(&self, session: u64) {
      notices::remove_links(session);
   }

   fn notify(&self, notice: Notice<'_>) {
      match notice {
         // Self-updating installs take plugin updates without asking, whoever ran the check.
         Notice::UpdateAvailable(update)
            if update.loader.is_none() && !update.plugins.is_empty() && config::load().auto_update =>
         {
            phoenix_runtime::update::apply();
         },
         Notice::UpdateAvailable(update) => {
            // The newest update notice, waiting for banners to draw.
            static PENDING: Mutex<Option<(notices::Notice, String)>> = Mutex::new(None);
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
            // The same buttons the Updater tab offers: Restart once the batch is
            // staged, Apply Updates while it still needs installing.
            let actions = if update.loader.is_some() && update_is_staged(update) {
               vec![notices::NoticeAction::new("Restart", true, restart_after_update)]
            } else if !update.plugins.is_empty()
               || (update.loader.is_some() && recovery::installs_loader())
            {
               vec![notices::NoticeAction::new(
                  "Update",
                  true,
                  phoenix_runtime::update::apply,
               )]
            } else {
               Vec::new()
            };
            let notice = notices::Notice {
               duration: actions.is_empty().then_some(notices::DURATION),
               actions,
               ..notices::Notice::plain("Cindercord", "Cindercord update available", Some(&body))
            };
            // The startup check usually beats the overlay hook, and waiting for
            // it here would hold up the launcher refresh that follows the check.
            // One waiter shows the newest notice in PENDING, so checks that land
            // while it waits don't stack banners.
            let waiting = PENDING
               .lock()
               .unwrap_or_else(PoisonError::into_inner)
               .replace((notice, body))
               .is_some();
            if !waiting {
               std::thread::spawn(|| {
                  notices::wait_ready(channel_gate::BANNER_WAIT);
                  let pending = PENDING.lock().unwrap_or_else(PoisonError::into_inner).take();
                  if let Some((notice, body)) = pending
                     && notices::show_update(notice).is_none()
                  {
                     phoenix_ui_desktop::notify("Cindercord update available", Some(&body));
                  }
               });
            }
         },
         Notice::PluginsUpdated(names) if !names.is_empty() => {
            // What it offers is in unless something else is still pending.
            if phoenix_runtime::update::found().is_none() {
               notices::dismiss_update();
            }
            let body = format!("Reloaded: {}", names.join(", "));
            phoenix_ui_desktop::notify("Plugins updated", Some(&body));
         },
         Notice::PluginsUpdated(_) => {},
      }
   }

   fn loader_updates(&self) -> phoenix_runtime::update::LoaderUpdates {
      managed::loader().updates()
   }

   fn discord_build(&self) -> Option<DiscordBuild> {
      discord_version::installed().map(|build| DiscordBuild {
         build,
         distro: discord_pins::KEY,
      })
   }

   fn discord_date(&self) -> Option<String> {
      discord_version::date()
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
               drawn_slots:    health::drawn_slots(),
            }))
         },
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
         ("POST", "/themes/reload") => Some(reload_theme()),
         (method @ ("GET" | "POST"), "/themes/quick-css") => {
            Some(quick_css_route(method, &request.body))
         },
         (m, p) if p.starts_with("/themes/elements") => elements_route(m, p, &request.body),
         (method @ ("GET" | "POST"), "/gpui/actions") => Some(gpui_actions(method, &request.body)),
         #[cfg(windows)]
         ("GET", "/ui/holes") => Some(grab_holes()),
         #[cfg(all(target_os = "macos", debug_assertions))]
         ("GET", "/ui/screen") => Some(screen()),
         #[cfg(all(target_os = "macos", debug_assertions))]
         ("POST", "/ui/input") => Some(input(&request.body)),
         #[cfg(windows)]
         (method, path) => bridge::route(method, path, &request.query, &request.body),
         #[cfg(not(windows))]
         _ => None,
      }
   }

   fn routes(&self) -> &'static str {
      if cfg!(all(target_os = "macos", debug_assertions)) {
         ", GET /ui, POST /ui/devtools, POST /ui/settings, POST /ui/{choose,sheet}, GET /health, \
          GET /themes/tokens, GET /themes/elements, POST /themes/elements, \
          POST /themes/elements/light, POST /themes/reload, GET /themes/quick-css, \
          POST /themes/quick-css, GET /gpui/actions, POST /gpui/actions, GET /ui/screen, \
          POST /ui/input"
      } else if cfg!(windows) {
         ", GET /ui, POST /ui/devtools, POST /ui/settings, POST /ui/{choose,sheet}, GET /health, \
          GET /themes/tokens, GET /themes/elements, POST /themes/elements, \
          POST /themes/elements/light, POST /themes/reload, GET /themes/quick-css, \
          POST /themes/quick-css, GET /gpui/actions, POST /gpui/actions, GET /ui/state, \
          GET /ui/tree[?match=&name=&role=&id=&at=x,y&limit=&text=1], \
          POST /ui/{click,input,press,wait,window}, \
          GET /ui/screen[?holes=1&clip=x,y,w,h&match=&scale=], GET /ui/holes"
      } else {
         ", GET /ui, POST /ui/devtools, POST /ui/settings, POST /ui/{choose,sheet}, GET /health, \
          GET /themes/tokens, GET /themes/elements, POST /themes/elements, \
          POST /themes/elements/light, POST /themes/reload, GET /themes/quick-css, \
          POST /themes/quick-css, GET /gpui/actions, POST /gpui/actions"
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

   fn open_choice(
      &self,
      title: Option<&str>,
      message: Option<&str>,
      options: &[ChoiceSpec],
   ) -> Result<phoenix_runtime::OpenChoice, UiRefusal> {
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
      let choice = modal::open_choice(title, body, items);
      let dialog = Arc::clone(&choice);
      Ok(phoenix_runtime::OpenChoice {
         wait:    Box::new(move || {
            let picked = modal::wait_for_choice(&choice, Duration::from_secs(600));
            Ok(u32::try_from(picked).ok())
         }),
         dismiss: Box::new(move || modal::dismiss_choice(&dialog)),
      })
   }

   fn page_control(&self, control: PageControl) -> Result<(), UiRefusal> {
      let drawn = match control {
         PageControl::Segmented => gpui::hosted::has_segmented(),
         PageControl::Progress => gpui::hosted::has_progress(),
         PageControl::Slider => gpui::hosted::has_slider() && modal::has_entities(),
         // Drawn out of plain divs: its thumbs need a press listener and
         // the pointer to follow.
         PageControl::Range => modal::listens() && phoenix_ui_desktop::has_pointer(),
         PageControl::Radio => gpui::hosted::has_radio(),
         PageControl::Checkbox => gpui::hosted::has_checkbox(),
         PageControl::Badge => gpui::hosted::has_badge(),
         PageControl::ColorPicker => gpui::hosted::has_color_picker() && modal::has_entities(),
         PageControl::ColorSwatches => gpui::hosted::has_color_swatches() && modal::has_entities(),
         PageControl::Markup | PageControl::Panes => true,
         PageControl::Tabs => modal::listens(),
         PageControl::ContextMenu | PageControl::ClickMenu => {
            modal::listens() && phoenix_ui_desktop::has_pointer()
         },
         PageControl::Avatar | PageControl::Label => true,
         PageControl::Box => modal::listens(),
         #[cfg(x86_desktop)]
         PageControl::HoverRow => gpui::supports_hover_style(),
         #[cfg(not(x86_desktop))]
         PageControl::HoverRow => return Err(UiRefusal::NotOnThisPlatform),
         PageControl::ServerIcon => server_icon::ready(),
         PageControl::Tooltip => composer::buttons::has_tooltips(),
         PageControl::HoverUnderline => gpui::supports_hover_style(),
         PageControl::InputKeys => modal::field_keys::ready(),
         PageControl::LinkPaste => modal::field_keys::masks_links(),
         PageControl::Layer
         | PageControl::Floating
         | PageControl::HoverShown
         | PageControl::Motion
         | PageControl::SliderBar
         | PageControl::ScrollEnd => modal::draws_extra(control),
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

   fn supports_decoration(&self, decoration: Decoration) -> Result<(), UiRefusal> {
      if decoration == Decoration::MessageReactions {
         #[cfg(all(x86_desktop, not(target_os = "macos")))]
         return reaction_pills::supported()
            .then_some(())
            .ok_or(UiRefusal::NotFoundInThisBuild);
         #[cfg(not(all(x86_desktop, not(target_os = "macos"))))]
         return Err(UiRefusal::NotOnThisPlatform);
      }
      if decoration == Decoration::TimeoutTooltip && !headers::has_timeout_icon()
         || decoration == Decoration::MessageEdits
            && !(edits::installed() && accessories::tints_body())
         || decoration == Decoration::MessageToolbar
            && !context_menu::supports(MenuTarget::MessageToolbar)
         || decoration == Decoration::MessageMedia && !elements::grays()
      {
         // All of these are for x86-64 Windows and Linux alone.
         return Err(if cfg!(x86_desktop) {
            UiRefusal::NotFoundInThisBuild
         } else {
            UiRefusal::NotOnThisPlatform
         });
      }
      if decoration == Decoration::MemberListTop && !member_list::hooked() {
         return Err(UiRefusal::NotFoundInThisBuild);
      }
      if matches!(
         decoration,
         Decoration::VoiceUser
            | Decoration::VoiceCard
            | Decoration::IncomingCall
      ) {
         #[cfg(x86_desktop)]
         let taken = match decoration {
            Decoration::VoiceUser => voice_places::takes_rows(),
            Decoration::VoiceCard => voice_places::takes_card(),
            _ => voice_places::takes_call(),
         };
         #[cfg(x86_desktop)]
         return taken.then_some(()).ok_or(UiRefusal::NotFoundInThisBuild);
         #[cfg(not(x86_desktop))]
         return Err(UiRefusal::NotOnThisPlatform);
      }
      Ok(())
   }

   fn place_action(&self, id: u64, side: MenuSide, row: &str) -> Result<(), UiRefusal> {
      let place = context_menu::RowPlace::new(side, row).ok_or(UiRefusal::NotFoundInThisBuild)?;
      context_menu::wasm_placed(id, place);
      Ok(())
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

   #[cfg(all(x86_desktop, windows))]
   fn takes_dropped_files(&self) -> Result<(), UiRefusal> {
      chat_files::ready()
         .then_some(())
         .ok_or(UiRefusal::NotFoundInThisBuild)
   }

   #[cfg(all(x86_desktop, windows))]
   fn stage_files(&self, channel: u64, pasted: bool, paths: Vec<PathBuf>) -> Result<(), UiRefusal> {
      chat_files::stage(channel, pasted, paths)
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

   fn media_action_added(&self, action: &WasmMediaAction) -> Result<(), UiRefusal> {
      #[cfg(x86_desktop)]
      return media_actions::added(action);
      #[cfg(not(x86_desktop))]
      {
         let _ = action;
         Err(UiRefusal::NotFoundInThisBuild)
      }
   }

   fn media_action_removed(&self, action: &WasmMediaAction) {
      #[cfg(x86_desktop)]
      media_actions::removed(action.id);
      #[cfg(not(x86_desktop))]
      let _ = action;
   }

   fn completions_added(&self, rows: WasmCompletions) -> Result<(), UiRefusal> {
      completions::added(rows)
   }

   fn completions_removed(&self, id: u64) {
      completions::removed(id);
   }

   #[cfg(x86_desktop)]
   fn fold_added(&self, fold: phoenix_runtime::MessageFold) -> Result<(), UiRefusal> {
      folds::added(fold)
   }

   #[cfg(x86_desktop)]
   fn fold_updated(&self, id: u64, messages: Vec<u64>) {
      folds::updated(id, messages);
   }

   #[cfg(x86_desktop)]
   fn fold_removed(&self, id: u64) {
      folds::removed(id);
   }

   fn decorator_added(&self, decorator: &WasmDecorator) {
      redecorate(decorator.decoration, None);
      // The hook that grays pictures goes in and out at a flush.
      mana_theme::request_apply();
   }

   fn decorator_removed(&self, decorator: &WasmDecorator) {
      redecorate(decorator.decoration, None);
      mana_theme::request_apply();
   }

   fn pressable_decorations(&self, decoration: Decoration) -> bool {
      let draws = match decoration {
         Decoration::ChannelStart | Decoration::ChannelEnd => channels::hooked(),
         #[cfg(x86_desktop)]
         Decoration::IncomingCall => voice_places::takes_call(),
         Decoration::AuthorName => headers::marks() && elements::supported(),
         _ => false,
      };
      draws && modal::can_listen()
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
      | Decoration::MessageMark
      | Decoration::TimeoutTooltip
      | Decoration::MessageContentMarkup
      | Decoration::MessageText
      | Decoration::MessageEdits
      | Decoration::MessageRow
      | Decoration::MessageToolbar
      | Decoration::MessageMedia => accessories::redecorate(id),
      Decoration::ServerTooltip => server_tooltip::redecorate(id),
      Decoration::ProfileSection => profile::redecorate(id),
      #[cfg(x86_desktop)]
      Decoration::ComposerCount => char_count::redecorate(),
      #[cfg(not(x86_desktop))]
      Decoration::ComposerCount => {},
      #[cfg(all(x86_desktop, not(target_os = "macos")))]
      Decoration::MessageReactions => reaction_pills::redecorate(id),
      #[cfg(not(all(x86_desktop, not(target_os = "macos"))))]
      Decoration::MessageReactions => {},
      Decoration::MemberName
      | Decoration::AuthorName
      | Decoration::ChannelStart
      | Decoration::ChannelEnd
      | Decoration::VoiceUser
      | Decoration::VoiceCard
      | Decoration::IncomingCall
      | Decoration::MemberListTop => {
         if decoration == Decoration::AuthorName {
            double_click::set_name_presses(phoenix_runtime::wasm_pressable(decoration));
         }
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
fn grab_rgba(holes: bool) -> Result<(u32, u32, Vec<u8>), String> {
   let grab = backdrop::d3d::grab(std::time::Duration::from_secs(3))?;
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
   Ok((grab.width, grab.height, rgba))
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
   regions.sort_by_key(|region| std::cmp::Reverse(region.pixels));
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

/// The debug shell's `/gpui/actions`: `GET` lists Discord's unit actions, and
/// `POST` runs the one `{"name"}` names, as its keystroke would.
#[cfg(any(x86_desktop, target_os = "macos"))]
fn gpui_actions(method: &str, body: &[u8]) -> remote::Reply {
   #[derive(serde::Deserialize)]
   struct Body {
      name: String,
   }
   #[derive(serde::Serialize)]
   struct Dispatched<'name> {
      dispatched: &'name str,
   }
   if method == "GET" {
      return remote::ok_json(&gpui_actions::names());
   }
   let Ok(Body { name }) = serde_json::from_slice::<Body>(body) else {
      return remote::err(
         "400 Bad Request",
         "expected JSON body {\"name\": \"namespace::Action\"}",
      );
   };
   if !gpui_actions::names().contains(&name.as_str()) {
      return remote::err(
         "404 Not Found",
         &format!("Discord has no unit action {name}"),
      );
   }
   match gpui_actions::dispatch(&name) {
      Ok(()) => remote::ok_json(&Dispatched { dispatched: &name }),
      Err(err) => remote::err("503 Service Unavailable", &err.to_string()),
   }
}

/// A GPUI action waits for a redraw of the main window, which only targeted
/// redraw's targets can ask for.
#[cfg(not(any(x86_desktop, target_os = "macos")))]
fn gpui_actions(_method: &str, _body: &[u8]) -> remote::Reply {
   remote::err(
      "503 Service Unavailable",
      "GPUI actions are not on this platform",
   )
}

/// The debug shell's `/themes/quick-css` routes.
fn quick_css_route(method: &str, body: &[u8]) -> remote::Reply {
   #[derive(serde::Serialize)]
   struct QuickCssReply {
      quick_css: String,
   }
   #[derive(serde::Deserialize)]
   struct QuickCssBody {
      css: String,
   }
   #[derive(serde::Serialize)]
   struct QuickCssSaved {
      saved: bool,
   }
   if method == "GET" {
      return remote::ok_json(&QuickCssReply {
         quick_css: mana_theme::quick_css(),
      });
   }
   if !mana_theme::is_supported() {
      return remote::err(
         "503 Service Unavailable",
         "themes are not supported on this build",
      );
   }
   let Ok(parsed) = serde_json::from_slice::<QuickCssBody>(body) else {
      return remote::err(
         "400 Bad Request",
         "expected JSON body {\"css\": \"...\"}",
      );
   };
   match mana_theme::set_quick_css(&parsed.css) {
      Ok(()) => remote::ok_json(&QuickCssSaved { saved: true }),
      Err(err) => remote::err("409 Conflict", &err),
   }
}

/// The debug shell's `/themes/elements` routes.
fn elements_route(method: &str, path: &str, body: &[u8]) -> Option<remote::Reply> {
   match (method, path) {
      ("GET", "/themes/elements") => Some(remote::ok_json(&elements::recorded())),
      ("POST", "/themes/elements") => Some(record_elements(body)),
      ("POST", "/themes/elements/light") => Some(light_elements(body)),
      _ => None,
   }
}

/// Starts or stops recording the IDs of the containers Discord lays out.
fn record_elements(body: &[u8]) -> remote::Reply {
   #[derive(serde::Deserialize)]
   struct RecordBody {
      record: bool,
      #[serde(default)]
      reset:  bool,
   }
   let Ok(body) = serde_json::from_slice::<RecordBody>(body) else {
      return remote::err(
         "400 Bad Request",
         "expected JSON body {\"record\": true, \"reset\": false}",
      );
   };
   remote::ok_json(&elements::record(body.record, body.reset))
}

/// Paints over the containers at an ID path, or stops with none.
fn light_elements(body: &[u8]) -> remote::Reply {
   #[derive(serde::Deserialize)]
   struct LightBody {
      path: Option<Vec<String>>,
   }
   let Ok(body) = serde_json::from_slice::<LightBody>(body) else {
      return remote::err("400 Bad Request", "expected JSON body {\"path\": [\"id\", ...] or null}");
   };
   remote::ok_json(&elements::light(body.path))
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

/// Where Discord's Home button leads.
const DIRECT_MESSAGES: &str = "discord://-/channels/@me";

/// Goes from a server to Direct Messages with Discord's own shortcut, since the
/// system may hand the link to another client or a browser. False outside
/// servers, where the shortcut goes back to one, and when the last try went
/// nowhere.
#[cfg(x86_desktop)]
fn leave_server() -> bool {
   use std::sync::atomic::{
      AtomicBool,
      Ordering,
   };

   const SHORTCUT: &str = "nav::TogglePreviousGuild";
   /// Longer than Discord takes to draw the other page.
   const LEAVING: Duration = Duration::from_secs(1);
   static TRIED: std::sync::Mutex<Option<(u64, std::time::Instant)>> = std::sync::Mutex::new(None);
   /// A press waits for the window to take it, and a second one would come
   /// back.
   static PRESSING: AtomicBool = AtomicBool::new(false);

   // Held until the press is noted, as two threads may ask at once.
   let mut tried = TRIED
      .lock()
      .unwrap_or_else(std::sync::PoisonError::into_inner);
   if PRESSING.load(Ordering::Acquire) {
      return true;
   }
   let Some(server) = folder_toggle::selected_server() else {
      *tried = None;
      return false;
   };
   if let Some((last, at)) = *tried
      && last == server
      && at.elapsed() < LEAVING * 4
   {
      // Within the first second it may still be drawing the other page.
      return at.elapsed() < LEAVING;
   }
   if !gpui_actions::names().contains(&SHORTCUT) {
      return false;
   }
   PRESSING.store(true, Ordering::Release);
   drop(tried);
   // Off this thread, which may be the one the window draws on.
   std::thread::spawn(move || {
      let pressed = gpui_actions::dispatch(SHORTCUT);
      *TRIED
         .lock()
         .unwrap_or_else(std::sync::PoisonError::into_inner) =
         Some((server, std::time::Instant::now()));
      PRESSING.store(false, Ordering::Release);
      if pressed.is_err() {
         let _ = open_link(DIRECT_MESSAGES);
      }
   });
   true
}

fn open_url(url: &str) -> Result<(), phoenix_ui_desktop::Error> {
   #[cfg(x86_desktop)]
   {
      if url == DIRECT_MESSAGES && leave_server() {
         return Ok(());
      }
      let link = url.to_owned();
      let instead = move || {
         let _ = open_link(&link);
      };
      if navigate::open(url, instead) {
         return Ok(());
      }
   }
   open_link(url)
}

/// Opens `url` through the system, or by handing it to the running Discord.
fn open_link(url: &str) -> Result<(), phoenix_ui_desktop::Error> {
   if phoenix_runtime::permissions::app_url(url) {
      return phoenix_ui_desktop::open_app(url);
   }
   // The system handler may belong to a different client. Phoenix forwards
   // page links on its command line to its running window.
   if url == DIRECT_MESSAGES
      || cfg!(windows) && (is_page_link(url) || phoenix_runtime::remote::in_app(url))
   {
      #[cfg(windows)]
      quiet::hold(Duration::from_secs(8));
      let child = std::env::current_exe()
         .and_then(|exe| std::process::Command::new(exe).arg(url).spawn())
         .map_err(|err| phoenix_ui_desktop::Error::Platform { message: err.to_string() })?;
      // On Unix the child must be reaped. Some builds wait until Discord exits.
      #[cfg(unix)]
      std::thread::spawn(move || {
         let mut child = child;
         let _ = child.wait();
      });
      #[cfg(not(unix))]
      drop(child);
      return Ok(());
   }
   phoenix_ui_desktop::open_url(url)
}

/// Whether `url` names a page in Discord, like a message or a profile, and
/// holds nothing else a command line could take another way.
fn is_page_link(url: &str) -> bool {
   url.strip_prefix("discord://-/").is_some_and(|page| {
      !page.is_empty()
         && page
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"/@-_".contains(&byte))
   })
}

/// Opens user `id`'s profile, off the UI thread since opening a URL can pump
/// window messages.
pub fn open_profile(id: u64) {
   std::thread::spawn(move || open_url(&format!("discord://-/users/{id}")));
}

#[cfg(all(test, windows))]
mod tests {
   #[test]
   fn only_plain_page_links_go_to_the_running_discord() {
      use super::is_page_link;

      assert!(is_page_link("discord://-/users/1"));
      assert!(is_page_link("discord://-/channels/@me/1/2"));
      assert!(is_page_link("discord://-/quest-home"));
      assert!(!is_page_link("discord://-/"));
      assert!(!is_page_link("discord://-/channels/1/2 --flag"));
      assert!(!is_page_link("discord://-/users/1\""));
      assert!(!is_page_link("https://discord.com/channels/1/2"));
   }
}
