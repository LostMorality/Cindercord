//! Native GPUI / Mana modal overlay, syntax-colorized code viewer, and native
//! `TextInput` / `TextArea` editors for Desktop Phoenix.
//!
//! Hooks Discord's window root render (`modal-layer-scrim` ->
//! `WindowRoot::render`) and composes Discord's own
//! `mana_html::hosted::modal::Modal`, `TextInput`, and `TextArea` natively on
//! top of the active window — no Win32 popup windows and no `WebView2`
//! overlays.

mod bar;
mod boxes;
pub mod field_keys;
pub mod layers;
pub mod over;
mod panes;
pub mod reveal;
pub mod search_select;
mod turned;

use std::{
   cell::Cell,
   collections::{
      BTreeSet,
      HashMap,
      HashSet,
      VecDeque,
   },
   ffi::c_void,
   mem::MaybeUninit,
   ops::{
      Deref,
      DerefMut,
   },
   ptr,
   slice,
   str,
   sync::{
      Arc,
      Condvar,
      LazyLock,
      Mutex,
      MutexGuard,
      OnceLock,
      PoisonError,
      atomic::{
         AtomicBool,
         AtomicU64,
         AtomicUsize,
         Ordering,
      },
      mpsc,
   },
   time::{
      Duration,
      Instant,
   },
};

use phoenix_hook::image::Image;
use phoenix_runtime::{
   Align,
   ButtonStyle,
   DialogSize,
   IconSpec,
   PageEvent,
   PageKind,
   PageNode,
   SelectEntry,
   SliderMark,
   TextStyle,
   highlight::{
      self,
      JsonKind,
      Kind,
   },
   js::At,
};
#[cfg(arm64_desktop)]
use phoenix_sigs::locate::{
   gpui_layout::DivLayout,
   modal,
};
use phoenix_sigs::{
   layout,
   locate::{
      fields::{
         FieldLayout,
         Placeholders,
         ValueArg,
      },
      modal::{
         Dismiss,
         ListenerPush,
         ModalLayout,
         OverlayHook,
      },
      scale_fade::ScaleFadeLayout,
      settings,
      vec_push::VecPush,
   },
};

use crate::{
   gpui::{
      self,
      BtnSize,
      BtnVariant,
      RawAnyElement,
      RawButton,
      RawDiv,
      RcFnVtbl,
      Scratch,
      SharedString,
      Style,
      W_FULL,
      argb_to_hsla,
      gpui_px,
      intern_str,
   },
   located::LazyIndex,
   os::{
      DesktopOs,
      Os,
   },
   sret_wrap,
   stacking::Place,
};

const MAX_HIGHLIGHT_LINES: usize = 600;
pub const MONO_FONT: &str = "gg sans mono";

// GitHub-Dark and GitHub-Light syntax accent palettes (ARGB -> HSLA).
struct SyntaxColors {
   key:     u32,
   string:  u32,
   number:  u32,
   bool_:   u32,
   null:    u32,
   punct:   u32,
   keyword: u32,
   comment: u32,
}

const SYNTAX_DARK: SyntaxColors = SyntaxColors {
   key:     0xFF79_C0FF,
   string:  0xFF7E_E787,
   number:  0xFFFF_A657,
   bool_:   0xFFD2_A8FF,
   null:    0xFFFF_7B72,
   punct:   0xFF8B_949E,
   keyword: 0xFFFF_7B72,
   comment: 0xFF8B_949E,
};

const SYNTAX_LIGHT: SyntaxColors = SyntaxColors {
   key:     0xFF05_50AE,
   string:  0xFF11_6329,
   number:  0xFF95_3800,
   bool_:   0xFF66_39BA,
   null:    0xFFCF_222E,
   punct:   0xFF57_606A,
   keyword: 0xFFCF_222E,
   comment: 0xFF57_606A,
};

fn col_muted() -> u32 {
   crate::mana_theme::color_to_argb(crate::mana_theme::sunbird_palette().text_muted)
}

fn col_error() -> u32 {
   crate::mana_theme::color_to_argb(crate::mana_theme::sunbird_palette().danger)
}

fn col_ok() -> u32 {
   crate::mana_theme::color_to_argb(crate::mana_theme::sunbird_palette().positive)
}

// ---------------------------------------------------------------------------
// Public Modal Specs
// ---------------------------------------------------------------------------

/// A clickable action button inside a native GPUI page modal
/// (`phoenix.ui.openPage`).
#[derive(Clone)]
pub struct ModalButton {
   pub label:    String,
   /// Drawn before the label, or as the whole button where the label is
   /// empty. Discord's own `Button` has no icon field the locators reach,
   /// so one that asks for an icon is built here instead.
   pub icon:     Option<IconSpec>,
   /// Which of Mana's two sizes to draw, where the plugin asked for one.
   pub size:     Option<BtnSize>,
   pub danger:   bool,
   /// Drawn as the page's main action.
   pub primary:  bool,
   /// Mana's own look to draw instead of the one the flags above pick.
   pub look:     Option<BtnVariant>,
   pub on_press: Arc<dyn Fn() + Send + Sync>,
}

/// A round icon in [`ModalSection::Links`], `tooltip` under the pointer.
#[derive(Clone)]
pub struct LinkIcon {
   pub svg:      &'static str,
   pub tooltip:  String,
   /// Drawn in the yellow of a picked favorite.
   pub gold:     bool,
   pub on_press: OnPress,
}

/// What pressing an element on a page does, run on a worker thread.
pub type OnPress = Arc<dyn Fn() + Send + Sync>;

/// A section inside a native GPUI page modal (`phoenix.ui.openPage`).
#[derive(Clone)]
pub enum ModalSection {
   /// Starts the settings rows on the built-in plugin page.
   Settings,
   SettingAction {
      label:       String,
      description: Option<String>,
      button:      ModalButton,
   },
   Secret {
      field:       SettingField,
      description: Option<String>,
      set:         bool,
      /// Shared with frame snapshots, true until the blank editor is ready.
      editor:      Option<Arc<AtomicBool>>,
   },
   Buttons {
      title:   Option<String>,
      buttons: Vec<ModalButton>,
   },
   /// Markdown with buttons at the other end of its line.
   Line {
      text:    String,
      buttons: Vec<ModalButton>,
   },
   Text {
      title: Option<String>,
      text:  String,
   },
   Notice {
      title:  String,
      text:   String,
      danger: bool,
   },
   /// A yellow [`Self::Notice`] with a warning sign, as Equicord's
   /// `Notice.Warning`.
   Warning { title: String, text: String },
   /// A section greyed out, whose presses go nowhere.
   Off(Box<Self>),
   /// Starts a card: a side bar down everything until the next card.
   Card { title: String, text: String },
   /// Titles a group of settings, usually inside a card.
   Heading { title: String, text: String },
   /// Small rounded words in a row, a plugin's tags.
   Tags(Vec<String>),
   /// Small buttons, and `icons` at the other end of their line.
   Links {
      buttons: Vec<ModalButton>,
      icons:   Vec<LinkIcon>,
   },
   /// Buttons in a page's footer, left of its Close.
   Footer(Vec<ModalButton>),
   /// Makes the page a plugin's dialog: `subtitle` under its title, `size`
   /// its width, and its `Footer` buttons in place of Close.
   Dialog {
      subtitle: Option<String>,
      size:     DialogSize,
   },
   /// What a dialog without a title draws in its place, from one edge of the
   /// dialog to the other.
   Head {
      page:     u64,
      root:     PageNode,
      on_event: Arc<dyn Fn(PageEvent) + Send + Sync>,
   },
   /// The Role Details window's lists ([`crate::role_details`]).
   RoleDetails(Arc<crate::role_details::Details>),
   Code {
      title:     Option<String>,
      text:      String,
      monospace: bool,
      highlight: bool,
   },
   /// A Mana `Switch` row. The page is rebuilt from its spec every frame, so
   /// `on_toggle` replaces the page with `checked` flipped to show the change.
   Switch {
      id:          String,
      label:       String,
      description: Option<String>,
      checked:     bool,
      on_toggle:   Arc<dyn Fn(bool) + Send + Sync>,
   },
   /// A native text box holding `initial` when the page opens, whose text
   /// goes to `on_change` on a worker thread each time it changes. Its `id`
   /// keeps the same box across frames.
   Field {
      id:          String,
      label:       String,
      description: Option<String>,
      initial:     String,
      /// Shown while the box is empty.
      placeholder: String,
      /// No `value` was given, so an update leaves what the box holds and
      /// only a box drawn for the first time starts from `initial`.
      keep_text:   bool,
      multiline:   bool,
      on_change:   Arc<dyn Fn(String) + Send + Sync>,
   },
   /// A track in its scale's own units, with one thumb (both `values` the
   /// same) or two for a `range`. While a hand holds a thumb the drag's own
   /// values are drawn in place of the spec's ([`crate::slider`]).
   Track {
      title:    Option<String>,
      /// Drawn at the row's right end, like a percentage.
      readout:  Option<String>,
      values:   (f32, f32),
      range:    bool,
      scale:    crate::slider::Scale,
      on_slide: crate::slider::OnSlide,
   },
   /// A wasm plugin's node tree, drawn as built, reporting to `on_event`.
   ///
   /// Under its setting's name and description where it is one's control.
   Tree {
      label:    Option<(String, Option<String>)>,
      page:     u64,
      root:     PageNode,
      on_event: Arc<dyn Fn(PageEvent) + Send + Sync>,
   },
   /// A dropdown showing `chosen`. `toggle` opens and closes its menu of
   /// `options` (label, whether chosen, what picking it does), drawn under it
   /// while `open`, with checkmarks on chosen options when `checks`.
   Select {
      id:          String,
      label:       String,
      description: Option<String>,
      chosen:      String,
      open:        bool,
      /// Where its fallback menu's open state is kept, for a spec that is
      /// not rebuilt when the menu opens.
      menu:        Option<(u64, u32)>,
      checks:      bool,
      /// What it shows while nothing is chosen, for one whose options a text
      /// box narrows.
      search:      Option<String>,
      toggle:      OnPress,
      options:     Vec<(String, bool, OnPress)>,
   },
   /// A keyboard shortcut drawn like Discord's keybind field: `keys` in a box
   /// with Edit Keybind, or Stop Recording and a red box while `recording`,
   /// and Reset when `on_reset` is set.
   Keybind {
      label:       String,
      description: Option<String>,
      keys:        String,
      recording:   bool,
      on_edit:     OnPress,
      on_reset:    Option<OnPress>,
   },
}

/// Specification for a native GPUI plugin page (`phoenix.ui.openPage`).
#[derive(Clone)]
pub struct PageModalSpec {
   pub title:    String,
   pub sections: Vec<ModalSection>,
   /// Where each section sits and how wide it may grow, by its place in
   /// `sections`. Shorter than `sections`, empty included: what it does not
   /// reach takes the whole body's width.
   pub frames:   Vec<SectionFrame>,
}

/// Where a section sits across the body and how wide it may grow. The host
/// caps nothing on its own: `max_width` is only ever what a plugin asked
/// for.
#[derive(Clone, Copy, Default, PartialEq)]
pub struct SectionFrame {
   pub align:     SectionAlign,
   pub max_width: Option<f32>,
}

/// Where a section sits in the body's width.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum SectionAlign {
   /// Across the whole body, where a section sits with no align of its own.
   #[default]
   Stretch,
   Left,
   Center,
   Right,
   /// First child to the left edge, last to the right. Only a row of
   /// buttons draws this; anything else takes [`SectionAlign::Stretch`].
   Spread,
}

/// A native `phoenix.ui.choose` / `showSheet` dialog whose answer a waiting
/// worker thread reads.
pub struct Choice {
   picked: Mutex<Option<i32>>,
   done:   Condvar,
}

impl Choice {
   const fn new() -> Self {
      Self {
         picked: Mutex::new(None),
         done:   Condvar::new(),
      }
   }

   /// Records `index` unless the dialog already answered.
   pub fn pick(&self, index: i32) {
      let mut picked = self.picked.lock().unwrap_or_else(PoisonError::into_inner);
      if picked.is_none() {
         *picked = Some(index);
      }
      drop(picked);
      self.done.notify_all();
   }

   /// Waits for the picked index, or `None` when `timeout` passes first.
   pub fn wait(&self, timeout: Duration) -> Option<i32> {
      let picked = self.picked.lock().unwrap_or_else(PoisonError::into_inner);
      let (picked, _) = self
         .done
         .wait_timeout_while(picked, timeout, |picked| picked.is_none())
         .unwrap_or_else(PoisonError::into_inner);
      *picked
   }
}

/// One button of a native choose dialog.
pub struct ChoiceOption {
   pub label:  String,
   pub danger: bool,
}

#[derive(Clone)]
struct CodeEditorModal {
   id:           u64,
   plugin:       String,
   pending_init: Option<String>,
   status:       FieldStatus,
   /// Where the last save stopped, drawn under the status.
   excerpt:      Option<Excerpt>,
   /// The code drawn read-only in color, or `None` while it is edited, shared
   /// since every frame's snapshot holds it.
   preview:      Option<Arc<CodeLines>>,
   /// The page it opened over, which comes back when it closes.
   under:        Option<(u64, PageModalSpec)>,
}

/// The lines around where a plugin's code failed.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Excerpt {
   /// The first line's number, counted from 1.
   first: usize,
   text:  String,
   /// The failing line and column, marked with a caret.
   caret: Option<(usize, usize)>,
}

impl Excerpt {
   /// Lines shown before and after the failing one.
   const AROUND: usize = 2;

   fn of(code: &str, at: At) -> Option<Self> {
      let lines: Vec<&str> = code
         .split('\n')
         .map(|line| line.trim_end_matches('\r'))
         .collect();
      let (first, last, caret) = match at {
         At::Line { line, column } => {
            let first = line.saturating_sub(Self::AROUND).max(1);
            (
               first,
               (line + Self::AROUND).min(lines.len()),
               Some((line, column)),
            )
         },
         // A missing `}` shows at the end, so show the last lines that hold
         // code.
         At::End => {
            let last = lines.iter().rposition(|line| !line.trim().is_empty())? + 1;
            (last.saturating_sub(Self::AROUND).max(1), last, None)
         },
         At::Nowhere => return None,
      };
      Some(Self {
         first,
         text: lines.get(first - 1..last)?.join("\n"),
         caret,
      })
   }
}

#[derive(Clone)]
enum FieldStatus {
   Idle,
   Working(Arc<()>),
   Failed(String),
}

impl FieldStatus {
   fn line(&self) -> Option<(&str, u32)> {
      match self {
         Self::Idle => None,
         Self::Working(_) => Some(("Downloading and installing plugin...", col_ok())),
         Self::Failed(msg) => Some((msg, col_error())),
      }
   }
}

/// Identity of a secret row. The saved value never enters the modal.
#[derive(Clone)]
pub struct SettingField {
   pub plugin: String,
   pub key:    String,
   pub title:  String,
   /// Runs on a worker thread once the value is saved.
   pub then:   OnPress,
}

/// A one-line field a plugin asks for, like `phoenix.ui.addProfileTab`'s
/// input block.
#[derive(Clone)]
pub struct Prompt {
   pub title:     String,
   /// The label of the button that submits it.
   pub submit:    &'static str,
   pub on_submit: Arc<dyn Fn(String) + Send + Sync>,
}

/// What the one-line field modal's text goes to.
#[derive(Clone)]
enum FieldTarget {
   Install,
   Prompt(Prompt),
}

/// The one-line field modal: a plugin URL to install, or a prompt.
#[derive(Clone)]
struct InstallUrlModal {
   id:           u64,
   target:       FieldTarget,
   pending_init: Option<String>,
   status:       FieldStatus,
   /// The page it opened over, which comes back when it closes.
   under:        Option<(u64, PageModalSpec)>,
}

#[derive(Clone)]
enum ActiveModal {
   Page {
      id:   u64,
      spec: PageModalSpec,
   },
   /// A choose dialog, over the page it returns to when answered.
   Choice {
      spec:   PageModalSpec,
      choice: Arc<Choice>,
      under:  Option<(u64, PageModalSpec)>,
   },
   CodeEditor(CodeEditorModal),
   InstallUrl(InstallUrlModal),
}

/// The active modal copied out of the state lock for one render pass. A choose
/// dialog draws as the page it is.
enum Snapshot {
   /// A page and its own id, which a page replacing it does not share.
   Page(u64, PageModalSpec),
   Choice(PageModalSpec),
   CodeEditor(CodeEditorModal),
   InstallUrl(InstallUrlModal),
}

// ---------------------------------------------------------------------------
// ABI Mirrors & Resolved Discord Symbols
// ---------------------------------------------------------------------------

type RawModal = Scratch<{ layout::SCRATCH_CAP }>;
type RawTextInput = Scratch<{ layout::SCRATCH_CAP }>;
type RawTextArea = Scratch<{ layout::SCRATCH_CAP }>;
type RawScaleFade = Scratch<{ layout::SCALE_FADE_CAP }>;

#[repr(C, align(8))]
#[derive(Clone, Copy)]
pub struct RawEntity {
   id_lo: u32,
   id_hi: u32,
   rest:  [u64; 3],
}
const _: () = assert!(size_of::<RawEntity>() == layout::ENTITY);

#[repr(C)]
struct RawVecAny {
   cap: usize,
   ptr: *mut RawAnyElement,
   len: usize,
}

/// `Workspace::render_overlays(sret, .., window, cx)`, which builds have given
/// four and five arguments. The detour takes and forwards the twelve the
/// locator allows, and a function never reads the extra ones.
type OverlayRenderFn = unsafe extern "C" fn(
   sret: *mut RawVecAny,
   a1: usize,
   a2: usize,
   a3: usize,
   a4: usize,
   a5: usize,
   a6: usize,
   a7: usize,
   a8: usize,
   a9: usize,
   a10: usize,
   a11: usize,
) -> *mut RawVecAny;

/// How many arguments the hooked overlay render takes, the window and its
/// context last.
static OVERLAY_ARGS: AtomicUsize = AtomicUsize::new(5);

/// The main window's scope when the hooked render serves other windows too.
static OVERLAY_SCOPE: OnceLock<phoenix_sigs::locate::modal::Scope> = OnceLock::new();

type ModalNewFn = unsafe extern "C" fn(*mut RawModal, *const SharedString) -> *mut RawModal;
type ModalIntoAnyFn = unsafe extern "C" fn(*mut RawAnyElement, *mut RawModal) -> *mut RawAnyElement;
type ModalChildDivFn =
   unsafe extern "C" fn(*mut RawModal, *mut RawModal, *mut RawDiv) -> *mut RawModal;
type ModalFooterBtnFn =
   unsafe extern "C" fn(*mut RawModal, *mut RawModal, *mut RawButton) -> *mut RawModal;
type DivIdFn = unsafe extern "C" fn(*mut RawDiv, *mut RawDiv, *const u8, usize) -> *mut RawDiv;

type CxNewFieldFn =
   unsafe extern "C" fn(*mut RawEntity, *mut c_void, *mut c_void) -> *mut RawEntity;
type EntityMapGetFn = unsafe extern "C" fn(*mut c_void, u32, u32) -> *mut c_void;
type TextGetFn =
   unsafe extern "C" fn(*mut SharedString, *const c_void, *const c_void) -> *mut SharedString;
/// `Arc<str>` layout for `Arc::drop_slow`: data pointer then payload length.
#[repr(C)]
struct RawArcStr {
   ptr: *const u8,
   len: usize,
}

type ArcDropSlowFn = unsafe extern "C" fn(*mut RawArcStr);
/// `FieldState::set_value(&mut self, value: &String, window, cx)`.
type SetValueFn = unsafe extern "C" fn(*mut c_void, *const RawString, *mut c_void, *mut RawContext);
/// `FieldState::set_value(&mut self, value, cx)`, from 101056.
type SetValueWindowlessFn = unsafe extern "C" fn(*mut c_void, *const RawString, *mut RawContext);
/// `FieldState::set_value(&mut self, data, len, window, cx)`, where the build
/// passes the `&String`'s data and length instead.
type SetValuePromotedFn =
   unsafe extern "C" fn(*mut c_void, *const u8, usize, *mut c_void, *mut RawContext);

/// `FieldState::set_value` in the shape this build takes its value.
#[derive(Clone, Copy)]
enum SetValue {
   Borrowed(SetValueFn),
   Windowless(SetValueWindowlessFn),
   Promoted(SetValuePromotedFn),
}
/// `App::update_entity` behind `dyn FnMut(&mut dyn Any, &mut App)`: the
/// entity, its type name for lease panics, and the closure.
type UpdateEntityDynFn = unsafe extern "C" fn(
   *mut c_void,
   *const RawEntity,
   *const u8,
   usize,
   *mut c_void,
   *const RcFnVtbl,
);
type EntityDowngradeFn = unsafe extern "C" fn(*mut RawEntity, *const RawEntity) -> *mut RawEntity;
type WeakDropFn = unsafe extern "C" fn(*mut c_void);

/// A `String`, which `set_value` borrows: capacity, data, length.
#[repr(C)]
struct RawString {
   cap: usize,
   ptr: *const u8,
   len: usize,
}

/// `Context<FieldState>`: the app and the field's `WeakEntity`.
#[repr(C, align(8))]
struct RawContext {
   app:  *mut c_void,
   weak: RawEntity,
}
type TextInputNewFn =
   unsafe extern "C" fn(*mut RawTextInput, *const RawEntity) -> *mut RawTextInput;
type TextInputIntoAnyFn =
   unsafe extern "C" fn(*mut RawAnyElement, *mut RawTextInput) -> *mut RawAnyElement;
type TextAreaNewFn = unsafe extern "C" fn(*mut RawTextArea, *const RawEntity) -> *mut RawTextArea;
type TextAreaIntoAnyFn =
   unsafe extern "C" fn(*mut RawAnyElement, *mut RawTextArea) -> *mut RawAnyElement;
type ListenerPushFn = unsafe extern "C" fn(*mut c_void, *mut u8, *const RcFnVtbl);
type IsHoveredFn = unsafe extern "C" fn(*const c_void, *const c_void) -> bool;
type AnimationFrameFn = unsafe extern "C" fn(*mut c_void, *mut c_void);
type ScaleFadeIntoAnyFn = unsafe extern "C" fn(
   *mut RawAnyElement,
   *mut RawScaleFade,
   *const c_void,
) -> *mut RawAnyElement;

struct ScaleFadeSymbols {
   into_any:   ScaleFadeIntoAnyFn,
   caller_loc: *const c_void,
   layout:     ScaleFadeLayout,
}

struct ModalSymbols {
   vec_push_any:        gpui::VecPusher,
   modal_new:           ModalNewFn,
   modal_into_any:      ModalIntoAnyFn,
   modal_child_div:     ModalChildDivFn,
   modal_footer_button: ModalFooterBtnFn,
   div_id:              DivIdFn,
   layout:              ModalLayout,
}

#[derive(Clone, Copy)]
enum ListenerPusher {
   Call(ListenerPushFn),
   Inline(gpui::VecPusher),
}

/// Click-outside-to-close, wired the way Discord's own overlay `backdrop` is.
struct DismissSymbols {
   push:                 ListenerPusher,
   is_hovered:           IsHoveredFn,
   /// `Div` offset of its `Box<Interactivity>`.
   interactivity:        usize,
   mouse_down_listeners: usize,
   propagate_event:      usize,
}

/// `build(out, name, len, kind, closure)` of a dismiss stack entry's config.
type DismissBuildFn = unsafe extern "C" fn(*mut u8, *const u8, usize, u8, *const u8);
/// `register(config, window, cx)`, which takes the config.
type DismissRegisterFn = unsafe extern "C" fn(*mut u8, *mut c_void, *mut c_void);

/// What [`register_dismiss`] calls, from
/// [`phoenix_sigs::locate::dismiss_stack::dismiss_stack`].
struct DismissStack {
   build:    DismissBuildFn,
   register: DismissRegisterFn,
   kind:     u8,
   /// The on-dismiss vtable `build` stores, which ours replaces.
   theirs:   usize,
   /// Ours: the same closure size and align, so Discord frees the `Rc` with
   /// the layout it allocated, and [`dismiss_modal`] as its `call`.
   ours:     &'static RcFnVtbl,
}

struct TextFieldSymbols {
   cx_new_single:       CxNewFieldFn,
   cx_new_multiline:    CxNewFieldFn,
   entity_map_get:      EntityMapGetFn,
   text_get:            TextGetFn,
   arc_drop_slow:       ArcDropSlowFn,
   set_value:           SetValue,
   update_entity_dyn:   UpdateEntityDynFn,
   entity_downgrade:    EntityDowngradeFn,
   weak_drop:           WeakDropFn,
   text_input_new:      TextInputNewFn,
   text_input_into_any: TextInputIntoAnyFn,
   text_area_new:       TextAreaNewFn,
   text_area_into_any:  TextAreaIntoAnyFn,
   layout:              FieldLayout,
}

// SAFETY: resolved static function pointers in `Discord.exe`.
unsafe impl Send for ModalSymbols {}
unsafe impl Sync for ModalSymbols {}
unsafe impl Send for TextFieldSymbols {}
unsafe impl Sync for TextFieldSymbols {}
unsafe impl Send for DismissSymbols {}
unsafe impl Sync for DismissSymbols {}
unsafe impl Send for ScaleFadeSymbols {}
unsafe impl Sync for ScaleFadeSymbols {}

static ORIG_OVERLAY_RENDER: OnceLock<OverlayRenderFn> = OnceLock::new();

/// The Settings layer's render, `fn(sret, layer, window, cx) -> sret`.
type SettingsLayerFn = unsafe extern "C" fn(
   *mut RawAnyElement,
   *mut c_void,
   *mut c_void,
   *mut c_void,
) -> *mut RawAnyElement;
static ORIG_SETTINGS_LAYER: OnceLock<SettingsLayerFn> = OnceLock::new();
/// Whether the open modal is drawn inside the Settings layer, from Settings'
/// first render while it is open until it closes. GPUI renders `Workspace` and
/// Settings independently (each re-renders only when notified, and replays its
/// last frame otherwise), so deciding this per frame made the modal flash
/// between the two.
static IN_SETTINGS: AtomicBool = AtomicBool::new(false);
/// The profile popout's render, `fn(sret: *mut Option<AnyElement>, this, cx,
/// captures) -> sret`, from [`modal::profile_layer`].
type ProfileLayerFn = unsafe extern "C" fn(
   *mut RawAnyElement,
   *mut c_void,
   *mut c_void,
   *mut c_void,
) -> *mut RawAnyElement;
static ORIG_PROFILE_LAYER: OnceLock<ProfileLayerFn> = OnceLock::new();
/// Where the open modal goes among Discord's windows.
static PLACE: Place = Place::new();
/// How many times a modal was opened or replaced, for [`PLACE`].
static OPENINGS: AtomicU64 = AtomicU64::new(0);
/// The priority the workspace draws the open modal at over a dialog of
/// Discord's, 0 when it opened over none. Neither Settings nor the profile
/// popout draws it then.
static RAISED: AtomicUsize = AtomicUsize::new(0);
/// The one of [`OPENINGS`] the profile popout last drew over itself, which is
/// never raised.
static PROFILE_DREW: AtomicU64 = AtomicU64::new(0);
/// Whether the open modal is drawn over the profile popout, which Discord draws
/// above the workspace's overlays. Set by the popout's render while both are
/// open, cleared when it renders without a popout or the modal closes.
static IN_PROFILE: AtomicBool = AtomicBool::new(false);
/// Workspace overlay renders since the popout last drew the modal. The popout
/// render may stop running once no popout is open, so after
/// [`PROFILE_MISSES`] of them the workspace draws the modal again.
static PROFILE_MISSED: AtomicUsize = AtomicUsize::new(0);
const PROFILE_MISSES: usize = 3;
/// Where `captures` holds the popout render's `&mut Window`: what it passes
/// `overlay_draw` as the window (2383+ Windows builds). Only trusted while it
/// matches the window the workspace overlays last drew in.
const PROFILE_WINDOW_AT: usize = 0x20;
/// The window and `App` `Workspace::render_overlays` last ran with.
static LAST_WINDOW: AtomicUsize = AtomicUsize::new(0);
static LAST_APP: AtomicUsize = AtomicUsize::new(0);
/// Logged once: the popout render's window or app did not match.
static PROFILE_MISMATCH: AtomicBool = AtomicBool::new(false);
/// When a profile popout that can take the modal last rendered, like
/// [`SETTINGS_AT`].
static PROFILE_AT: AtomicU64 = AtomicU64::new(0);
/// When Settings last rendered, in ms since [`gpui::now_ms`]'s start.
static SETTINGS_AT: AtomicU64 = AtomicU64::new(0);
/// Settings this recently rendered may still be open: the press that opens a
/// modal from it re-renders it first.
const SETTINGS_RECENT_MS: u64 = 500;
/// Whether a redraw is due once [`SETTINGS_RECENT_MS`] has passed.
static RECHECK: AtomicBool = AtomicBool::new(false);

static MODAL_SYM: OnceLock<ModalSymbols> = OnceLock::new();
static FIELD_SYM: OnceLock<TextFieldSymbols> = OnceLock::new();
static DISMISS_SYM: OnceLock<DismissSymbols> = OnceLock::new();
static DISMISS_STACK: OnceLock<DismissStack> = OnceLock::new();
static ANIMATION_FRAME: OnceLock<AnimationFrameFn> = OnceLock::new();
static SCALE_FADE: OnceLock<ScaleFadeSymbols> = OnceLock::new();
static PUMP_RUNNING: AtomicBool = AtomicBool::new(false);
/// Set while one mouse press is dispatched if it landed on the modal card.
static PRESS_IN_CARD: AtomicBool = AtomicBool::new(false);
static FORCE_UPDATE: OnceLock<phoenix_sigs::locate::gpui::ForceUpdate> = OnceLock::new();

// Discord's `modal-layer-card` spring parameters (open underdamped, close overdamped).
const MODAL_SCALE_FROM: f32 = 0.90;
const OPEN_STIFFNESS: f32 = 1000.0;
const OPEN_DAMPING: f32 = 48.0;
const CLOSE_STIFFNESS: f32 = 1200.0;
const CLOSE_DAMPING: f32 = 80.0;
const SETTLE_POS: f32 = 0.0004;
const SETTLE_VEL: f32 = 0.01;
const MAX_TRANSITION_SECS: f32 = 0.45;
const FALLBACK_TICK: Duration = Duration::from_millis(16);

#[derive(Clone, Copy)]
struct Transition {
   started:   Instant,
   from:      f32,
   vel0:      f32,
   target:    f32,
   stiffness: f32,
   damping:   f32,
}

impl Transition {
   const fn open(now: Instant) -> Self {
      Self::open_from(0.0, 0.0, now)
   }

   const fn open_from(from: f32, vel0: f32, now: Instant) -> Self {
      Self {
         started: now,
         from,
         vel0,
         target: 1.0,
         stiffness: OPEN_STIFFNESS,
         damping: OPEN_DAMPING,
      }
   }

   const fn close_from(from: f32, vel0: f32, now: Instant) -> Self {
      Self {
         started: now,
         from,
         vel0,
         target: 0.0,
         stiffness: CLOSE_STIFFNESS,
         damping: CLOSE_DAMPING,
      }
   }

   fn sample(&self, now: Instant) -> (f32, f32, bool) {
      let t = now.saturating_duration_since(self.started).as_secs_f32();
      if t >= MAX_TRANSITION_SECS {
         return (self.target, 0.0, true);
      }
      let d0 = self.from - self.target;
      let k = self.stiffness;
      let c = self.damping;
      let delta = c.mul_add(c, -4.0 * k);
      let (disp, vel) = if delta < 0.0 {
         let alpha = 0.5 * c;
         let wd = (-delta).sqrt() * 0.5;
         let b = alpha.mul_add(d0, self.vel0) / wd;
         let decay = (-alpha * t).exp();
         let (sin, cos) = (wd * t).sin_cos();
         let disp = decay * d0.mul_add(cos, b * sin);
         let vel = decay
            * b.mul_add(wd, -(alpha * d0))
               .mul_add(cos, (-d0).mul_add(wd, -(alpha * b)) * sin);
         (disp, vel)
      } else if delta > 0.0 {
         let root = delta.sqrt();
         let r1 = f32::midpoint(-c, root);
         let r2 = f32::midpoint(-c, -root);
         let c1 = (-r2).mul_add(d0, self.vel0) / (r1 - r2);
         let c2 = d0 - c1;
         let e1 = (r1 * t).exp();
         let e2 = (r2 * t).exp();
         (c1.mul_add(e1, c2 * e2), (c1 * r1).mul_add(e1, c2 * r2 * e2))
      } else {
         let alpha = 0.5 * c;
         let b = alpha.mul_add(d0, self.vel0);
         let decay = (-alpha * t).exp();
         let disp = decay * b.mul_add(t, d0);
         let vel = decay * (-alpha * b).mul_add(t, alpha.mul_add(-d0, b));
         (disp, vel)
      };
      if disp.abs() <= SETTLE_POS && vel.abs() <= SETTLE_VEL {
         (self.target, 0.0, true)
      } else {
         (self.target + disp, vel, false)
      }
   }
}

struct RenderFrame {
   snapshot:    Snapshot,
   progress:    f32,
   animating:   bool,
   interactive: bool,
   instance_id: u64,
}

/// The most dialogs a plugin can have open under its newest one, so one that
/// opens them in a loop cannot pile them up without end.
const MAX_BENEATH: usize = 8;

struct ModalState {
   active:      Option<ActiveModal>,
   /// Pages a dialog was opened over, oldest first. Closing what is on screen
   /// uncovers the last.
   beneath:     Vec<(u64, PageModalSpec)>,
   closing:     Option<ActiveModal>,
   transition:  Option<Transition>,
   instance_id: u64,
}

impl ModalState {
   const fn empty() -> Self {
      Self {
         active:      None,
         beneath:     Vec::new(),
         closing:     None,
         transition:  None,
         instance_id: 0,
      }
   }

   const fn is_visible(&self) -> bool {
      self.active.is_some() || self.closing.is_some()
   }

   fn sample_current(&self, now: Instant) -> (f32, f32) {
      match self.transition {
         Some(tr) => {
            let (pos, vel, _) = tr.sample(now);
            (pos, vel)
         },
         None if self.active.is_some() => (1.0, 0.0),
         None => (0.0, 0.0),
      }
   }

   fn open(&mut self, modal: ActiveModal, now: Instant) {
      if self.active.is_none() {
         if let Some(tr) = self.transition {
            let (pos, vel, _) = tr.sample(now);
            self.transition = Some(Transition::open_from(pos, vel, now));
         } else {
            self.instance_id = self.instance_id.wrapping_add(1).max(1);
            self.transition = Some(Transition::open(now));
         }
      }
      self.closing = None;
      self.active = Some(modal);
      PLACE.open(OPENINGS.fetch_add(1, Ordering::AcqRel) + 1);
   }

   /// Opens `modal` over the page on screen, which comes back once `modal`
   /// closes. Anything else on screen is replaced, as [`Self::open`] does.
   fn open_over(&mut self, modal: ActiveModal, now: Instant) {
      if self.beneath.len() < MAX_BENEATH
         && let Some(ActiveModal::Page { id, spec }) = self.active.as_ref()
      {
         self.beneath.push((*id, spec.clone()));
      }
      self.open(modal, now);
   }

   /// Takes page `id` out from under what covers it.
   fn drop_beneath(&mut self, id: u64) -> bool {
      let before = self.beneath.len();
      self.beneath.retain(|(page, _)| *page != id);
      self.beneath.len() != before
   }

   fn close(&mut self, now: Instant) -> bool {
      let Some(taken) = self.active.take() else {
         return false;
      };
      let restored = uncover(&taken).or_else(|| {
         self
            .beneath
            .pop()
            .map(|(id, spec)| ActiveModal::Page { id, spec })
      });
      if let Some(restored) = restored {
         self.active = Some(restored);
         self.closing = None;
      } else {
         let (pos, vel) = self.sample_current(now);
         self.closing = Some(taken);
         self.transition = Some(Transition::close_from(pos, vel, now));
      }
      true
   }

   /// Closes the prompt or editor dialog `id` if it is still open.
   fn close_field(&mut self, id: u64, now: Instant) -> bool {
      matches!(
         &self.active,
         Some(
            ActiveModal::CodeEditor(CodeEditorModal { id: cur, .. })
            | ActiveModal::InstallUrl(InstallUrlModal { id: cur, .. }),
         ) if *cur == id
      ) && self.close(now)
   }

   // A download can finish after the plugin opened a permission question or
   // the user started a second install, even during the same transition.
   fn finish_install(&mut self, download: &Arc<()>, error: Option<String>) -> bool {
      let Some(ActiveModal::InstallUrl(field)) = &mut self.active else {
         return false;
      };
      if !matches!(&field.status, FieldStatus::Working(id) if Arc::ptr_eq(id, download)) {
         return false;
      }
      if let Some(error) = error {
         field.status = FieldStatus::Failed(error);
      } else {
         self.close(Instant::now());
      }
      true
   }

   fn render_frame(&mut self, now: Instant) -> Option<RenderFrame> {
      // A page that was replaced or uncovered rather than faded out leaves
      // no closing snapshot, so nothing can draw its queued keys again and
      // they are free from the first frame after it went.
      if self.closing.is_none() {
         flush_recycles();
      }
      if let Some(active) = self.active.as_mut() {
         let (progress, animating) = match self.transition {
            Some(tr) => {
               let (pos, _, settled) = tr.sample(now);
               if settled {
                  self.transition = None;
                  (1.0, false)
               } else {
                  (pos, true)
               }
            },
            None => (1.0, false),
         };
         return Some(RenderFrame {
            snapshot: snapshot_modal(active, true),
            progress,
            animating,
            interactive: true,
            instance_id: self.instance_id,
         });
      }
      let closing = self.closing.as_mut()?;
      let (progress, settled) = self.transition.map_or((0.0, true), |tr| {
         let (pos, _, settled) = tr.sample(now);
         (pos, settled)
      });
      if settled {
         self.closing = None;
         self.transition = None;
         flush_recycles();
         return None;
      }
      Some(RenderFrame {
         snapshot: snapshot_modal(closing, false),
         progress,
         animating: true,
         interactive: false,
         instance_id: self.instance_id,
      })
   }
}

fn snapshot_modal(modal: &mut ActiveModal, take_init: bool) -> Snapshot {
   match modal {
      ActiveModal::Page { id, spec } => Snapshot::Page(*id, spec.clone()),
      ActiveModal::Choice { spec, .. } => Snapshot::Choice(spec.clone()),
      ActiveModal::CodeEditor(ed) => {
         Snapshot::CodeEditor(CodeEditorModal {
            id:           ed.id,
            plugin:       ed.plugin.clone(),
            pending_init: if take_init {
               ed.pending_init.take()
            } else {
               None
            },
            status:       ed.status.clone(),
            excerpt:      ed.excerpt.clone(),
            preview:      ed.preview.clone(),
            under:        None,
         })
      },
      ActiveModal::InstallUrl(inst) => {
         Snapshot::InstallUrl(InstallUrlModal {
            id:           inst.id,
            target:       inst.target.clone(),
            pending_init: if take_init {
               inst.pending_init.take()
            } else {
               None
            },
            status:       inst.status.clone(),
            under:        None,
         })
      },
   }
}

static MODAL_OPEN: AtomicBool = AtomicBool::new(false);
static NEXT_PAGE_ID: AtomicU64 = AtomicU64::new(1);

/// Marks a page drawn outside a modal. The first bit left: 63 is the wasm
/// host's `OWNED`, which a wasm panel id already carries, and 62 is where
/// the theme editor's trees count from.
const OUTSIDE_MODAL: u64 = 1 << 61;

/// Takes a page drawn outside a modal out of [`NEXT_PAGE_ID`]'s range, since
/// both key the same drag and text box state.
pub const fn page_outside_modal(id: u64) -> u64 {
   id | OUTSIDE_MODAL
}

/// Whether what draws right now is outside a modal. A wasm panel's body keeps
/// its page's own id, so the tree cannot tell.
fn draws_outside_modal() -> bool {
   ACTION_PAGE
      .with(Cell::get)
      .is_some_and(|page| page & OUTSIDE_MODAL != 0)
}

static ACTIVE_MODAL: LazyLock<Mutex<ModalState>> = LazyLock::new(|| Mutex::new(ModalState::empty()));

struct ActiveGuard(MutexGuard<'static, ModalState>);

impl Deref for ActiveGuard {
   type Target = ModalState;

   fn deref(&self) -> &Self::Target {
      &self.0
   }
}

impl DerefMut for ActiveGuard {
   fn deref_mut(&mut self) -> &mut Self::Target {
      &mut self.0
   }
}

impl Drop for ActiveGuard {
   /// `MODAL_OPEN` changes only under this lock, so a close racing an open
   /// cannot leave a held or closing modal undrawn.
   fn drop(&mut self) {
      #[cfg(windows)]
      VISIBLE_PAGE.store(
         match self.0.active.as_ref() {
            Some(ActiveModal::Page { id, .. }) if self.0.is_visible() => *id,
            _ => 0,
         },
         Ordering::Release,
      );
      MODAL_OPEN.store(self.0.is_visible(), Ordering::Release);
   }
}

pub fn is_open() -> bool {
   MODAL_OPEN.load(Ordering::Acquire)
}

fn active_modal() -> ActiveGuard {
   ActiveGuard(ACTIVE_MODAL.lock().unwrap_or_else(PoisonError::into_inner))
}

/// Has GPUI render the view rendering now again next frame, as its own
/// animations do, and returns whether it asked. Does nothing where
/// `animation_frame` was not located.
///
/// # Safety
///
/// Called on the UI thread inside a render, with that render's live `window`
/// and `app`.
pub unsafe fn request_animation_frame(window: *mut c_void, app: *mut c_void) -> bool {
   if let Some(&anim_frame) = ANIMATION_FRAME.get()
      && !window.is_null()
      && !app.is_null()
   {
      // SAFETY: forwarded from the caller.
      unsafe { anim_frame(window, app) };
      return true;
   }
   false
}

pub fn schedule_next_frame(window: *mut c_void, app: *mut c_void) {
   // SAFETY: called on the GPUI main thread with live `window` and `app`.
   let requested = unsafe { request_animation_frame(window, app) };
   if requested || PUMP_RUNNING.swap(true, Ordering::AcqRel) {
      return;
   }
   let wanted = || active_modal().transition.is_some() || drag_live();
   std::thread::spawn(move || {
      loop {
         std::thread::sleep(FALLBACK_TICK);
         let keep_going = wanted();
         force_redraw();
         if keep_going {
            continue;
         }
         PUMP_RUNNING.store(false, Ordering::Release);
         // A drag or fade that began after the sample above found the flag
         // still set and started no pump of its own.
         if !wanted() || PUMP_RUNNING.swap(true, Ordering::AcqRel) {
            break;
         }
      }
   });
}

fn wrap_scale_fade(
   child: RawAnyElement,
   progress: f32,
   instance_id: u64,
) -> Result<RawAnyElement, RawAnyElement> {
   let Some(sf) = SCALE_FADE.get() else {
      return Err(child);
   };
   let at = &sf.layout;
   let mut raw = RawScaleFade::zeroed();
   raw.put(at.child, child);
   raw.put(at.opacity_range, [0.0f32, 1.0f32]);
   raw.put(at.label_none, 0xFFu8);
   raw.put(at.element_id + at.element_id_tag_off, at.element_id_tag);
   raw.put(at.element_id + at.element_id_key, instance_id);
   raw.put(
      at.element_id + at.element_id_str,
      SharedString::from_static("sunbird-modal-scale"),
   );
   raw.put(at.progress, progress);
   raw.put(at.scale_from, MODAL_SCALE_FROM);
   raw.put(at.origin, 0u32);
   raw.put(at.fade, 1u8);
   if let Some(size_full) = at.size_full {
      raw.put(size_full, 1u8);
   }
   // SAFETY: `into_any`, `caller_loc`, and every field offset in `at` were
   // decoded from Discord's binary and bounds-checked against `SCALE_FADE_CAP`.
   let out = unsafe {
      let mut out = MaybeUninit::<RawAnyElement>::uninit();
      (sf.into_any)(out.as_mut_ptr(), &raw mut raw, sf.caller_loc);
      out.assume_init()
   };
   Ok(out)
}

/// Main-thread-owned GPUI `Entity<FieldState>` handles, lazily created on first
/// render when `window` and `app` are live.
struct FieldEntities {
   url:       Option<RawEntity>,
   prompt:    Option<RawEntity>,
   secret:    Option<RawEntity>,
   code:      Option<RawEntity>,
   search:    Option<RawEntity>,
   bookmarks: Option<RawEntity>,
}

impl FieldEntities {
   const fn slot(&mut self, which: FieldSlot) -> &mut Option<RawEntity> {
      match which {
         FieldSlot::Secret => &mut self.secret,
         FieldSlot::Url => &mut self.url,
         FieldSlot::Prompt => &mut self.prompt,
         FieldSlot::Code => &mut self.code,
         FieldSlot::Search => &mut self.search,
         FieldSlot::Bookmarks => &mut self.bookmarks,
      }
   }
}

static FIELD_ENTITIES: LazyLock<Mutex<FieldEntities>> = LazyLock::new(|| {
   Mutex::new(FieldEntities {
      url:    None,
      prompt: None,
      secret: None,
      code:   None,
      search: None,
      bookmarks: None,
   })
});

/// A page's text box, with the text last seen in it, and whether it waits to
/// be filled from its section's `initial`.
struct PageFieldState {
   entity: RawEntity,
   /// So a closed page's entity is only taken by a box of the same shape.
   multiline: bool,
   seen:      String,
   refill:    bool,
   /// The value last set, so the first read can tell it from a user edit.
   written: Option<String>,
   /// The value the plugin last gave, so an update that repeats it leaves
   /// what was typed since alone.
   given:    String,
   /// Text reported to `on_change` that the plugin has not handed back yet:
   /// an `onInput` echo lags the keyboard, so a value found here is old text
   /// coming back, not a new one to write.
   reported: VecDeque<String>,
   /// A value a panel update set, written on the box's next frame.
   write:    Option<String>,
   /// The plugin's last `set` count drawn, which refills the box when it moves.
   set:      u32,
   /// The last ask for the text cursor followed.
   focus:    u32,
   /// What it does with keys, and the focus id of its editor, 0 when unknown.
   keys:     Option<field_keys::FieldKeys>,
   focused:  u64,
   /// A masked link to put in place of the picked text on its next frame.
   #[cfg_attr(
      not(all(x86_desktop, windows)),
      allow(dead_code, reason = "only Windows reads the clipboard")
   )]
   link:     Option<(String, field_keys::Picked)>,
}

/// Reports kept per box. An echo further behind than this is written.
const MOST_REPORTED: usize = 64;

/// Sets each JS field to the `value` a panel update gave it, unless that
/// value is what the plugin gave before or an echo of the box's own reports.
pub fn follow_page_fields(sections: &[ModalSection]) {
   let mut fields = PAGE_FIELDS.lock().unwrap_or_else(PoisonError::into_inner);
   for section in sections {
      let ModalSection::Field {
         id,
         initial,
         keep_text: false,
         ..
      } = section
      else {
         continue;
      };
      if let Some(field) = fields.get_mut(id)
         && follows(&mut field.given, &mut field.reported, initial)
      {
         field.write = Some(initial.clone());
      }
   }
}

/// Whether `value` from the plugin is new text for its box, rather than the
/// value it gave last time or one of the box's own reports coming back.
pub fn follows(given: &mut String, reported: &mut VecDeque<String>, value: &str) -> bool {
   if value == given {
      return false;
   }
   value.clone_into(given);
   if let Some(at) = reported.iter().position(|text| text == value) {
      reported.drain(..=at);
      false
   } else {
      reported.clear();
      true
   }
}

/// Page text boxes by section id, while their page or panel is open.
static PAGE_FIELDS: LazyLock<Mutex<HashMap<String, PageFieldState>>> =
   LazyLock::new(|| Mutex::new(HashMap::new()));

/// Closed pages' text box entities, which the boxes drawn next take rather
/// than make more: the runtime has no way to drop an entity, so they live
/// while Discord runs the way sliders' do.
static FREE_FIELDS: LazyLock<Mutex<Vec<(bool, RawEntity)>>> =
   LazyLock::new(|| Mutex::new(Vec::new()));

/// Page control keys freed since the frame began, which draw nothing
/// until the next one: a frame holding an older copy of the page would
/// otherwise bring a freed box back with nothing left to free it. Taken
/// after the [`PAGE_FIELDS`] and [`PAGE_SLIDERS`] locks.
struct Retired {
   ids:      HashSet<String>,
   prefixes: Vec<String>,
}

impl Retired {
   fn holds(&self, id: &str) -> bool {
      self.ids.contains(id) || self.prefixes.iter().any(|prefix| id.starts_with(prefix))
   }
}

static RETIRED: LazyLock<Mutex<Retired>> = LazyLock::new(|| {
   Mutex::new(Retired {
      ids:      HashSet::new(),
      prefixes: Vec::new(),
   })
});

/// Which lifetime of a JS page's text box stands at each place: a field put
/// back where another section stood in between takes a new key, so it never
/// inherits the old box's text.
struct FieldLives {
   next:  u64,
   lives: HashMap<(u64, usize), u64>,
}

static FIELD_LIVES: LazyLock<Mutex<FieldLives>> = LazyLock::new(|| {
   Mutex::new(FieldLives {
      next:  0,
      lives: HashMap::new(),
   })
});

/// The key of the text box at place `at` of `owner`'s sections.
fn field_id(owner: u64, at: usize) -> String {
   let mut held = FIELD_LIVES.lock().unwrap_or_else(PoisonError::into_inner);
   let FieldLives { next, lives } = &mut *held;
   let life = *lives.entry((owner, at)).or_insert_with(|| {
      *next = next.wrapping_add(1);
      *next
   });
   drop(held);
   format!("sunbird-page-{owner}-{at}-{life}")
}

/// Gives each text box in `sections` its key once the plugin's getters have
/// run, so an update a getter made cannot hand a field a key it retired.
pub fn name_sections(owner: u64, sections: &mut [ModalSection]) {
   for (at, section) in sections.iter_mut().enumerate() {
      if let ModalSection::Field { id, .. } = section {
         *id = field_id(owner, at);
      }
   }
}

/// Forgets the lifetimes of `owner`'s text boxes at places `kept` does not
/// hold, returning the keys they gave.
fn forget_field_lives(owner: u64, kept: &HashSet<usize>) -> Vec<String> {
   let mut forgotten = Vec::new();
   FIELD_LIVES
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .lives
      .retain(|&(of, at), &mut life| {
         let keep = of != owner || kept.contains(&at);
         if !keep {
            forgotten.push(format!("sunbird-page-{owner}-{at}-{life}"));
         }
         keep
      });
   forgotten
}

/// The page a [`ModalSection::Tree`] among the sections of JS page `owner` is
/// drawn as, apart from wasm pages and [`page_outside_modal`], whose numbers
/// overlap.
pub const fn section_tree(owner: u64) -> u64 {
   (1 << 60) | owner
}

/// Hands a closed page's or panel's text box entities to the boxes drawn
/// next. `sections` names the owner of a JS page's section boxes and `nodes`
/// every tree that drew some. Only the spaces it drew in are named, since
/// the counters overlap and a wrong key would free another page's boxes.
pub fn recycle_fields(sections: Option<u64>, nodes: &[u64]) {
   let prefixes: Vec<String> = sections
      .map(|page| format!("sunbird-page-{page}-"))
      .into_iter()
      .chain(nodes.iter().map(|page| format!("sunbird-tree-{page}-")))
      .collect();
   if prefixes.is_empty() {
      return;
   }
   if let Some(page) = sections {
      forget_field_lives(page, &HashSet::new());
      crate::scrolling::recycle(&format!("sunbird-tree-{}-", section_tree(page)));
   }
   let mut fields = PAGE_FIELDS.lock().unwrap_or_else(PoisonError::into_inner);
   let mut free = FREE_FIELDS.lock().unwrap_or_else(PoisonError::into_inner);
   fields.retain(|id, field| {
      let open = !prefixes.iter().any(|prefix| id.starts_with(prefix));
      if !open {
         free.push((field.multiline, field.entity));
      }
      open
   });
   drop(free);
   RETIRED
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .prefixes
      .extend(prefixes);
   drop(fields);
}

/// A text box a page's sections hold: its place among them and its key.
pub struct KeptField {
   at: usize,
   id: String,
}

/// The text boxes `sections` hold, for [`keep_page_fields`].
pub fn kept_fields(sections: &[ModalSection]) -> Vec<KeptField> {
   sections
      .iter()
      .enumerate()
      .filter_map(|(at, section)| {
         match section {
            ModalSection::Field { id, .. } => Some(KeptField { at, id: id.clone() }),
            _ => None,
         }
      })
      .collect()
}

/// Frees the boxes `owner`'s sections drew in places `kept` (the fields the
/// panel now draws) does not hold. A box keeps what was typed while its
/// field stays.
pub fn keep_page_fields(owner: u64, kept: &[KeptField]) {
   let prefix = format!("sunbird-page-{owner}-");
   let kept_places = kept
      .iter()
      .map(|field| field.at)
      .collect::<HashSet<usize>>();
   let kept_ids = kept
      .iter()
      .map(|field| field.id.as_str())
      .collect::<HashSet<&str>>();
   let mut retired = forget_field_lives(owner, &kept_places);
   let mut fields = PAGE_FIELDS.lock().unwrap_or_else(PoisonError::into_inner);
   let mut free = FREE_FIELDS.lock().unwrap_or_else(PoisonError::into_inner);
   fields.retain(|id, field| {
      let keep = !id.starts_with(&prefix) || kept_ids.contains(id.as_str());
      if !keep {
         free.push((field.multiline, field.entity));
         retired.push(id.clone());
      }
      keep
   });
   drop(free);
   RETIRED
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .ids
      .extend(retired);
   drop(fields);
}

/// A closed page's spaces, named as [`recycle_fields`] takes them: the JS
/// page that keys its sections' boxes, and the trees that also draw sliders.
struct Recycle {
   sections: Option<u64>,
   nodes:    Vec<u64>,
}

/// Pages whose boxes and slider states are freed once their modal has
/// finished fading, as [`recycle_page_later`] takes them.
static PENDING_RECYCLE: Mutex<Vec<Recycle>> = Mutex::new(Vec::new());

/// Frees a closed page's boxes and slider states once its modal has faded,
/// since the closing frames still draw them.
pub fn recycle_page_later(sections: Option<u64>, nodes: &[u64]) {
   PENDING_RECYCLE
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .push(Recycle {
         sections,
         nodes: nodes.to_vec(),
      });
   // A page replaced after it settled starts no frame of its own, and the
   // flush waits for one.
   refresh_overlays();
}

/// Runs on the frame that ends a close, where nothing draws the page again.
fn flush_recycles() {
   let pending = std::mem::take(
      &mut *PENDING_RECYCLE
         .lock()
         .unwrap_or_else(PoisonError::into_inner),
   );
   for Recycle { sections, nodes } in pending {
      recycle_fields(sections, &nodes);
      forget_selects(
         &sections
            .into_iter()
            .chain(nodes.iter().copied())
            .collect::<Vec<u64>>(),
      );
      for page in nodes {
         recycle_sliders(page);
      }
   }
}

/// A page slider's `Entity<SliderState>`, the range and value the plugin
/// last set, and the value last seen in the state.
struct PageSliderState {
   entity: RawEntity,
   set:    [f32; 4],
   seen:   f32,
}

/// Page sliders by node id, and the states of closed pages' sliders, which
/// the next sliders take rather than make more: the runtime has no way to
/// drop an entity, so they live while Discord runs.
struct PageSliders {
   live: HashMap<String, PageSliderState>,
   free: Vec<RawEntity>,
}

static PAGE_SLIDERS: LazyLock<Mutex<PageSliders>> = LazyLock::new(|| {
   Mutex::new(PageSliders {
      live: HashMap::new(),
      free: Vec::new(),
   })
});

/// The mark a thumb at `value` stops on.
fn nearest_mark(value: f32, marks: &[SliderMark]) -> Option<f32> {
   marks
      .iter()
      .map(|mark| mark.value)
      .min_by(|a, b| (a - value).abs().total_cmp(&(b - value).abs()))
}

/// Recycles page control states and scroll handles after the last frame.
pub fn recycle_sliders(page: u64) {
   let prefix = format!("sunbird-tree-{page}-");
   crate::scrolling::recycle(&prefix);
   retire_sliders(page, None);
}

/// Retires slider and picker entities missing from the updated page.
pub fn retire_sliders(page: u64, tree: Option<&PageNode>) {
   fn controls(node: &PageNode, keys: &mut HashSet<u32>) {
      if matches!(
         node.kind,
         PageKind::Slider { .. } | PageKind::ColorPicker { .. } | PageKind::ColorSwatches { .. }
      ) {
         keys.insert(node.key);
      }
      for child in &node.children {
         controls(child, keys);
      }
   }
   let mut kept = HashSet::new();
   if let Some(tree) = tree {
      controls(tree, &mut kept);
   }
   let prefix = format!("sunbird-tree-{page}-");
   let mut held = PAGE_SLIDERS.lock().unwrap_or_else(PoisonError::into_inner);
   let PageSliders { live, free } = &mut *held;
   live.retain(|id, slider| {
      let gone = id
         .strip_prefix(&prefix)
         .and_then(|key| key.parse::<u32>().ok())
         .is_some_and(|key| !kept.contains(&key));
      if gone {
         free.push(slider.entity);
      }
      !gone
   });
   drop(held);
   let mut pickers = PICKERS.lock().unwrap_or_else(PoisonError::into_inner);
   let Pickers { live, free } = &mut *pickers;
   live.retain(|&(owner, key), picker| {
      let keep = owner != page || kept.contains(&key);
      if !keep {
         free.push(picker.entity);
      }
      keep
   });
   drop(pickers);
}

#[derive(Default)]
struct Pickers {
   live: HashMap<(u64, u32), Picker>,
   free: Vec<RawEntity>,
}

static PICKERS: LazyLock<Mutex<Pickers>> = LazyLock::new(Mutex::default);

struct Picker {
   entity:   RawEntity,
   revision: u64,
   seen:     u32,
   action:   u64,
   on_event: Arc<dyn Fn(PageEvent) + Send + Sync>,
}

impl Picker {
   fn report(&mut self, node: u32, color: u32) {
      if color == self.seen {
         return;
      }
      let on_event = Arc::clone(&self.on_event);
      let revision = self.revision;
      let event = PageEvent::Picked { node, color, revision };
      if queue_page_work(Box::new(move || on_event(event))).is_ok() {
         self.seen = color;
      }
   }

   fn id(&self, control: &str) -> String {
      // GPUI interns the id for the life of the process. Reuse it with the entity.
      format!(
         "sunbird-{control}-{}-{}",
         self.entity.id_lo, self.entity.id_hi
      )
   }

   fn element(&self) -> Option<gpui::RawAnyElement> {
      // SAFETY: the picker retains a live state entity and the builder clones it.
      unsafe { gpui::hosted::color_picker(&self.id("picker"), (&raw const self.entity).cast()) }
   }
}

type PageJob = Box<dyn FnOnce() + Send>;

/// Runs page text box edits and presses on one thread in the order the frames
/// saw them, so a page never rebuilds from two threads at once.
pub fn page_work(job: impl FnOnce() + Send + 'static) {
   let _ = queue_page_work(Box::new(job));
}

fn queue_page_work(job: PageJob) -> Result<(), PageJob> {
   static WORKER: Mutex<Option<mpsc::Sender<PageJob>>> = Mutex::new(None);
   let mut worker = WORKER.lock().unwrap_or_else(PoisonError::into_inner);
   if worker.is_none() {
      let (tx, rx) = mpsc::channel::<PageJob>();
      *worker = std::thread::Builder::new()
         .name("sunbird-page-work".to_owned())
         .spawn(move || {
            while let Ok(job) = rx.recv() {
               if std::panic::catch_unwind(std::panic::AssertUnwindSafe(job)).is_err() {
                  log::error!("desktop modal: a page job panicked");
               }
            }
         })
         .inspect_err(|err| log::warn!("desktop modal: page worker: {err}"))
         .ok()
         .map(|_| tx);
   }
   let Some(tx) = worker.as_ref() else {
      return Err(job);
   };
   let result = tx.send(job).map_err(|err| {
      *worker = None;
      err.0
   });
   drop(worker);
   result
}

pub fn dismiss_page(job: impl FnOnce() + Send + 'static) {
   if let Err(job) = queue_page_work(Box::new(job)) {
      job();
   }
}

/// Fills the text boxes whose keys start with `prefix` from their sections'
/// values again on their next frame, for the page that opens fresh.
pub fn refill_page_fields(prefix: &str) {
   for (_, field) in PAGE_FIELDS
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .iter_mut()
      .filter(|(id, _)| id.starts_with(prefix))
   {
      field.refill = true;
   }
}

/// Has the text box `id` take the text cursor again when next asked to.
fn forget_page_focus(id: &str) {
   if let Some(field) = PAGE_FIELDS
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .get_mut(id)
   {
      field.focus = 0;
   }
}

/// Ensures page field `id` has an entity, returning it.
fn ensure_page_field(
   app: *mut c_void,
   window: *mut c_void,
   id: &str,
   multiline: bool,
   placeholder: &'static str,
) -> Option<RawEntity> {
   // A one-line entity drawn as a multiline element draws nothing, so an
   // update that changes a section's shape hands its entity back and takes
   // one of the shape now asked for, carrying over what was typed.
   let carried = {
      let mut fields = PAGE_FIELDS.lock().unwrap_or_else(PoisonError::into_inner);
      match fields.get(id) {
         Some(field) if field.multiline == multiline => return Some(field.entity),
         Some(_) => {
            let old = fields.remove(id);
            drop(fields);
            old.map(|old| {
               // SAFETY: called from a GPUI callback with a live `app`, and the
               // old entity is still in its entity map.
               let typed = unsafe { read_field_text(app, &old.entity) };
               FREE_FIELDS
                  .lock()
                  .unwrap_or_else(PoisonError::into_inner)
                  .push((old.multiline, old.entity));
               (old, typed)
            })
         },
         None => {
            drop(fields);
            None
         },
      }
   };
   let recycled = {
      let mut free = FREE_FIELDS.lock().unwrap_or_else(PoisonError::into_inner);
      let taken = free
         .iter()
         .position(|&(was, _)| was == multiline)
         .map(|at| free.swap_remove(at).1);
      drop(free);
      taken
   };
   let entity = match recycled {
      Some(entity) => {
         // The box keeps the placeholder it was built with, which is the one
         // the last section to use it asked for.
         // SAFETY: called from a GPUI callback with a live `app`, and a
         // recycled entity is still in its entity map.
         unsafe { write_placeholder(app, &entity, placeholder) };
         entity
      },
      // SAFETY: called from a GPUI callback with live `app` and `window`.
      None => unsafe { new_field_entity(app, window, multiline, placeholder) }?,
   };
   let mut fields = PAGE_FIELDS.lock().unwrap_or_else(PoisonError::into_inner);
   // Checked under the lock its key was freed under, so a close between
   // here and the frame's end cannot slip past it.
   if RETIRED
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .holds(id)
   {
      drop(fields);
      FREE_FIELDS
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .push((multiline, entity));
      return None;
   }
   // `refill` writes the section's own value before anything reads the box,
   // so a recycled one never shows the text it closed with. A box that only
   // changed shape is written what it held instead.
   fields.entry(id.to_owned()).or_insert_with(|| {
      match carried {
         Some((old, typed)) => {
            // A value an update gave with the new shape still wins.
            let write = old.write.or(typed).unwrap_or_else(|| old.seen.clone());
            PageFieldState {
               entity,
               multiline,
               write: Some(write),
               seen: old.seen,
               refill: false,
               written: None,
               given: old.given,
               reported: old.reported,
               set: old.set,
               focus: old.focus,
               keys: None,
               focused: 0,
               link: None,
            }
         },
         None => {
            PageFieldState {
               entity,
               multiline,
               seen: String::new(),
               refill: true,
               written: None,
               given: String::new(),
               reported: VecDeque::new(),
               write: None,
               set: 0,
               focus: 0,
               keys: None,
               focused: 0,
               link: None,
            }
         },
      }
   });
   drop(fields);
   Some(entity)
}

/// Writes every page field's `initial` value before the page opens.
pub fn prime_page(spec: &PageModalSpec, app: *mut c_void, window: *mut c_void) {
   if app.is_null() || window.is_null() {
      return;
   }
   if FIELD_SYM.get().is_none() {
      log::warn!("desktop modal: field symbols unavailable; plugin page fields stay empty");
      return;
   }
   for section in &spec.sections {
      let section = match section {
         ModalSection::Off(section) => section,
         section => section,
      };
      let ModalSection::Field {
         id,
         initial,
         placeholder,
         multiline,
         ..
      } = section
      else {
         continue;
      };
      let placeholder = gpui::intern_str(placeholder);
      let Some(entity) = ensure_page_field(app, window, id, *multiline, placeholder) else {
         continue;
      };
      // SAFETY: a GPUI callback on the main thread, outside any render and
      // our locks, with live `app` and `window`.
      unsafe { set_field_text(app, window, &entity, initial) };
      let mut fields = PAGE_FIELDS.lock().unwrap_or_else(PoisonError::into_inner);
      if let Some(field) = fields.get_mut(id) {
         field.refill = false;
         field.written = Some(initial.to_owned());
         field.given.clone_from(initial);
         field.reported.clear();
      }
   }
}

/// Which kept field entity a field draws: the modals' one-line and multiline
/// fields, or the Cindercord page's search box.
#[derive(Clone, Copy, PartialEq, Eq)]
enum FieldSlot {
   Secret,
   Url,
   Prompt,
   Code,
   Search,
   Bookmarks,
}

/// A text box drawn on a page, and what it holds.
pub struct PageField {
   pub element: RawAnyElement,
   pub text:    String,
}

/// The Cindercord page's search box, which keeps its text while the page is
/// closed.
pub fn search_field(app: *mut c_void, window: *mut c_void) -> Option<PageField> {
   search_field_for(app, window, "Search for a plugin...")
}

/// [`search_field`] showing `placeholder` while empty.
pub fn search_field_for(
   app: *mut c_void,
   window: *mut c_void,
   placeholder: &'static str,
) -> Option<PageField> {
   const PLACEHOLDER: &str = "Search for a plugin...";
   let tf = FIELD_SYM.get()?;
   // SAFETY: called from the settings section's render on the GPUI main
   // thread, with its live `app` and `window`.
   let ent = unsafe { ensure_field_entity(app, window, FieldSlot::Search, PLACEHOLDER) }?;
   // SAFETY: as above, and the field's entity is not leased while the section
   // renders.
   let text = unsafe { read_field_text(app, &ent) }.unwrap_or_default();
   // SAFETY: `ent` is the live search field's entity.
   let element = unsafe { field_element(tf, ent, None, placeholder) };
   Some(PageField { element, text })
}

/// What the tab bar's search says while empty.
const BOOKMARKS_HINT: &str = "Search bookmarks";

/// Makes the tab bar's search field, which takes the window its later draws
/// are not handed.
///
/// # Safety
/// `app` and `window` are the live ones of the GPUI main thread.
pub unsafe fn open_bookmark_field(app: *mut c_void, window: *mut c_void) -> bool {
   // SAFETY: the caller's.
   FIELD_SYM.get().is_some()
      && unsafe { ensure_field_entity(app, window, FieldSlot::Bookmarks, BOOKMARKS_HINT) }.is_some()
}

/// The field [`open_bookmark_field`] made. Main thread only.
pub fn bookmark_field() -> Option<PageField> {
   let tf = FIELD_SYM.get()?;
   let ent = (*FIELD_ENTITIES
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .slot(FieldSlot::Bookmarks))?;
   // SAFETY: the process's app on its main thread, and an entity of its own.
   let text = unsafe { read_field_text(gpui::known_app(), &ent) }.unwrap_or_default();
   // SAFETY: as above.
   let element = unsafe { field_element(tf, ent, None, BOOKMARKS_HINT) };
   Some(PageField { element, text })
}

#[derive(Clone)]
enum ModalAction {
   Close,
   PageButton(Arc<dyn Fn() + Send + Sync>),
   Switch(Arc<dyn Fn(bool) + Send + Sync>),
   /// A native `Select`'s options, picked by index.
   Select(Vec<OnPress>),
   SaveCode(u64, String),
   CopyCode,
   TogglePreview,
   SubmitInstallUrl,
   Secret(u64, String, SecretAction),
   /// A slider's thumb, which a press starts dragging.
   Thumb(crate::slider::Grab),
   /// A slider drawn as a bar, which a press on moves.
   Bar(bar::Grab),
   /// The page and node the pointer is over.
   Over(u64, u32),
}

/// Who keeps an action alive. A press is dispatched after the frame that drew
/// it and Settings renders frames of its own between, so a frame's actions
/// answer for two frames; GPUI can replay a frame without rebuilding the
/// overlay, so a panel's answer for its last two draws.
#[derive(Clone, Copy)]
enum Holder {
   Frame(u64),
   Modal,
   Panel(u64),
}

struct ModalActions {
   next:       u64,
   generation: u64,
   /// The first id each panel's latest draw registered.
   drawn_from: HashMap<u64, u64>,
   /// Stable ids for native `Select` / `Radio` / `Segmented` callbacks, keyed
   /// by `(panel, control_id)` with an option fingerprint so open popups keep
   /// working across repaints while option replacements or reorderings allocate
   /// a fresh id and reject obsolete selections.
   selects:    HashMap<(Option<u64>, String), (u64, u64)>,
   held:       HashMap<u64, (Holder, ModalAction)>,
}

impl ModalActions {
   fn advance_frame(&mut self) {
      self.generation = self.generation.wrapping_add(1);
      let before = self.generation.wrapping_sub(1);
      self.held.retain(|_, (holder, _)| match holder {
         Holder::Frame(at) => *at == before,
         Holder::Modal | Holder::Panel(_) => true,
      });
   }
}

static MODAL_ACTIONS: LazyLock<Mutex<ModalActions>> = LazyLock::new(|| {
   Mutex::new(ModalActions {
      next:       0,
      generation: 0,
      drawn_from: HashMap::new(),
      selects:    HashMap::new(),
      held:       HashMap::new(),
   })
});

fn modal_actions() -> MutexGuard<'static, ModalActions> {
   MODAL_ACTIONS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Opens a frame, dropping the actions of the frame before last. A page is
/// built from the workspace overlay or the Settings layer, so both call this
/// and the millisecond keeps one frame from dropping what the other just
/// registered.
fn start_frame() {
   static LAST: AtomicU64 = AtomicU64::new(u64::MAX);
   let now = gpui::now_ms();
   if LAST.swap(now, Ordering::Relaxed) == now {
      return;
   }
   let mut actions = modal_actions();
   actions.advance_frame();
   drop(actions);
   // Every frame that could still hold a freed box has finished drawing.
   let fields = PAGE_FIELDS.lock().unwrap_or_else(PoisonError::into_inner);
   let mut retired = RETIRED.lock().unwrap_or_else(PoisonError::into_inner);
   retired.ids.clear();
   retired.prefixes.clear();
   drop(retired);
   drop(fields);
}

thread_local! {
   /// The page whose draw registers actions right now. Only the GPUI thread
   /// draws, so a thread of its own is enough.
   static ACTION_PAGE: Cell<Option<u64>> = const { Cell::new(None) };
}

/// Holds every action registered while it lives under `page`, and restores
/// whatever scope it interrupted.
struct ActionScope(Option<u64>);

impl Drop for ActionScope {
   fn drop(&mut self) {
      ACTION_PAGE.with(|at| at.set(self.0));
   }
}

fn scope_actions(page: u64) -> ActionScope {
   ActionScope(ACTION_PAGE.with(|at| at.replace(Some(page))))
}

/// Starts `panel`'s draw, dropping what its draw before last registered.
pub fn begin_panel_actions(panel: u64) {
   let mut actions = modal_actions();
   let from = actions.next;
   if let Some(old) = actions.drawn_from.insert(panel, from) {
      let selects: Vec<u64> = actions
         .selects
         .iter()
         .filter_map(|(&(of, _), &(_, id))| (of == Some(panel)).then_some(id))
         .collect();
      actions.held.retain(|&id, (holder, _)| {
         !matches!(holder, Holder::Panel(of) if *of == panel)
            || id >= old
            || selects.contains(&id)
      });
   }
}

pub fn forget_panel_actions(panel: u64) {
   retain_panel_actions_where(|of| of != panel);
}

/// Drops the actions of every panel but `open`'s: one closed mid-render can
/// have registered again after [`forget_panel_actions`].
pub fn retain_panel_actions(open: &[u64]) {
   retain_panel_actions_where(|of| open.contains(&of));
}

fn retain_panel_actions_where(keep: impl Fn(u64) -> bool) {
   let mut actions = modal_actions();
   actions.drawn_from.retain(|&panel, _| keep(panel));
   actions.selects.retain(|(panel, _), _| panel.is_none_or(&keep));
   actions.held.retain(|_, (holder, _)| match holder {
      Holder::Panel(panel) => keep(*panel),
      Holder::Frame(_) | Holder::Modal => true,
   });
}

fn clear_modal_selects() {
   let mut actions = modal_actions();
   actions.selects.retain(|(panel, _), _| panel.is_some());
   actions.held.retain(|_, (holder, _)| !matches!(holder, Holder::Modal));
}

fn register_modal_action(action: ModalAction) -> u64 {
   let panel = ACTION_PAGE
      .with(Cell::get)
      .filter(|page| page & OUTSIDE_MODAL != 0)
      .map(|page| page & !OUTSIDE_MODAL);
   let mut actions = modal_actions();
   let holder = panel.map_or(Holder::Frame(actions.generation), Holder::Panel);
   let id = actions.next;
   actions.next = id.wrapping_add(1);
   actions.held.insert(id, (holder, action));
   id
}

/// Tells a control's options apart, so a popup opened on other options never
/// picks from these.
fn select_fingerprint<'a>(items: impl IntoIterator<Item = (&'a str, &'a str)>) -> u64 {
   use std::hash::{
      Hash,
      Hasher,
   };
   let mut hasher = std::hash::DefaultHasher::new();
   items.into_iter().for_each(|item| item.hash(&mut hasher));
   hasher.finish()
}

fn register_select_action(select_id: &str, fingerprint: u64, presses: Vec<OnPress>) -> u64 {
   let panel = ACTION_PAGE
      .with(Cell::get)
      .filter(|page| page & OUTSIDE_MODAL != 0)
      .map(|page| page & !OUTSIDE_MODAL);
   let mut actions = modal_actions();
   let key = (panel, select_id.to_owned());
   let id = match actions.selects.get(&key).copied() {
      Some((prev_fp, id)) if prev_fp == fingerprint => id,
      old => {
         if let Some((_, old_id)) = old {
            actions.held.remove(&old_id);
         }
         let id = actions.next;
         actions.next = id.wrapping_add(1);
         actions.selects.insert(key, (fingerprint, id));
         id
      },
   };
   let holder = panel.map_or(Holder::Modal, Holder::Panel);
   actions.held.insert(id, (holder, ModalAction::Select(presses)));
   id
}

fn lookup_modal_action(id: u64) -> Option<ModalAction> {
   modal_actions().held.get(&id).map(|(_, action)| action.clone())
}

/// Whether a drag or a released slider thumb's settling is live. Drags follow
/// the OS pointer between frames, so frames have to keep coming meanwhile.
pub fn drag_live() -> bool {
   crate::floating_panels::dragging()
      || crate::slider::held()
      || crate::dm_list::dragging()
      || crate::tab_bar::dragging()
      || crate::notices::swiping()
}

// ---------------------------------------------------------------------------
// Vtables for Modal on_close (3 args), Modal Buttons (4 args), & update_entity
// ---------------------------------------------------------------------------

static MODAL_CLOSE_VTBL: RcFnVtbl = RcFnVtbl::for_u64(modal_close_callback as *const c_void);
static MODAL_SWITCH_VTBL: RcFnVtbl = RcFnVtbl::for_u64(modal_switch_callback as *const c_void);
static MODAL_SELECT_VTBL: RcFnVtbl = RcFnVtbl::for_u64(modal_select_callback as *const c_void);
static SWATCH_PICK_VTBL: RcFnVtbl = RcFnVtbl::for_u64(swatch_pick_callback as *const c_void);
static SWATCH_POPOUT_VTBL: RcFnVtbl = RcFnVtbl::for_u64(swatch_popout_callback as *const c_void);
static SWATCH_OPEN_VTBL: RcFnVtbl = RcFnVtbl::for_u64(swatch_open_callback as *const c_void);
static MODAL_BTN_VTBL: RcFnVtbl = RcFnVtbl::for_u64(modal_button_callback as *const c_void);

// `Box<dyn Fn(&MouseDownEvent, DispatchPhase, &Hitbox, &mut Window, &mut App)>`
// vtables for zero-sized listeners, so the box holds no allocation.
static SCRIM_PRESS_VTBL: RcFnVtbl = RcFnVtbl::zst(scrim_press as *const c_void);
static CARD_PRESS_VTBL: RcFnVtbl = RcFnVtbl::zst(card_press as *const c_void);
static SWALLOW_PRESS_VTBL: RcFnVtbl = RcFnVtbl::zst(swallow_press as *const c_void);

/// A press on a plain element on a page, like a dropdown's picker. It is
/// zero-sized, so the [`ModalAction`]'s id plus one rides in its data pointer.
static MODAL_PRESS_VTBL: RcFnVtbl = RcFnVtbl::zst(modal_press as *const c_void);

/// A press on a slider's thumb, which carries the thumb's index plus one.
static THUMB_PRESS_VTBL: RcFnVtbl = RcFnVtbl::zst(thumb_press as *const c_void);

pub const PHASE_BUBBLE: u8 = 0;
pub const PHASE_CAPTURE: u8 = 1;

/// Closes the open modal when mana's dismiss stack picks it, on Escape.
///
/// Rust ABI like [`scrim_press`]: `call(self, window, cx)`.
unsafe fn dismiss_modal(_data: *const u8, _window: *mut c_void, _app: *mut c_void) {
   // A stale entry lives until the next frame, so this may find none open.
   // An open popout is over the modal, so it goes first.
   let _ = std::panic::catch_unwind(|| {
      if !crate::gif_picker::close_list()
         && !crate::plugin_menu::close()
         && !crate::popout::close()
         && !panes::close_menu()
      {
         close_active();
      }
   });
}

/// Registers the open modal in mana's dismiss stack for this frame, under
/// `name`, so Escape closes it before what it is drawn over.
///
/// Runs only from a view's render, where `register` finds the view.
pub fn register_dismiss(name: &'static str, window: *mut c_void, app: *mut c_void) {
   let Some(stack) = DISMISS_STACK.get() else {
      return;
   };
   // The entry's config, 0x88 bytes on 2026-11 builds, which `build` fills and
   // `register` takes.
   let mut config = Scratch::<0x100>::zeroed();
   // The closure `build` moves into the entry, never read: `stack.ours`
   // ignores it and drops nothing.
   let closure = Scratch::<0x400>::zeroed();
   // SAFETY: Discord's builder fills `config`, which is larger than its config,
   // and copies `closure`, larger than the closure it takes, into an `Rc`.
   unsafe {
      (stack.build)(
         config.as_mut_ptr(),
         name.as_ptr(),
         name.len(),
         stack.kind,
         closure.as_ptr(),
      );
   }
   let (words, _) = config.bytes().as_chunks::<{ size_of::<usize>() }>();
   let slot = words.iter().position(|word| *word == stack.theirs.to_ne_bytes());
   let Some(slot) = slot else {
      // ponytail: leaks the entry's `Rc`, on a build `sigs` matched but whose
      // config moved the vtable out of reach; nothing registers then.
      return;
   };
   config.put(slot * size_of::<usize>(), ptr::from_ref(stack.ours));
   // SAFETY: from a view's render, with the live window and `&mut App`;
   // `register` moves the config in.
   unsafe { (stack.register)(config.as_mut_ptr(), window, app) };
}

/// Settles the menu the page inside Settings drew, see [`panes::settle_menu_of`].
pub fn settle_settings_menu(page: u64) {
   panes::settle_menu_of(page);
}

/// Closes the menu of the page leaving Settings.
pub fn drop_settings_menu() {
   panes::close_menu();
}

/// The menu open over a page outside the modal, which Escape closes, once the
/// pages were drawn. Runs only from a view's render.
pub fn take_panel_menu(window: *mut c_void, app: *mut c_void) -> Option<RawDiv> {
   let menu = panes::take_menu(true)?;
   register_dismiss("sunbird-panel-menu", window, app);
   Some(menu)
}

/// Locates mana's dismiss stack registration for [`register_dismiss`].
pub fn install_dismiss(ix: &crate::located::LazyIndex<'_>) {
   let found = crate::located::DISMISS_STACK.get(ix);
   let found = match found {
      Ok(found) => found,
      Err(err) => {
         log::warn!("desktop modal: {err}, Escape closes what modals are drawn over");
         return;
      },
   };
   let read = |offset: usize| {
      // SAFETY: `sigs` checked the vtable's size and align words are mapped.
      unsafe { ptr::with_exposed_provenance::<usize>(found.on_dismiss + offset).read_unaligned() }
   };
   let ours: &'static RcFnVtbl = Box::leak(Box::new(RcFnVtbl {
      drop_in_place: gpui::noop_drop as *const c_void,
      ..RcFnVtbl::sized(dismiss_modal as *const c_void, read(8), read(16))
   }));
   let Ok(build) = sret_wrap(found.build) else {
      log::warn!(
         "desktop modal: no memory for a dismiss stack thunk, Escape closes what modals are drawn \
          over"
      );
      return;
   };
   // SAFETY: the builder and registrar `sigs` found at User Settings' own
   // modal, with the signatures it calls them with.
   let stack = unsafe {
      DismissStack {
         build: std::mem::transmute::<usize, DismissBuildFn>(build),
         register: std::mem::transmute::<usize, DismissRegisterFn>(found.register),
         kind: found.kind,
         theirs: found.on_dismiss,
         ours,
      }
   };
   let _ = DISMISS_STACK.set(stack);
   log::info!("desktop modal: modals join mana's dismiss stack (kind {:#x})", found.kind);
}

/// GPUI dispatches a press front to back in the capture phase, then back to
/// front in the bubble phase, so the card (painted over the scrim) bubbles
/// first. A press the card saw is kept; any other press on the scrim closes.
///
/// Both press handlers are Rust ABI like the `Fn::call` slot they fill: on
/// Linux `extern "C"` would assume the caller widened `phase`, which Rust
/// callers do not.
unsafe fn scrim_press(
   _data: *const u8,
   _event: *const c_void,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   app: *mut u8,
) {
   let _ = std::panic::catch_unwind(|| {
      if phase == PHASE_CAPTURE {
         PRESS_IN_CARD.store(false, Ordering::Relaxed);
         return;
      }
      let Some(sym) = DISMISS_SYM.get() else {
         return;
      };
      // SAFETY: GPUI passes the live `&Hitbox`, `&Window` and `&mut App`.
      if phase != PHASE_BUBBLE || app.is_null() || !unsafe { (sym.is_hovered)(hitbox, window) } {
         return;
      }
      // The frame on screen can still hold the scrim of a modal that closed
      // since, and that one has nothing left to guard.
      if active_modal().active.is_none() {
         return;
      }
      // Like Discord's backdrop, swallow the press so the chat underneath never
      // sees it (`cx.stop_propagation()`).
      // SAFETY: `propagate_event` is a `bool` in `App`, located by `sigs`.
      unsafe { app.add(sym.propagate_event).write(0) };
      if !PRESS_IN_CARD.swap(false, Ordering::Relaxed) {
         close_active();
      }
   });
}

unsafe fn card_press(
   _data: *const u8,
   _event: *const c_void,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   _app: *mut u8,
) {
   let _ = std::panic::catch_unwind(|| {
      if phase == PHASE_BUBBLE
         && let Some(sym) = DISMISS_SYM.get()
         // SAFETY: GPUI passes the live `&Hitbox` and `&Window`.
         && unsafe { (sym.is_hovered)(hitbox, window) }
      {
         PRESS_IN_CARD.store(true, Ordering::Relaxed);
      }
   });
}

/// Whether a modal, a floating panel or a page inside Settings is drawn,
/// the only places page actions can be pressed.
fn pages_live() -> bool {
   active_modal().active.is_some()
      || crate::floating_panels::any()
      || crate::settings_pages::inside_id().is_some()
      || crate::user_panel::nodes::any()
      || crate::box_trees::any()
}

/// Set once the missing listener for selects has been logged, since pages
/// are built every frame.
static SELECT_UNPRESSABLE: AtomicBool = AtomicBool::new(false);

/// Runs the page action in `data` like a button press, see
/// [`MODAL_PRESS_VTBL`].
unsafe fn modal_press(
   data: *const u8,
   event: *const c_void,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   _app: *mut u8,
) {
   let _ = std::panic::catch_unwind(|| {
      if phase != PHASE_BUBBLE
         || !crate::double_click::primary_press(event)
         || !hovered(hitbox, window)
         || !pages_live()
      {
         return;
      }
      if let Some(ModalAction::PageButton(cb)) = lookup_modal_action((data as u64).wrapping_sub(1))
      {
         page_work(move || cb());
      }
   });
}

/// Ends a press on the element after its own listeners ran, so what lies
/// under it never sees the press.
unsafe fn swallow_press(
   _data: *const u8,
   _event: *const c_void,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   app: *mut u8,
) {
   let _ = std::panic::catch_unwind(|| {
      if phase != PHASE_BUBBLE || app.is_null() {
         return;
      }
      let Some(sym) = DISMISS_SYM.get() else {
         return;
      };
      // SAFETY: GPUI passes the live `&Hitbox`, `&Window` and `&mut App`, and
      // `propagate_event` is a `bool` in `App`, located by `sigs`.
      unsafe {
         if (sym.is_hovered)(hitbox, window) {
            app.add(sym.propagate_event).write(0);
         }
      }
   });
}

/// Keeps a press on `div` from reaching what is drawn under it. Children
/// bubble first, so their own listeners still run. Settings closes on a press
/// on its backdrop, which lies under anything drawn over it.
pub fn swallow_presses(div: &mut RawDiv) -> bool {
   on_mouse_down(div, &SWALLOW_PRESS_VTBL)
}

/// Pushes a zero-sized listener into `div`'s `Interactivity` mouse-down list,
/// which also makes GPUI give `div` a hitbox.
fn on_mouse_down(div: &mut RawDiv, vtbl: &'static RcFnVtbl) -> bool {
   listen_mouse_down(div, ptr::dangling_mut::<u8>(), vtbl)
}

/// Whether the pointer is over `hitbox`, for a mouse-down listener.
pub fn hovered(hitbox: *const c_void, window: *const c_void) -> bool {
   // SAFETY: GPUI passes listeners the live `&Hitbox` and `&Window`.
   DISMISS_SYM
      .get()
      .is_some_and(|sym| unsafe { (sym.is_hovered)(hitbox, window) })
}

/// Ends the mouse event `app` is dispatching (`cx.stop_propagation()`), so no
/// later listener sees it. False when `propagate_event` was not located.
///
/// # Safety
/// `app` is the live `&mut App` GPUI handed a mouse listener.
pub unsafe fn stop_propagation(app: *mut u8) -> bool {
   let Some(sym) = DISMISS_SYM.get() else {
      return false;
   };
   if app.is_null() {
      return false;
   }
   // SAFETY: `propagate_event` is a `bool` in `App`, located by `sigs`, and
   // `app` is live per this function's contract.
   unsafe { app.add(sym.propagate_event).write(0) };
   true
}

/// Whether [`listen_mouse_down`] can add listeners on this build.
pub fn can_listen() -> bool {
   DISMISS_SYM.get().is_some()
}

/// Whether [`interactivity`] can reach a div's `Interactivity` in this build.
#[cfg(all(target_os = "linux", x86_desktop))]
pub fn has_interactivity() -> bool {
   DISMISS_SYM.get().is_some()
}

/// `div`'s `Box<Interactivity>`, once the dismiss locators found where it is.
pub fn interactivity(div: &mut RawDiv) -> Option<*mut u8> {
   // SAFETY: a `RawDiv` is a live `Div`.
   unsafe { interactivity_at(div.as_mut_ptr().cast()) }
}

/// [`interactivity`] of the `Div` at `div`.
///
/// # Safety
///
/// `div` is a live `Div`.
pub unsafe fn interactivity_at(div: *mut u8) -> Option<*mut u8> {
   let sym = DISMISS_SYM.get()?;
   // SAFETY: the caller's `Div` holds its `Box<Interactivity>` at
   // `interactivity` (decoded by `sigs`).
   let boxed = unsafe {
      div.add(sym.interactivity)
         .cast::<*mut u8>()
         .read_unaligned()
   };
   (!boxed.is_null()).then_some(boxed)
}

/// Whether [`listen_mouse_down`] can work in this build.
pub fn listens() -> bool {
   DISMISS_SYM.get().is_some()
}

/// [`on_mouse_down`] with `data` as the listener's `self`. A zero-sized
/// `vtbl` keeps GPUI from reading or freeing `data`, so it may be any
/// non-null value.
pub fn listen_mouse_down(div: &mut RawDiv, data: *mut u8, vtbl: &'static RcFnVtbl) -> bool {
   // SAFETY: the live div owns this interactivity.
   interactivity(div).is_some_and(|at| unsafe { listen_mouse_down_at(at, data, vtbl) })
}

/// [`listen_mouse_down`] on a live `Div`'s boxed `Interactivity`.
///
/// # Safety
/// `interactivity` must belong to a live div on the UI thread.
pub unsafe fn listen_mouse_down_at(
   interactivity: *mut u8,
   data: *mut u8,
   vtbl: &'static RcFnVtbl,
) -> bool {
   let Some(sym) = DISMISS_SYM.get() else {
      return false;
   };
   // SAFETY: `interactivity` is the div's live `Interactivity`, and `push`
   // appends to its mouse-down listeners' `Vec<Box<dyn ..>>` the way Discord
   // does.
   unsafe {
      let listeners = interactivity.add(sym.mouse_down_listeners).cast::<c_void>();
      match sym.push {
         ListenerPusher::Call(push) => push(listeners, data, vtbl),
         ListenerPusher::Inline(pusher) => {
            let mut boxed = [data as usize, ptr::from_ref(vtbl) as usize];
            pusher.push(listeners, boxed.as_mut_ptr().cast());
         },
      }
   }
   true
}

/// Pushes a zero-sized mouse-move listener into `div`, which also gives it a
/// hitbox. False when its listeners cannot be reached.
pub fn listen_mouse_move(
   div: &mut RawDiv,
   moves: &phoenix_sigs::locate::scroll::MouseMove,
   vtbl: &'static RcFnVtbl,
) -> bool {
   listen_mouse_move_as(div, moves, ptr::dangling_mut::<u8>(), vtbl)
}

/// [`listen_mouse_move`] whose listener is handed `data`, which is never read
/// or freed and must not be null.
pub fn listen_mouse_move_as(
   div: &mut RawDiv,
   moves: &phoenix_sigs::locate::scroll::MouseMove,
   data: *mut u8,
   vtbl: &'static RcFnVtbl,
) -> bool {
   let Some(interactivity) = interactivity(div) else {
      return false;
   };
   // SAFETY: `listeners` is the offset of a `Vec` inside the div's live
   // `Interactivity` that `sigs` checked against the struct's size.
   let listeners = unsafe { interactivity.add(moves.listeners) };
   if !gpui::holds_listeners(listeners) {
      return false;
   }
   // SAFETY: a live `Vec` whose capacity and buffer were just checked; `push`
   // is Discord's own push for it, and a zero-sized `vtbl` keeps GPUI from
   // reading or freeing the data.
   unsafe {
      gpui::push_listener(
         moves.push,
         listeners.cast::<c_void>(),
         data,
         ptr::from_ref(vtbl),
      );
   }
   true
}

/// Pushes a zero-sized listener into `div`'s mouse-up list, called as a
/// mouse-down one is. False when its listeners cannot be reached.
pub fn listen_mouse_up(
   div: &mut RawDiv,
   moves: &phoenix_sigs::locate::scroll::MouseMove,
   vtbl: &'static RcFnVtbl,
) -> bool {
   /// An `Interactivity` has its lists for presses, releases, pressure and
   /// moves in a row.
   const LIST: usize = 3 * size_of::<usize>();
   let Some(downs) = DISMISS_SYM.get().map(|sym| sym.mouse_down_listeners) else {
      return false;
   };
   if moves.listeners != downs + 3 * LIST {
      return false;
   }
   let ups = phoenix_sigs::locate::scroll::MouseMove {
      listeners: downs + LIST,
      ..*moves
   };
   listen_mouse_move(div, &ups, vtbl)
}

/// Whether Discord's profile popout draws the open modal over itself.
pub fn over_profile() -> bool {
   MODAL_OPEN.load(Ordering::Acquire) && IN_PROFILE.load(Ordering::Acquire)
}

/// Whether the open modal is drawn over a dialog of Discord's, and nothing of
/// Discord's over it.
fn over_theirs() -> bool {
   MODAL_OPEN.load(Ordering::Acquire) && raised().is_some_and(crate::stacking::topmost)
}

/// Closes what is drawn over a window of Discord's, on Escape: Discord's own
/// handler would close that one first, which draws later. False when nothing
/// is.
pub fn escape_over_windows() -> bool {
   if over_profile() || over_theirs() {
      // A menu open in the modal goes first.
      if !crate::plugin_menu::close() && !crate::popout::close() && !panes::close_menu() {
         close_active();
      }
      return true;
   }
   crate::popout::close_over_profile()
      || (crate::stacking::top().is_some()
         && (crate::plugin_menu::close() || crate::popout::close()))
}

/// `Modal::on_close` invokes `Fn::call(&self, window, cx)` — 3 arguments, no
/// click event argument.
unsafe extern "C" fn modal_close_callback(
   _self_ptr: *const u64,
   _window: *mut c_void,
   _cx: *mut c_void,
) {
   let _ = std::panic::catch_unwind(close_active);
}

/// A modal `Switch`'s `on_change`, with the Rust ABI of the `Fn::call` slot
/// it fills, like `gpui::switch_callback`.
unsafe fn modal_switch_callback(
   self_ptr: *const u64,
   checked: u8,
   _window: *mut c_void,
   _app: *mut c_void,
) {
   if self_ptr.is_null() {
      return;
   }
   let _ = std::panic::catch_unwind(|| {
      // SAFETY: `self_ptr` points to `RcInner.action_id`.
      let id = unsafe { *self_ptr };
      if let Some(ModalAction::Switch(on_toggle)) = lookup_modal_action(id) {
         let on = checked != 0;
         page_work(move || on_toggle(on));
      }
   });
}

// The popout can live across many frames. Its handle belongs to the mounted
// picker, unlike an ordinary modal action which expires on redraw.
unsafe fn swatch_pick_callback(data: *const u64, rgb: u32, _window: *mut c_void, app: *mut c_void) {
   // SAFETY: GPUI passes the data of the Rc<u64> attached to this swatch.
   let id = unsafe { *data };
   let mut picks = PICKERS.lock().unwrap_or_else(PoisonError::into_inner);
   let Some((&(_, key), picker)) = picks.live.iter_mut().find(|(_, p)| p.action == id) else {
      return;
   };
   let color = rgb & 0xFF_FFFF;
   // SAFETY: the click lends the live App owning this state on the UI thread.
   let state = unsafe { field_ptr(app, &picker.entity) }.cast::<u8>();
   if state.addr() > 1 && color != picker.seen
      // SAFETY: the entity was found and the swatch is outside its picker update.
      && unsafe { gpui::hosted::show_color(state, color) }
   {
      picker.report(key, color);
   }
   drop(picks);
}

unsafe fn swatch_popout_callback(
   data: *const u64,
   _window: *mut c_void,
   _app: *mut c_void,
) -> gpui::RawAnyElement {
   // SAFETY: the popout closure carries the swatch's Rc<u64>.
   let id = unsafe { *data };
   PICKERS
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .live
      .values()
      .find(|p| p.action == id)
      .and_then(Picker::element)
      .or_else(|| gpui::raw_div().and_then(gpui::div_any))
      .expect("swatches require the installed GPUI symbols")
}

const fn swatch_open_callback(_: *const u64, _: u8, _: *mut c_void, _: *mut c_void) {}

/// A native `Select`'s `on_change(&self, &value, window, app)`, its value
/// the picked option's index.
unsafe fn modal_select_callback(
   self_ptr: *const u64,
   value: *const gpui::SharedString,
   _window: *mut c_void,
   _app: *mut c_void,
) {
   if self_ptr.is_null() || value.is_null() {
      return;
   }
   let _ = std::panic::catch_unwind(|| {
      // SAFETY: `self_ptr` points to `RcInner.action_id`, and `value` is the
      // `SharedString` Discord lends for this call.
      let (id, value) = unsafe { (*self_ptr, gpui::shared_str(value)) };
      let Some(ModalAction::Select(options)) = lookup_modal_action(id) else {
         log::warn!("desktop modal: select callback missed action {id} (value={value:?})");
         return;
      };
      let Some(pick) = value
         .as_deref()
         .and_then(|at| options.get(at.parse::<usize>().ok()?).cloned())
      else {
         log::warn!("desktop modal: select callback missed action {id} (value={value:?})");
         return;
      };
      page_work(move || pick());
   });
}

/// Mana `Button::on_click` invokes `Fn::call(&self, event, window, app)` — 4
/// arguments, giving us a live `*mut App` for reading native `FieldState`s.
unsafe extern "C" fn modal_button_callback(
   self_ptr: *const u64,
   _event: *const c_void,
   _window: *mut c_void,
   app: *mut c_void,
) {
   if self_ptr.is_null() {
      return;
   }
   let _ = std::panic::catch_unwind(|| {
      // A floating panel or a page inside Settings draws the same buttons
      // with no modal open, so a modal-only guard would drop their presses.
      if !pages_live() {
         return;
      }
      // SAFETY: `self_ptr` points to `RcInner.action_id`.
      let id = unsafe { *self_ptr };
      if let Some(action) = lookup_modal_action(id) {
         run_action(action, app);
      }
   });
}

/// Runs the open modal's main action for Enter, as its primary button would:
/// a field modal's submit, or a page's primary footer button. Pages holding a
/// multiline field keep Enter for new lines. Returns whether it ran.
#[cfg_attr(
   not(any(x86_desktop, target_os = "macos")),
   expect(dead_code, reason = "only the GPUI key dispatch hook presses Enter")
)]
pub fn submit_on_enter(app: *mut c_void) -> bool {
   let action = match active_modal().active.as_ref() {
      Some(ActiveModal::InstallUrl(inst)) if !matches!(inst.status, FieldStatus::Working(_)) => {
         ModalAction::SubmitInstallUrl
      },
      Some(ActiveModal::Page { id, spec }) if !spec.sections.iter().any(multiline) => {
         if let Some((key, _)) = secret_editor(spec) {
            ModalAction::Secret(*id, key.to_owned(), SecretAction::Save)
         } else {
            let footer = spec.sections.iter().find_map(|section| {
               match section {
                  ModalSection::Footer(buttons) => buttons.iter().find(|button| button.primary),
                  _ => None,
               }
            });
            if let Some(primary) = footer {
               ModalAction::PageButton(Arc::clone(&primary.on_press))
            } else {
               // A dialog that keeps its main action beside its field, as a
               // form does, still sends on Enter.
               let Some((key, on_event)) = spec.sections.iter().find_map(|section| {
                  match section {
                     ModalSection::Tree { root, on_event, .. } => {
                        Some((only_primary(root)?, Arc::clone(on_event)))
                     },
                     _ => None,
                  }
               }) else {
                  return false;
               };
               ModalAction::PageButton(Arc::new(move || on_event(PageEvent::Pressed(key))))
            }
         }
      },
      _ => return false,
   };
   let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run_action(action, app)));
   true
}

/// The key of the one enabled primary button under `root`, if it has exactly
/// one.
#[cfg_attr(
   not(any(x86_desktop, target_os = "macos")),
   expect(dead_code, reason = "only the GPUI key dispatch hook presses Enter")
)]
fn only_primary(root: &PageNode) -> Option<u32> {
   let mut found = None;
   let mut stack = vec![root];
   while let Some(node) = stack.pop() {
      if matches!(
         node.kind,
         PageKind::Button {
            style: ButtonStyle::Primary,
            disabled: false,
            ..
         }
      ) && found.replace(node.key).is_some()
      {
         return None;
      }
      stack.extend(&node.children);
   }
   found
}

/// Whether `section` holds a multiline field.
#[cfg_attr(
   not(any(x86_desktop, target_os = "macos")),
   expect(dead_code, reason = "only the GPUI key dispatch hook presses Enter")
)]
fn multiline(section: &ModalSection) -> bool {
   fn holds(node: &PageNode) -> bool {
      matches!(node.kind, PageKind::Input { multiline: true, .. })
         || node.children.iter().any(holds)
   }
   match section {
      ModalSection::Tree { root, .. } | ModalSection::Head { root, .. } => holds(root),
      ModalSection::Field { multiline, .. } => *multiline,
      _ => false,
   }
}

/// What a modal button or Enter does, with the live `app` for reading fields.
fn run_action(action: ModalAction, app: *mut c_void) {
   match action {
      ModalAction::Close => close_active(),
      ModalAction::Secret(page, key, action) => edit_secret(page, &key, action, app),
      ModalAction::PageButton(cb) => page_work(move || cb()),
      ModalAction::Switch(_)
      | ModalAction::Select(_)
      | ModalAction::Thumb(_)
      | ModalAction::Bar(_)
      | ModalAction::Over(..) => {},
      ModalAction::CopyCode => {
         if let Some(code) = read_field(app, FieldSlot::Code) {
            match phoenix_ui_desktop::copy(&code) {
               Ok(()) => phoenix_ui_desktop::toast("Copied plugin source"),
               Err(err) => phoenix_ui_desktop::toast(&format!("Copy failed: {err}")),
            }
         }
      },
      ModalAction::SaveCode(id, plugin) => {
         let Some(code) = read_field(app, FieldSlot::Code) else {
            set_editor_status(FieldStatus::Failed("Could not read text field".to_owned()));
            return;
         };
         save_code(id, &plugin, &code);
      },
      ModalAction::TogglePreview => toggle_preview(app),
      ModalAction::SubmitInstallUrl => {
         let (id, target) = match active_modal().active.as_ref() {
            Some(ActiveModal::InstallUrl(inst)) => (inst.id, inst.target.clone()),
            _ => return,
         };
         match target {
            FieldTarget::Install => {},
            FieldTarget::Prompt(prompt) => {
               let Some(raw) = read_field(app, FieldSlot::Prompt) else {
                  set_install_status(
                     id,
                     FieldStatus::Failed("Could not read the text field".to_owned()),
                  );
                  return;
               };
               let text = raw.trim().to_owned();
               if text.is_empty() {
                  return;
               }
               close_field(id);
               std::thread::spawn(move || (prompt.on_submit)(text));
               return;
            },
         }
         let Some(raw) = read_field(app, FieldSlot::Url) else {
            set_install_status(
               id,
               FieldStatus::Failed("Could not read URL field".to_owned()),
            );
            return;
         };
         let url = raw.trim().to_owned();
         if url.is_empty() {
            set_install_status(
               id,
               FieldStatus::Failed("Enter an https:// link to a plugin .js file".to_owned()),
            );
            return;
         }
         let download = Arc::new(());
         set_install_status(id, FieldStatus::Working(Arc::clone(&download)));
         std::thread::spawn(move || {
            let result = phoenix_runtime::install(&url);
            let error = result.as_ref().err().map(ToString::to_string);
            if active_modal().finish_install(&download, error) {
               refresh_overlays();
            }
            if let Ok(installed) = result {
               phoenix_ui_desktop::toast(&installed.to_string());
            }
         });
      },
   }
}

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

/// `Div::id`'s address, for hooks on the ids Discord gives its own divs.
pub static DIV_ID: AtomicUsize = AtomicUsize::new(0);

/// Opens a native GPUI modal for `phoenix.ui.openPage` and triggers a GPUI
/// redraw immediately.
pub fn open_page(spec: PageModalSpec) -> u64 {
   open_page_closing(spec, None)
}

type OnClose = Arc<dyn Fn() + Send + Sync>;

/// What runs when the user closes the page with this id (its Close button or
/// the scrim), but not when [`close_page`] closes it, and whether it also
/// runs when another page takes this one's place.
///
/// One entry for the page on screen and one for each page beneath it.
static ON_CLOSE: Mutex<Vec<(u64, OnClose, bool)>> = Mutex::new(Vec::new());

/// [`open_page`], running `on_close` on a worker thread when the user closes
/// it. A page this one replaces loses its `on_close`.
pub fn open_page_closing(spec: PageModalSpec, on_close: Option<OnClose>) -> u64 {
   open_page_with(spec, on_close, false, false)
}

/// [`open_page_closing`] for a dialog, which covers the page on screen
/// instead of replacing it: that page is back once this one closes, as
/// Discord's own dialogs stack.
pub fn open_page_over(spec: PageModalSpec, on_close: Option<OnClose>) -> u64 {
   open_page_with(spec, on_close, false, true)
}

/// [`open_page_closing`] for a page whose `on_close` frees what it holds,
/// which also runs when another page replaces it. A dialog over it only
/// covers it. The cleanup has to bear running after its own [`close_page`].
pub fn open_page_freeing(spec: PageModalSpec, on_close: OnClose) -> u64 {
   open_page_with(spec, Some(on_close), true, false)
}

fn open_page_with(
   spec: PageModalSpec,
   on_close: Option<OnClose>,
   on_replace: bool,
   over: bool,
) -> u64 {
   /// Held from the swap of the close slot to the page going on screen: a
   /// page opened between the two would free one that then ends up shown.
   static OPENING: Mutex<()> = Mutex::new(());
   resolve_pending_choice();
   let opening = OPENING.lock().unwrap_or_else(PoisonError::into_inner);
   let id = NEXT_PAGE_ID.fetch_add(1, Ordering::Relaxed);
   let covers = over && page_shown().is_some();
   let mut closers = ON_CLOSE.lock().unwrap_or_else(PoisonError::into_inner);
   let replaced = if covers {
      Vec::new()
   } else {
      std::mem::take(&mut *closers)
   };
   closers.extend(on_close.map(|run| (id, run, on_replace)));
   drop(closers);
   let page = ActiveModal::Page { id, spec };
   if covers {
      clear_modal_selects();
      active_modal().open_over(page, Instant::now());
      refresh_overlays();
   } else {
      active_modal().beneath.clear();
      set_active(page);
   }
   drop(opening);
   // Off this thread, like a close, since the caller can be a plugin holding
   // the engine the cleanup takes.
   for (_, run, on_replace) in replaced {
      if on_replace {
         page_work(move || run());
      }
   }
   id
}

/// Takes page `id`'s `on_close`, if it still has one.
fn take_on_close(id: u64) -> Option<OnClose> {
   let mut slot = ON_CLOSE.lock().unwrap_or_else(PoisonError::into_inner);
   let at = slot.iter().position(|(page, ..)| *page == id)?;
   Some(slot.remove(at).1)
}

/// Whether [`install`] hooked `Workspace::render_overlays`, which draws every
/// GPUI modal.
pub fn hooked() -> bool {
   ORIG_OVERLAY_RENDER.get().is_some()
}

/// Whether pages can read GPUI entities, which a slider's state is.
pub fn has_entities() -> bool {
   FIELD_SYM.get().is_some()
}

/// Set once `Workspace::render_overlays` runs: Discord's window is drawing.
static WINDOW_SEEN: AtomicBool = AtomicBool::new(false);
/// Set once a modal was built into a frame.
static MODAL_RENDERED: AtomicBool = AtomicBool::new(false);

pub fn window_seen() -> bool {
   WINDOW_SEEN.load(Ordering::Acquire)
}

pub fn rendered() -> bool {
   MODAL_RENDERED.load(Ordering::Acquire)
}

fn set_active(modal: ActiveModal) {
   clear_modal_selects();
   let mut guard = active_modal();
   guard.open(modal, Instant::now());
   drop(guard);
   refresh_overlays();
}

/// Opens a native choose or sheet dialog and returns what it will answer.
/// A `showSheet` body is a [`ModalSection::Code`]; a `choose` message is
/// [`ModalSection::Text`]. Without resolved GPUI modal symbols the dialog
/// cannot be drawn, so it answers -1 immediately.
pub fn open_choice(
   title: String,
   body: Option<ModalSection>,
   options: Vec<ChoiceOption>,
) -> Arc<Choice> {
   if ORIG_OVERLAY_RENDER.get().is_none() {
      let choice = Arc::new(Choice::new());
      choice.pick(-1);
      return choice;
   }
   resolve_pending_choice();
   let under = match active_modal().active.as_ref() {
      Some(ActiveModal::Page { id, spec }) => Some((*id, spec.clone())),
      Some(
         ActiveModal::Choice { under, .. }
         | ActiveModal::InstallUrl(InstallUrlModal { under, .. })
         | ActiveModal::CodeEditor(CodeEditorModal { under, .. }),
      ) => under.clone(),
      _ => None,
   };
   let (choice, modal) = choice_modal(title, body, options, under);
   set_active(modal);
   choice
}

/// [`ask`], unless another dialog is open: that one keeps its place, and this
/// gives `None`.
pub fn ask_when_idle(
   title: String,
   body: Option<ModalSection>,
   options: Vec<ChoiceOption>,
   timeout: Duration,
) -> Option<i32> {
   if ORIG_OVERLAY_RENDER.get().is_none() {
      return Some(-1);
   }
   let (choice, modal) = choice_modal(title, body, options, None);
   let mut guard = active_modal();
   if guard.0.is_visible() {
      return None;
   }
   clear_modal_selects();
   guard.open(modal, Instant::now());
   drop(guard);
   refresh_overlays();
   Some(wait_for_choice(&choice, timeout))
}

/// A choose dialog over `under`, and what it will answer.
fn choice_modal(
   title: String,
   body: Option<ModalSection>,
   options: Vec<ChoiceOption>,
   under: Option<(u64, PageModalSpec)>,
) -> (Arc<Choice>, ActiveModal) {
   let choice = Arc::new(Choice::new());
   let mut sections = Vec::with_capacity(2);
   if let Some(body) = body {
      sections.push(body);
   }
   if !options.is_empty() {
      let buttons = options
         .into_iter()
         .enumerate()
         .map(|(index, option)| {
            let picked = Arc::clone(&choice);
            ModalButton {
               label:    option.label,
               icon:     None,
               size:     None,
               danger:   option.danger,
               primary:  false,
               look: None,
               on_press: Arc::new(move || {
                  finish_choice(&picked, i32::try_from(index).unwrap_or(-1));
               }),
            }
         })
         .collect();
      sections.push(ModalSection::Buttons {
         title: None,
         buttons,
      });
   }
   let modal = ActiveModal::Choice {
      spec: PageModalSpec {
         title,
         sections,
         frames: Vec::new(),
      },
      choice: Arc::clone(&choice),
      under,
   };
   (choice, modal)
}

/// Opens a choose dialog and waits up to `timeout` for the picked index, -1
/// when it is dismissed or left open.
pub fn ask(
   title: String,
   body: Option<ModalSection>,
   options: Vec<ChoiceOption>,
   timeout: Duration,
) -> i32 {
   wait_for_choice(&open_choice(title, body, options), timeout)
}

pub fn wait_for_choice(choice: &Arc<Choice>, timeout: Duration) -> i32 {
   choice.wait(timeout).unwrap_or_else(|| {
      dismiss_choice(choice);
      -1
   })
}

/// Closes `choice`'s dialog if it is still the one on screen.
pub fn dismiss_choice(choice: &Arc<Choice>) {
   finish_choice(choice, -1);
}

/// Answers `choice` with `index` and closes its dialog, leaving any dialog
/// that already replaced it open.
fn finish_choice(choice: &Arc<Choice>, index: i32) {
   let mut guard = active_modal();
   let current = matches!(guard.active.as_ref(), Some(ActiveModal::Choice { choice: active, .. }) if Arc::ptr_eq(active, choice));
   choice.pick(index);
   if current {
      guard.close(Instant::now());
   }
   drop(guard);
   if current {
      refresh_overlays();
   }
}

/// Answers any open choose dialog with -1 before it is replaced.
fn resolve_pending_choice() {
   let guard = active_modal();
   if let Some(ActiveModal::Choice { choice, .. }) = guard.active.as_ref() {
      choice.pick(-1);
   }
}

/// The page a closing modal leaves on screen.
fn uncover(closing: &ActiveModal) -> Option<ActiveModal> {
   match closing {
      ActiveModal::Choice {
         under: Some((id, spec)),
         ..
      }
      | ActiveModal::InstallUrl(InstallUrlModal {
         under: Some((id, spec)),
         ..
      })
      | ActiveModal::CodeEditor(CodeEditorModal {
         under: Some((id, spec)),
         ..
      }) => {
         Some(ActiveModal::Page {
            id:   *id,
            spec: spec.clone(),
         })
      },
      _ => None,
   }
}

/// GPUI reports the body's new scroll range one frame after its content changes.
static BODY_CHANGED: AtomicBool = AtomicBool::new(false);

/// Swaps the sections of page `id`, on screen or under a dialog.
/// False when that page is gone.
pub fn replace_page(id: u64, mut spec: PageModalSpec) -> bool {
   let mut guard = active_modal();
   let state = &mut *guard;
   let shown = match state.active.as_mut() {
      Some(
         ActiveModal::Page { id: cur, spec }
         | ActiveModal::Choice {
            under: Some((cur, spec)),
            ..
         }
         | ActiveModal::InstallUrl(InstallUrlModal {
            under: Some((cur, spec)),
            ..
         })
         | ActiveModal::CodeEditor(CodeEditorModal {
            under: Some((cur, spec)),
            ..
         }),
      ) if *cur == id => Some(spec),
      _ => None,
   };
   let covered = state
      .beneath
      .iter_mut()
      .find_map(|(page, spec)| (*page == id).then_some(spec));
   let Some(slot) = shown.or(covered) else {
      return false;
   };
   // Keep a draft through a switch press or an async settings redefinition.
   if let Some((key, pending)) = secret_editor(slot) {
      for section in &mut spec.sections {
         if let ModalSection::Secret { field, editor, .. } = section
            && field.key == key
         {
            *editor = Some(Arc::clone(pending));
            break;
         }
      }
   }
   *slot = spec;
   BODY_CHANGED.store(true, Ordering::Release);
   drop(guard);
   refresh_overlays();
   true
}

#[cfg(windows)]
static VISIBLE_PAGE: AtomicU64 = AtomicU64::new(0);

#[cfg(windows)]
pub fn page_open(id: u64) -> bool {
   VISIBLE_PAGE.load(Ordering::Acquire) == id
}

/// Closes page `id`, on screen or under a dialog, and says whether it was
/// there to close, so a caller frees its boxes only when it was.
pub fn close_page(id: u64) -> bool {
   let mut guard = active_modal();
   ON_CLOSE
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .retain(|(page, _, on_replace)| *page != id || *on_replace);
   if guard.drop_beneath(id) {
      return true;
   }
   if let Some(
      ActiveModal::Choice { under, .. }
      | ActiveModal::InstallUrl(InstallUrlModal { under, .. })
      | ActiveModal::CodeEditor(CodeEditorModal { under, .. }),
   ) = guard.active.as_mut()
      && under.as_ref().is_some_and(|(page, _)| *page == id)
   {
      // Out from under the dialog, so answering that one uncovers nothing.
      *under = None;
      return true;
   }
   if matches!(&guard.active, Some(ActiveModal::Page { id: cur, .. }) if *cur == id)
      && guard.close(Instant::now())
   {
      drop(guard);
      refresh_overlays();
      return true;
   }
   false
}

/// Opens a native GPUI multiline code editor modal for `plugin`.
pub fn open_code_editor(plugin: String, initial_source: String) {
   resolve_pending_choice();
   let under = page_shown();
   set_active(ActiveModal::CodeEditor(CodeEditorModal {
      id: NEXT_PAGE_ID.fetch_add(1, Ordering::Relaxed),
      plugin,
      pending_init: Some(initial_source),
      status: FieldStatus::Idle,
      excerpt: None,
      preview: None,
      under,
   }));
}

/// Opens a native GPUI single-line URL installer modal.
pub fn open_install_url() {
   resolve_pending_choice();
   set_active(ActiveModal::InstallUrl(InstallUrlModal {
      id:           NEXT_PAGE_ID.fetch_add(1, Ordering::Relaxed),
      target:       FieldTarget::Install,
      pending_init: Some(String::new()),
      status:       FieldStatus::Idle,
      under:        None,
   }));
}

/// The page on screen, which a field opened over it returns to.
fn page_shown() -> Option<(u64, PageModalSpec)> {
   match active_modal().active.as_ref() {
      Some(ActiveModal::Page { id, spec }) => Some((*id, spec.clone())),
      _ => None,
   }
}

/// Opens the one-line field for `prompt`, which gets the text when it is
/// submitted.
pub fn open_prompt(prompt: Prompt) {
   resolve_pending_choice();
   set_active(ActiveModal::InstallUrl(InstallUrlModal {
      id:           NEXT_PAGE_ID.fetch_add(1, Ordering::Relaxed),
      target:       FieldTarget::Prompt(prompt),
      pending_init: Some(String::new()),
      status:       FieldStatus::Idle,
      under:        None,
   }));
}

#[derive(Clone, Copy)]
enum SecretAction {
   Edit,
   Save,
   Cancel,
   Clear,
}

fn secret_editor(spec: &PageModalSpec) -> Option<(&str, &Arc<AtomicBool>)> {
   spec.sections.iter().find_map(|section| {
      match section {
         ModalSection::Secret {
            field,
            editor: Some(pending),
            ..
         } => Some((field.key.as_str(), pending)),
         _ => None,
      }
   })
}

fn edit_secret(page: u64, key: &str, action: SecretAction, app: *mut c_void) {
   let mut guard = active_modal();
   let Some(ActiveModal::Page { id, spec }) = guard.active.as_mut() else {
      return;
   };
   if *id != page {
      return;
   }
   let Some((field, editor)) = spec.sections.iter().find_map(|section| {
      match section {
         ModalSection::Secret { field, editor, .. } if field.key == key => {
            Some((field.clone(), editor))
         },
         _ => None,
      }
   }) else {
      return;
   };
   let value = match action {
      SecretAction::Edit | SecretAction::Cancel => None,
      SecretAction::Clear => Some(String::new()),
      SecretAction::Save => {
         if editor
            .as_ref()
            .is_none_or(|pending| pending.load(Ordering::Acquire))
         {
            return;
         }
         drop(guard);
         let Some(text) = read_field(app, FieldSlot::Secret) else {
            phoenix_ui_desktop::toast("Could not read the text field");
            return;
         };
         guard = active_modal();
         Some(text.trim().to_owned())
      },
   };
   // Only one row can use the private field entity at a time.
   if let Some(ActiveModal::Page { id, spec }) = guard.active.as_mut()
      && *id == page
   {
      let mut next = matches!(action, SecretAction::Edit).then(|| Arc::new(AtomicBool::new(true)));
      for section in &mut spec.sections {
         if let ModalSection::Secret { field, editor, .. } = section {
            *editor = if field.key == key { next.take() } else { None };
         }
      }
   }
   BODY_CHANGED.store(true, Ordering::Release);
   drop(guard);
   if let Some(value) = value {
      page_work(move || {
         phoenix_runtime::set_setting(
            &field.plugin,
            &field.key,
            phoenix_runtime::Chosen::Text(value),
         );
         (field.then)();
      });
   }
   refresh_overlays();
}

fn close_active() {
   resolve_pending_choice();
   let mut guard = active_modal();
   let on_close = match guard.active.as_ref() {
      Some(ActiveModal::Page { id, .. }) => take_on_close(*id),
      _ => None,
   };
   let changed = guard.close(Instant::now());
   drop(guard);
   if let Some(on_close) = on_close {
      dismiss_page(move || on_close());
   }
   clear_modal_selects();
   if changed {
      refresh_overlays();
   }
}

/// Closes field dialog `id` once its work is done. A plugin it started can
/// have opened a dialog of its own by then, which stays.
fn close_field(id: u64) {
   let changed = active_modal().close_field(id, Instant::now());
   if changed {
      clear_modal_selects();
      refresh_overlays();
   }
}

fn set_editor_status(status: FieldStatus) {
   set_editor_failure(status, None);
}

fn set_editor_failure(status: FieldStatus, excerpt: Option<Excerpt>) {
   let mut guard = active_modal();
   if let Some(ActiveModal::CodeEditor(ed)) = guard.active.as_mut() {
      ed.status = status;
      ed.excerpt = excerpt;
   }
   drop(guard);
   refresh_overlays();
}

/// Shows the code being edited read-only in color, or goes back to editing
/// it. The field keeps its text in between.
fn toggle_preview(app: *mut c_void) {
   let previewing = matches!(
      active_modal().active.as_ref(),
      Some(ActiveModal::CodeEditor(ed)) if ed.preview.is_some()
   );
   let preview = if previewing {
      None
   } else {
      let Some(code) = read_field(app, FieldSlot::Code) else {
         set_editor_status(FieldStatus::Failed("Could not read text field".to_owned()));
         return;
      };
      Some(Arc::new(CodeLines::of(&code)))
   };
   let mut guard = active_modal();
   if let Some(ActiveModal::CodeEditor(ed)) = guard.active.as_mut() {
      ed.preview = preview;
   }
   drop(guard);
   refresh_overlays();
}

/// Parses `code` before it replaces `plugin`'s, so a typo shows where it is
/// without reloading anything, then saves and reloads it.
fn save_code(id: u64, plugin: &str, code: &str) {
   let saved = phoenix_runtime::installer::check(plugin, code)
      .and_then(|()| phoenix_runtime::save_source(plugin, code.to_owned()));
   let err = match saved {
      Ok(()) => {
         close_field(id);
         phoenix_ui_desktop::toast(&format!("Saved & reloaded {plugin}"));
         return;
      },
      Err(err) => err,
   };
   let (message, excerpt) = match err {
      phoenix_runtime::Error::PluginSyntax { error, .. } => {
         (format!("Not saved: {error}"), Excerpt::of(code, error.at))
      },
      phoenix_runtime::Error::PluginStart { error, .. } => {
         (
            format!("Not saved, it failed to start: {error}"),
            Excerpt::of(code, error.at),
         )
      },
      other => (format!("Save failed: {other}"), None),
   };
   set_editor_failure(FieldStatus::Failed(message), excerpt);
}

fn set_install_status(id: u64, status: FieldStatus) {
   let mut guard = active_modal();
   if let Some(ActiveModal::InstallUrl(inst)) = guard.active.as_mut()
      && inst.id == id
   {
      inst.status = status;
   }
   drop(guard);
   refresh_overlays();
}

pub fn refresh_overlays() {
   #[cfg(any(x86_desktop, target_os = "macos"))]
   crate::redraw::invalidate_or_fallback(&[crate::redraw::Target::Overlays]);
   #[cfg(not(any(x86_desktop, target_os = "macos")))]
   force_redraw();
}

/// Forces every visible GPUI window in this process to re-render, from any
/// thread.
pub fn force_redraw() {
   Os::force_redraw(FORCE_UPDATE.get().copied());
}

/// Locates the message GPUI's window procedure redraws for and the field it
/// checks that message's `wParam` against, which [`force_redraw`] posts.
#[cfg(windows)]
pub fn install_redraw(ix: &crate::located::LazyIndex<'_>) {
   match crate::located::get("gpui::force_update", || {
      phoenix_sigs::locate::gpui::force_update(ix)
   }) {
      Ok(found) => {
         let _ = FORCE_UPDATE.set(found);
         log::info!(
            "desktop redraw: message {:#x}, window validation +{:#x}",
            found.message,
            found.validation
         );
      },
      Err(err) => log::warn!("desktop redraw: {err}, forced redraws do nothing"),
   }
}

// ---------------------------------------------------------------------------
// Installation (`DllMain` / `crate::prepare`)
// ---------------------------------------------------------------------------

fn set_dismiss(found: &Dismiss, interactivity: usize) {
   // SAFETY: resolved and shape-checked against Discord by `sigs`.
   let _ = DISMISS_SYM.set(unsafe {
      DismissSymbols {
         push: match found.listener_push {
            ListenerPush::Call(push) => {
               ListenerPusher::Call(std::mem::transmute::<usize, ListenerPushFn>(push))
            },
            ListenerPush::Grow(grow) => {
               ListenerPusher::Inline(gpui::VecPusher::new(VecPush::Inline {
                  grow,
                  size: size_of::<[usize; 2]>(),
               }))
            },
         },
         is_hovered: std::mem::transmute::<usize, IsHoveredFn>(found.hitbox_is_hovered),
         interactivity,
         mouse_down_listeners: found.mouse_down_listeners,
         propagate_event: found.propagate_event,
      }
   });
}

/// Fallback on macOS if native modal resolution fails: still resolve
/// `mouse_down` so `rowDoubleTap` keeps working.
#[cfg(arm64_desktop)]
fn install_mouse_down_fallback(ix: &LazyIndex<'_>, div: &DivLayout) {
   match crate::located::get("modal::dismiss", || modal::dismiss(ix, div)) {
      Ok(found) => {
         set_dismiss(&found, div.interactivity);
         log::info!("desktop mouse_down: resolved {found:x?}");
      },
      Err(err) => log::warn!("desktop mouse_down: {err}, rowDoubleTap disabled"),
   }
}

/// Locates Discord's native `Modal`, `Div::id`, `TextInput`/`TextArea`, and
/// window root render, then hooks `WindowRoot::render`.
#[expect(clippy::too_many_lines, reason = "one symbol table per located group")]
pub fn install(image: &Image<'static>, ix: &LazyIndex<'_>) {
   let (Some(_), Some(gpui_layout)) = (gpui::div_into_any_addr(), gpui::layout()) else {
      log::warn!("desktop modal: GPUI builders unavailable, skipping");
      return;
   };
   if !gpui::supports_push_any() {
      log::warn!("desktop modal: Div::child(AnyElement) unavailable, skipping");
      return;
   }
   let located = crate::located::MODAL.get(ix);
   let found = match located {
      Ok(m) => m,
      Err(err) => {
         log::warn!("desktop modal: {err}, native modals disabled");
         #[cfg(arm64_desktop)]
         install_mouse_down_fallback(ix, &gpui_layout.div);
         return;
      },
   };
   set_dismiss(&found.dismiss, gpui_layout.div.interactivity);

   let modal_sym = match (|| -> Result<ModalSymbols, &'static str> {
      let modal_new = sret_wrap(found.modal_new)?;
      let modal_into_any = sret_wrap(found.modal_into_any)?;
      let modal_child_div = sret_wrap(found.modal_child_div)?;
      let modal_footer_button = sret_wrap(found.modal_footer_button)?;
      DIV_ID.store(found.div_id, Ordering::Release);
      let div_id = sret_wrap(found.div_id)?;
      // SAFETY: resolved and layout-verified against Discord.
      Ok(unsafe {
         ModalSymbols {
            vec_push_any:        gpui::VecPusher::new(found.vec_push_any),
            modal_new:           std::mem::transmute::<usize, ModalNewFn>(modal_new),
            modal_into_any:      std::mem::transmute::<usize, ModalIntoAnyFn>(modal_into_any),
            modal_child_div:     std::mem::transmute::<usize, ModalChildDivFn>(modal_child_div),
            modal_footer_button: std::mem::transmute::<usize, ModalFooterBtnFn>(
               modal_footer_button,
            ),
            div_id:              std::mem::transmute::<usize, DivIdFn>(div_id),
            layout:              found.layout,
         }
      })
   })() {
      Ok(sym) => sym,
      Err(err) => {
         log::warn!("desktop modal: {err}, native modals disabled");
         return;
      },
   };
   let _ = MODAL_SYM.set(modal_sym);

   match crate::located::TEXT_FIELDS.get(ix) {
      Ok(tf) => {
         let wrapped = (|| -> Result<TextFieldSymbols, &'static str> {
            let cx_new_single = sret_wrap(tf.cx_new_single)?;
            let cx_new_multiline = sret_wrap(tf.cx_new_multiline)?;
            let text_get = sret_wrap(tf.text_get)?;
            let entity_downgrade = sret_wrap(tf.entity_downgrade)?;
            let text_input_new = sret_wrap(tf.text_input_new)?;
            let text_input_into_any = sret_wrap(tf.text_input_into_any)?;
            let text_area_new = sret_wrap(tf.text_area_new)?;
            let text_area_into_any = sret_wrap(tf.text_area_into_any)?;
            // SAFETY: resolved and cross-checked against Discord.
            Ok(unsafe {
               TextFieldSymbols {
                  cx_new_single:       std::mem::transmute::<usize, CxNewFieldFn>(cx_new_single),
                  cx_new_multiline:    std::mem::transmute::<usize, CxNewFieldFn>(cx_new_multiline),
                  entity_map_get:      std::mem::transmute::<usize, EntityMapGetFn>(
                     tf.entity_map_get,
                  ),
                  text_get:            std::mem::transmute::<usize, TextGetFn>(text_get),
                  arc_drop_slow:       std::mem::transmute::<usize, ArcDropSlowFn>(
                     tf.arc_drop_slow,
                  ),
                  set_value:           match tf.set_value_arg {
                     ValueArg::Borrowed => {
                        SetValue::Borrowed(std::mem::transmute::<usize, SetValueFn>(tf.set_value))
                     },
                     ValueArg::Windowless => {
                        SetValue::Windowless(std::mem::transmute::<usize, SetValueWindowlessFn>(
                           tf.set_value,
                        ))
                     },
                     ValueArg::Promoted => {
                        SetValue::Promoted(std::mem::transmute::<usize, SetValuePromotedFn>(
                           tf.set_value,
                        ))
                     },
                  },
                  update_entity_dyn:   std::mem::transmute::<usize, UpdateEntityDynFn>(
                     tf.update_entity_dyn,
                  ),
                  entity_downgrade:    std::mem::transmute::<usize, EntityDowngradeFn>(
                     entity_downgrade,
                  ),
                  weak_drop:           std::mem::transmute::<usize, WeakDropFn>(tf.weak_drop),
                  text_input_new:      std::mem::transmute::<usize, TextInputNewFn>(text_input_new),
                  text_input_into_any: std::mem::transmute::<usize, TextInputIntoAnyFn>(
                     text_input_into_any,
                  ),
                  text_area_new:       std::mem::transmute::<usize, TextAreaNewFn>(text_area_new),
                  text_area_into_any:  std::mem::transmute::<usize, TextAreaIntoAnyFn>(
                     text_area_into_any,
                  ),
                  layout:              tf.layout,
               }
            })
         })();
         match wrapped {
            Ok(sym) => {
               let _ = FIELD_SYM.set(sym);
               log::info!(
                  "desktop modal: resolved native TextInput/TextArea (single={:#x}, multi={:#x}) \
                   {:x?}",
                  tf.cx_new_single,
                  tf.cx_new_multiline,
                  tf.layout,
               );
            },
            Err(err) => {
               log::warn!("desktop modal: native TextInput/TextArea thunk failed: {err}");
            },
         }
      },
      Err(err) => {
         log::warn!("desktop modal: native TextInput/TextArea unavailable: {err}");
      },
   }

   let args = found.overlay_args;
   // arm64's return slot thunks carry seven arguments after the slot.
   if !crate::X86_CODE && args > 8 {
      log::warn!("desktop modal: Workspace::render_overlays takes {args} arguments, skipping");
      return;
   }
   OVERLAY_ARGS.store(args, Ordering::Release);
   if let OverlayHook::Scoped(scope) = found.overlay_hook {
      let _ = OVERLAY_SCOPE.set(scope);
   }
   let detour = overlay_render_detour as *const () as usize;
   let what = "desktop modal: overlay render hook failed";
   // SAFETY: before Discord starts, the detour forwards the located render's
   // arguments including its return slot. Only x86 redirects a single call.
   let original: Option<OverlayRenderFn> = unsafe {
      match found.overlay_hook {
         OverlayHook::Call(site) => crate::hook_call(image, site, detour, what),
         OverlayHook::Entry | OverlayHook::Scoped(_) => {
            crate::hook_sret(image, found.overlay_render, detour, what)
         },
      }
   };
   let Some(orig) = original else { return };
   let _ = ORIG_OVERLAY_RENDER.set(orig);
   install_settings_layer(image, ix);
   install_profile_layer(image, ix);
   install_transitions(ix);
   crate::notices::enable(ANIMATION_FRAME.get().is_some());
   log::info!(
      "desktop modal: hooked Workspace::render_overlays @ {:#x} (push={:x?}) {:x?}",
      found.overlay_render,
      found.vec_push_any,
      found.layout,
   );
}

/// Hooks the Settings layer's render, so modals opened over Settings draw
/// above it.
fn install_settings_layer(image: &Image<'static>, ix: &LazyIndex<'_>) {
   let located = crate::located::get("settings::settings_layer", || settings::settings_layer(ix));
   let func = match located {
      Ok(func) => func,
      Err(err) => {
         log::warn!("desktop modal: {err}, modals stay under Settings");
         return;
      },
   };
   // SAFETY: from `prepare`, before Discord's threads run; the detour has the
   // Settings layer render's sret signature.
   if let Some(orig) = unsafe {
      crate::hook_sret::<SettingsLayerFn>(
         image,
         func,
         settings_layer_detour as *const () as usize,
         "desktop modal: Settings layer hook failed",
      )
   } {
      let _ = ORIG_SETTINGS_LAYER.set(orig);
      log::info!("desktop modal: hooked Settings layer @ {func:#x}");
   }
}

/// Hooks the profile popout's render, so modals opened from a profile popout
/// (its plugin buttons) draw above it instead of under it.
fn install_profile_layer(image: &Image<'static>, ix: &LazyIndex<'_>) {
   let located = crate::located::get("modal::profile_layer", || {
      phoenix_sigs::locate::modal::profile_layer(ix)
   });
   let func = match located {
      Ok(func) => func,
      Err(err) => {
         log::warn!("desktop modal: {err}, modals stay under the profile popout");
         return;
      },
   };
   // SAFETY: from `prepare`, before Discord's threads run; the detour has the
   // popout render's sret signature with its three arguments.
   if let Some(orig) = unsafe {
      crate::hook_sret::<ProfileLayerFn>(
         image,
         func,
         profile_layer_detour as *const () as usize,
         "desktop modal: profile popout hook failed",
      )
   } {
      let _ = ORIG_PROFILE_LAYER.set(orig);
      log::info!("desktop modal: hooked the profile popout render @ {func:#x}");
   }
}

fn install_transitions(ix: &LazyIndex<'_>) {
   let anim = crate::located::ANIMATION_FRAME.get(ix);
   match anim {
      Ok(addr) => {
         // SAFETY: resolved GPUI `animation_frame(window, app)` with C/Rust ABI.
         let _ = ANIMATION_FRAME.set(unsafe {
            std::mem::transmute::<usize, AnimationFrameFn>(addr)
         });
         log::info!("desktop modal: resolved animation_frame @ {addr:#x}");
      },
      Err(err) => log::info!("desktop modal: animation_frame unavailable ({err}), using timer"),
   }

   if !crate::X86_CODE {
      match crate::located::SCALE_FADE.get(ix) {
         Ok(sf) => {
            match sret_wrap(sf.into_any) {
               Ok(into_any) => {
                  // SAFETY: resolved `ScaleFade::into_any_element` and layout
                  // verified against Discord's binary by `sigs`.
                  let _ = SCALE_FADE.set(unsafe {
                     ScaleFadeSymbols {
                        into_any:   std::mem::transmute::<usize, ScaleFadeIntoAnyFn>(into_any),
                        caller_loc: sf
                           .caller_loc
                           .map_or(std::ptr::null(), |loc| loc as *const c_void),
                        layout:     sf.layout,
                     }
                  });
                  log::info!(
                     "desktop modal: resolved ScaleFade @ {:#x} {:x?}",
                     sf.into_any,
                     sf.layout,
                  );
               },
               Err(err) => log::warn!("desktop modal: ScaleFade thunk failed: {err}"),
            }
         },
         Err(err) => log::info!("desktop modal: ScaleFade unavailable ({err}), fading opacity"),
      }
   }
}

// ---------------------------------------------------------------------------
// Native FieldState Helpers (GPUI Main Thread Only)
// ---------------------------------------------------------------------------

/// Lazily initializes a single-line or multi-line `Entity<FieldState>` on the
/// GPUI main thread and writes its static placeholder, on reuse as well.
unsafe fn ensure_field_entity(
   app: *mut c_void,
   window: *mut c_void,
   which: FieldSlot,
   placeholder: &'static str,
) -> Option<RawEntity> {
   let multiline = which == FieldSlot::Code;
   let mut guard = FIELD_ENTITIES
      .lock()
      .unwrap_or_else(PoisonError::into_inner);
   let slot = guard.slot(which);
   if let Some(ent) = *slot {
      drop(guard);
      // A reused field keeps the hint it was made with, and the same slot can
      // be asked for with another one.
      // SAFETY: as this function's; `ent` came from this `app`.
      unsafe { write_placeholder(app, &ent, placeholder) };
      return Some(ent);
   }
   // SAFETY: as this function's.
   let ent = unsafe { new_field_entity(app, window, multiline, placeholder) }?;
   *slot = Some(ent);
   drop(guard);
   Some(ent)
}

/// The live `FieldState` behind `entity`, or null.
unsafe fn field_ptr(app: *mut c_void, entity: &RawEntity) -> *mut c_void {
   let Some(tf) = FIELD_SYM.get() else {
      return ptr::null_mut();
   };
   if app.is_null() {
      return ptr::null_mut();
   }
   // SAFETY: `app` is live and the entity id came from it.
   unsafe {
      (tf.entity_map_get)(
         app.cast::<u8>()
            .add(tf.layout.app_entities)
            .cast::<c_void>(),
         entity.id_lo,
         entity.id_hi,
      )
   }
}

/// Whether the field still has a pending value waiting to be displayed.
unsafe fn field_has_pending(tf: &TextFieldSymbols, field: *mut c_void) -> bool {
   if field.is_null() || field as usize == 1 {
      return false;
   }
   // SAFETY: `field` is a live `FieldState` and `pending_value` is in bounds;
   // its tag byte at offset 0 is initialized, with `0xff` for `None`.
   let tag = unsafe {
      field
         .cast::<u8>()
         .add(tf.layout.pending_value)
         .read_unaligned()
   };
   tag != 0xff
}

/// What [`set_value_trampoline`] sets the leased field to.
#[repr(C)]
struct SetValueEnv {
   entity: *const RawEntity,
   value:  *const RawString,
   window: *mut c_void,
   tf:     *const TextFieldSymbols,
}

static SET_VALUE_VTBL: RcFnVtbl = RcFnVtbl::sized(
   set_value_trampoline as *const c_void,
   size_of::<SetValueEnv>(),
   align_of::<SetValueEnv>(),
);

/// The update closure `update_entity_dyn` calls with the leased `FieldState`
/// (as `&mut dyn Any`) and the app.
unsafe extern "C" fn set_value_trampoline(
   env: *mut SetValueEnv,
   field: *mut c_void,
   _any_vtbl: *const c_void,
   app: *mut c_void,
) {
   if env.is_null() || field.is_null() || app.is_null() {
      return;
   }
   let _ = std::panic::catch_unwind(|| {
      // SAFETY: `update_entity_dyn` calls this synchronously on the GPUI main
      // thread from `set_field_text`, whose frame holds `env` and everything
      // it points to, with `field` leased and `app` live.
      unsafe {
         let env = &*env;
         let tf = &*env.tf;
         let mut ctx = MaybeUninit::<RawContext>::uninit();
         let ctx_ptr = ctx.as_mut_ptr();
         (*ctx_ptr).app = app;
         (tf.entity_downgrade)(&raw mut (*ctx_ptr).weak, env.entity);
         let mut ctx = ctx.assume_init();
         match tf.set_value {
            SetValue::Borrowed(set_value) => {
               set_value(field, env.value, env.window, &raw mut ctx);
            },
            SetValue::Windowless(set_value) => set_value(field, env.value, &raw mut ctx),
            SetValue::Promoted(set_value) => {
               let value = &*env.value;
               set_value(field, value.ptr, value.len, env.window, &raw mut ctx);
            },
         }
         // `weak_drop` takes the `Weak` inside the `WeakEntity`, as Discord
         // drops a context's.
         (tf.weak_drop)(
            (&raw mut ctx.weak)
               .cast::<u8>()
               .add(tf.layout.weak_ptr)
               .cast::<c_void>(),
         );
      }
   });
}

/// Sets the field behind `entity` to `text` through `FieldState::set_value`.
///
/// A field applies its pending value only on the frame after it is created,
/// so a kept field (the modals' and every page's) would otherwise show what
/// was typed into it last.
///
/// # Safety
/// GPUI main thread, with live `app` and `window`, no lease on the field, and
/// none of this module's locks held: setting the value notifies the field.
unsafe fn set_field_text(app: *mut c_void, window: *mut c_void, entity: &RawEntity, text: &str) {
   const NAME: &str = "FieldState";
   let Some(tf) = FIELD_SYM.get() else {
      return;
   };
   if app.is_null() || window.is_null() {
      return;
   }
   let value = RawString {
      cap: text.len(),
      ptr: text.as_ptr(),
      len: text.len(),
   };
   let mut env = SetValueEnv {
      entity: ptr::from_ref(entity),
      value: &raw const value,
      window,
      tf: ptr::from_ref(tf),
   };
   // SAFETY: `update_entity_dyn` leases the field, calls
   // `set_value_trampoline` on this frame with `env`, which outlives the call,
   // and ends the lease before it returns.
   unsafe {
      (tf.update_entity_dyn)(
         app,
         ptr::from_ref(entity),
         NAME.as_ptr(),
         NAME.len(),
         (&raw mut env).cast::<c_void>(),
         &raw const SET_VALUE_VTBL,
      );
   }
}

/// The window the workspace last drew in, null before it did. Live as long as
/// that workspace is.
#[cfg(x86_desktop)]
pub fn last_window() -> *mut c_void {
   ptr::with_exposed_provenance_mut(LAST_WINDOW.load(Ordering::Acquire))
}

/// Whether [`with_workspace`] can lease the workspace on this build.
#[cfg(x86_desktop)]
pub fn leases() -> bool {
   FIELD_SYM.get().is_some()
}

/// What [`with_workspace`] runs with the leased workspace and its context.
#[cfg(x86_desktop)]
type OnWorkspace<'run> = &'run mut dyn FnMut(*mut c_void, *const c_void);

/// The closure's environment of [`with_workspace`].
#[cfg(x86_desktop)]
struct WorkspaceEnv<'run> {
   context: [usize; 5],
   run:     OnWorkspace<'run>,
}

#[cfg(x86_desktop)]
static WORKSPACE_VTBL: RcFnVtbl = RcFnVtbl::sized(
   workspace_trampoline as *const c_void,
   size_of::<WorkspaceEnv<'_>>(),
   align_of::<WorkspaceEnv<'_>>(),
);

#[cfg(x86_desktop)]
unsafe extern "C" fn workspace_trampoline(
   env: *mut WorkspaceEnv<'_>,
   workspace: *mut c_void,
   _any_vtbl: *const c_void,
   app: *mut c_void,
) {
   if env.is_null() || workspace.is_null() || app.is_null() {
      return;
   }
   // SAFETY: `update_entity_dyn` calls this inside [`with_workspace`], whose
   // frame holds `env`.
   let env = unsafe { &mut *env };
   env.context[0] = app.expose_provenance();
   let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
      (env.run)(workspace, (&raw const env.context).cast());
   }));
}

/// Leases the main window's workspace to `run`, or says it is gone.
///
/// # Safety
/// GPUI's main thread at the top of an update of the live `app`, with no lease
/// on the workspace.
#[cfg(x86_desktop)]
pub unsafe fn with_workspace(app: *mut c_void, run: OnWorkspace<'_>) -> bool {
   const NAME: &str = "Workspace";
   let Some(tf) = FIELD_SYM.get() else {
      return false;
   };
   // SAFETY: the caller's live App.
   let Some(context) = (unsafe { crate::read_state::workspace(app) }) else {
      return false;
   };
   let mut env = WorkspaceEnv { context, run };
   let entity = env.context;
   // SAFETY: past its App a context is the workspace's weak handle, laid out
   // as the entity's own: its id, its type, and the App-wide ref counts. The
   // call leases it, runs the trampoline on this frame and ends the lease.
   unsafe {
      (tf.update_entity_dyn)(
         app,
         (&raw const entity[1]).cast::<RawEntity>(),
         NAME.as_ptr(),
         NAME.len(),
         (&raw mut env).cast::<c_void>(),
         &raw const WORKSPACE_VTBL,
      );
   }
   true
}

/// Drops a heap-backed `SharedString` read out of a field slot.
#[expect(
   clippy::needless_pass_by_value,
   reason = "consuming `ss` prevents use after its heap payload is released"
)]
unsafe fn release_shared_string(tf: &TextFieldSymbols, ss: SharedString) {
   if ss.tag != SharedString::ARC || ss.ptr.is_null() {
      return;
   }
   if !(ss.ptr as usize).is_multiple_of(std::mem::align_of::<AtomicUsize>()) {
      log::warn!("desktop modal: misaligned Arc header, skipping release");
      return;
   }
   #[expect(clippy::cast_ptr_alignment, reason = "an `Arc` header is word aligned")]
   // SAFETY: a heap `SharedString`'s `ptr` is its `ArcInner`, whose first word
   // is the strong count, and the alignment check above established it.
   let strong = unsafe { &*ss.ptr.cast::<AtomicUsize>() };
   if strong.fetch_sub(1, Ordering::Release) == 1 {
      std::sync::atomic::fence(Ordering::Acquire);
      // `Arc<str>` is `ArcInner<str>` pointer then payload length; `SharedString`
      // stores the same `ptr`/`len` pair after its tag, but `arc_drop_slow`
      // takes `&mut Arc<str>`, so pass a contiguous `RawArcStr`.
      let mut arc = RawArcStr {
         ptr: ss.ptr,
         len: ss.len,
      };
      // SAFETY: `fetch_sub` dropped the last strong reference and the acquire
      // fence pairs with other releases; `arc_drop_slow` is `Arc<str>::drop_slow`,
      // `arc` holds a live `Arc<str>` layout for this final drop, and
      // `arc_drop_slow` frees the allocation exactly once.
      unsafe { (tf.arc_drop_slow)(&raw mut arc) };
   }
}

/// Writes `placeholder` into the box's own slots, which is where a build
/// with [`Placeholders::Field`] keeps it.
///
/// # Safety
///
/// Called on the GPUI main thread with a live `app` and an `entity` still in
/// its entity map.
unsafe fn write_placeholder(app: *mut c_void, entity: &RawEntity, placeholder: &'static str) {
   let Some(tf) = FIELD_SYM.get() else {
      return;
   };
   let Placeholders::Field(slots) = tf.layout.placeholders else {
      return;
   };
   // SAFETY: the caller's live `app` and mapped `entity`; a null or sentinel
   // field pointer is left alone. Every placeholder written here is static,
   // so overwriting the last one frees nothing.
   unsafe {
      let field = field_ptr(app, entity);
      if field.is_null() || field as usize == 1 {
         return;
      }
      for slot in slots {
         field
            .cast::<u8>()
            .add(slot)
            .cast::<SharedString>()
            .write_unaligned(SharedString::from_static(placeholder));
      }
   }
}

/// A new single-line or multi-line `Entity<FieldState>` showing
/// `placeholder` while empty.
unsafe fn new_field_entity(
   app: *mut c_void,
   window: *mut c_void,
   multiline: bool,
   placeholder: &'static str,
) -> Option<RawEntity> {
   let tf = FIELD_SYM.get()?;
   if app.is_null() || window.is_null() {
      return None;
   }
   // SAFETY: invoked on the GPUI main thread inside `WindowRoot::render` with
   // valid `app` and `window` pointers.
   let ent = unsafe {
      let mut out = MaybeUninit::<RawEntity>::uninit();
      if multiline {
         (tf.cx_new_multiline)(out.as_mut_ptr(), app, window);
      } else {
         (tf.cx_new_single)(out.as_mut_ptr(), app, window);
      }
      let ent = out.assume_init();
      write_placeholder(app, &ent, placeholder);
      ent
   };
   Some(ent)
}

/// The text of the field whose `Entity<FieldState>` is at `entity`, `None` where
/// it is leased.
///
/// # Safety
///
/// On GPUI's thread with a live `app` that has the entity.
#[cfg(x86_desktop)]
pub unsafe fn field_text_at(app: *mut c_void, entity: *const u32) -> Option<String> {
   // SAFETY: an `Entity` opens with the two halves of its id, all that is read
   // of it.
   unsafe {
      let entity = RawEntity {
         id_lo: entity.read_unaligned(),
         id_hi: entity.add(1).read_unaligned(),
         rest:  [0; 3],
      };
      read_field_text(app, &entity)
   }
}

/// Puts `element` before the buttons in the footer of the `Modal` at `dialog`.
///
/// # Safety
///
/// `dialog` holds a live `Modal` no one else touches, on GPUI's thread.
#[cfg(x86_desktop)]
#[expect(clippy::cast_ptr_alignment, reason = "a Modal's fields sit word-aligned in it")]
pub unsafe fn first_in_footer(dialog: *mut u8, mut element: RawAnyElement) -> Option<()> {
   let symbols = MODAL_SYM.get()?;
   // SAFETY: the `Vec<AnyElement>` of the caller's `Modal`, which its own
   // builder appends to the same way and takes `element` over.
   unsafe {
      let footer = dialog.add(symbols.layout.footer).cast::<RawVecAny>();
      if !holds_vec(footer) {
         log::error!("desktop modal: the footer holds no elements, nothing is added to it");
         return None;
      }
      symbols
         .vec_push_any
         .push(footer.cast(), (&raw mut element).cast());
      let RawVecAny { ptr, len, .. } = footer.read();
      if holds_vec(footer) && len > 1 {
         slice::from_raw_parts_mut(ptr, len).rotate_right(1);
      }
   }
   Some(())
}

/// The words of the editor's `Entity` in the field `entity`, its id first,
/// `None` where this build doesn't tell or the field is leased.
///
/// # Safety
///
/// On GPUI's thread with a live `app`, and `entity` a live
/// `Entity<FieldState>` of its.
#[cfg(x86_desktop)]
pub unsafe fn field_editor(
   app: *mut c_void,
   entity: *const u32,
) -> Option<[u64; layout::ENTITY / 8]> {
   let at = FIELD_SYM.get()?.layout.editor_id?;
   // SAFETY: an `Entity` opens with the two halves of its id, all `field_ptr`
   // reads of it.
   let field = unsafe {
      let entity = RawEntity {
         id_lo: entity.read_unaligned(),
         id_hi: entity.add(1).read_unaligned(),
         rest:  [0; 3],
      };
      field_ptr(app, &entity)
   };
   if field.is_null() || field as usize == 1 {
      return None;
   }
   // SAFETY: a live `FieldState`, whose editor's `Entity` is at `at`.
   Some(unsafe {
      field
         .cast::<u8>()
         .add(at)
         .cast::<[u64; layout::ENTITY / 8]>()
         .read_unaligned()
   })
}

/// The text of the editor `entity`, an `Entity<RichTextState>` no field of
/// ours hosts, or `None` where `text_get` reads more of a field than its
/// editor's id.
///
/// # Safety
///
/// On GPUI's thread with a live `app` that maps `entity` to a
/// `RichTextState` nothing leases.
pub unsafe fn editor_text(app: *mut c_void, entity: *const u8) -> Option<String> {
   let tf = FIELD_SYM.get()?;
   let at = tf.layout.editor_id?;
   // SAFETY: an `Entity` opens with the two halves of its id.
   let id = unsafe { entity.cast::<[u32; 2]>().read_unaligned() };
   // A stand-in `FieldState` holding the one thing `text_get` reads of it.
   let mut field = vec![0u32; at / 4 + 2];
   field[at / 4..].copy_from_slice(&id);
   // SAFETY: the locator checked that `text_get` reads only the id at `at`
   // of its field, and the caller that `app` maps that id to an unleased
   // `RichTextState`.
   Some(unsafe { field_text(tf, field.as_ptr().cast(), app) })
}

/// Whether the one-line dialog's field still has to get the focus. Where no
/// caret observer is located, on arm64 Linux and Windows, it waits for a click.
#[cfg(any(x86_desktop, target_os = "macos"))]
static FOCUS_FIELD: AtomicBool = AtomicBool::new(false);


unsafe fn read_field_text(app: *mut c_void, entity: &RawEntity) -> Option<String> {
   let tf = FIELD_SYM.get()?;
   // SAFETY: called on the GPUI main thread with a live `app`, and `entity`
   // is an `Entity<FieldState>` still mapped in `app`'s entity map; null or
   // sentinel `field` results are rejected before `field` is used.
   let field = unsafe { field_ptr(app, entity) };
   if field.is_null() || field as usize == 1 {
      return None;
   }
   // SAFETY: `field` is from `entity_map_get` on this live app, is used only
   // for this UI-thread call, is a live `FieldState`, and null/sentinel results
   // were rejected.
   Some(unsafe { field_text(tf, field, app) })
}

/// What `text_get` reads through `field`.
///
/// # Safety
///
/// On GPUI's thread with a live `app`, and `field` a `FieldState`, or all of
/// one `text_get` reads, whose editor `app` maps.
unsafe fn field_text(tf: &TextFieldSymbols, field: *const c_void, app: *mut c_void) -> String {
   // SAFETY: as the caller promises; `text_get` writes an initialised
   // `SharedString`.
   let mut ss = MaybeUninit::<SharedString>::uninit();
   unsafe { (tf.text_get)(ss.as_mut_ptr(), field, app) };
   // SAFETY: `text_get` returned normally, so `ss` is initialised.
   let ss = unsafe { ss.assume_init() };

   // SAFETY: `ss` is a live `SharedString`; `decode_shared_string` returns an
   // owned copy, so `result` does not borrow `ss`.
   let result = unsafe { decode_shared_string(&ss) };

   // SAFETY: this owns `ss`, `ss` is not used afterward, and
   // `release_shared_string` is called once and consumes it.
   unsafe { release_shared_string(tf, ss) };

   result
}

unsafe fn decode_shared_string(ss: &SharedString) -> String {
   let tag = ss.tag;
   if tag < SharedString::STATIC {
      // SAFETY: inline bytes live at offsets `1..=tag` inside `SharedString`.
      let bytes =
         unsafe { slice::from_raw_parts(ptr::from_ref(ss).cast::<u8>().add(1), usize::from(tag)) };
      return String::from_utf8_lossy(bytes).into_owned();
   }
   if tag == SharedString::STATIC {
      if ss.ptr.is_null() || ss.len == 0 {
         return String::new();
      }
      // SAFETY: static slice `ptr..ptr + len`.
      let bytes = unsafe { slice::from_raw_parts(ss.ptr, ss.len) };
      return String::from_utf8_lossy(bytes).into_owned();
   }
   if tag == SharedString::ARC {
      if ss.ptr.is_null() || ss.len == 0 {
         return String::new();
      }
      // SAFETY: `ArcInner` has `strong: usize` (+0), `weak: usize` (+8), UTF-8
      // payload at `+0x10` for `ss.len` bytes.
      let bytes = unsafe { slice::from_raw_parts(ss.ptr.add(0x10), ss.len) };
      return String::from_utf8_lossy(bytes).into_owned();
   }
   String::new()
}

fn read_field(app: *mut c_void, which: FieldSlot) -> Option<String> {
   let ent = FIELD_ENTITIES
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .slot(which)
      .as_ref()
      .copied()?;
   // SAFETY: called from GPUI button callback with live `app`.
   unsafe { read_field_text(app, &ent) }
}

// ---------------------------------------------------------------------------
// Workspace::render_overlays Detour & Native Modal Builder
// ---------------------------------------------------------------------------

unsafe extern "C" fn overlay_render_detour(
   sret: *mut RawVecAny,
   a1: usize,
   a2: usize,
   a3: usize,
   a4: usize,
   a5: usize,
   a6: usize,
   a7: usize,
   a8: usize,
   a9: usize,
   a10: usize,
   a11: usize,
) -> *mut RawVecAny {
   let all = [sret as usize, a1, a2, a3, a4, a5, a6, a7, a8, a9, a10, a11];
   if let Some(scope) = OVERLAY_SCOPE.get()
      && all.get(scope.arg).is_some_and(|arg| arg.to_le_bytes()[0] != scope.value)
      && let Some(orig) = ORIG_OVERLAY_RENDER.get().copied()
   {
      // SAFETY: another window's overlays, forwarded to Discord unchanged.
      return unsafe { orig(sret, a1, a2, a3, a4, a5, a6, a7, a8, a9, a10, a11) };
   }
   let args = OVERLAY_ARGS.load(Ordering::Acquire);
   let window = ptr::with_exposed_provenance_mut::<c_void>(all[args - 2]);
   let cx = ptr::with_exposed_provenance_mut::<c_void>(all[args - 1]);
   let app = if cx.is_null() {
      ptr::null_mut()
   } else {
      // SAFETY: `[cx]` is `*mut gpui::App` inside `Context<Workspace>`.
      let app = unsafe { *(cx.cast::<*mut c_void>()) };
      // SAFETY: `app` is null or a live `&mut gpui::App` on the UI thread.
      unsafe { crate::mana_theme::flush_pending(app) };
      #[cfg(any(x86_desktop, target_os = "macos"))]
      // SAFETY: `cx` is this UI-thread render's live Context<Workspace>,
      // holding the live App.
      unsafe {
         crate::redraw::observe_app(app);
         crate::read_state::observe_workspace(cx);
      }
      app
   };
   LAST_WINDOW.store(window.expose_provenance(), Ordering::Release);
   LAST_APP.store(app.expose_provenance(), Ordering::Release);
   #[cfg(any(x86_desktop, target_os = "macos"))]
   // SAFETY: the workspace overlay receives the live Window on GPUI's UI thread.
   unsafe { crate::redraw::capture(crate::redraw::Target::Overlays, window) };
   let Some(orig) = ORIG_OVERLAY_RENDER.get().copied() else {
      return sret;
   };
   // SAFETY: always render Discord's own overlay stack first.
   let out = unsafe { orig(sret, a1, a2, a3, a4, a5, a6, a7, a8, a9, a10, a11) };
   WINDOW_SEEN.store(true, Ordering::Release);
   crate::navigate::drawn();
   crate::support_servers::drawn();
   #[cfg(any(x86_desktop, target_os = "macos"))]
   // SAFETY: the main window's live Window and App in its overlay render.
   unsafe {
      crate::gpui_actions::deliver(window, app);
      crate::avatar_viewer::deliver(window, app);
   }
   crate::discord_text::deliver();
   if !holds_vec(sret) {
      if !NOT_A_VEC.swap(true, Ordering::AcqRel) {
         log::warn!(
            "desktop modal: render_overlays returned no Vec<AnyElement>, skipping modals and \
             banners on such frames"
         );
      }
      return out;
   }
   gpui::with_app(app, || {
      // SAFETY: the `Vec` Discord's render just filled, checked above.
      let mut windows = unsafe { crate::deferred::start(drawn(sret)) };
      windows.extend(crate::deferred::take_windows());
      // SAFETY: the live App of this UI-thread render, or null.
      unsafe { crate::stacking::windows_drew(windows, app) };
      if !IN_SETTINGS.load(Ordering::Acquire) || !MODAL_OPEN.load(Ordering::Acquire) {
         start_frame();
      }
      // Before the page is built, so this frame draws where the pointer is.
      let sliding = crate::slider::step();
      let dm_dragging = crate::dm_list::step_drag();
      #[cfg(all(windows, x86_desktop))]
      if !IN_SETTINGS.load(Ordering::Acquire) && !is_open() && !app.is_null() {
         // SAFETY: Workspace is the receiver after sret, and its context lends this App.
         if let Some(row) = unsafe { crate::selection::build(a1 as *const c_void, window, app) } {
            push_overlay(sret, row, None);
         }
      }
      push_modal(sret, window, cx);
      if sliding || dm_dragging {
         schedule_next_frame(window, app);
      }
      if !sret.is_null() {
         let _ = std::panic::catch_unwind(|| {
            // SAFETY: Discord's live window and app during the workspace render.
            if let Some(panels) = unsafe { crate::floating_panels::build(window, app) } {
               push_overlay(sret, panels, None);
            }
         });
         let _ = std::panic::catch_unwind(|| {
            // SAFETY: as above.
            if let Some(popout) = unsafe { crate::popout::build(window, app) } {
               push_overlay(sret, popout, over_all());
            }
         });
         let _ = std::panic::catch_unwind(|| {
            // SAFETY: as above.
            if let Some(menu) = unsafe { crate::plugin_menu::build(window, app) } {
               push_overlay(sret, menu, over_all());
            }
         });
      }
      // Banners go here even while Settings is open and draws its own copy over
      // itself: this one lies right under it, and is already there the moment
      // Settings closes instead of after `SETTINGS_RECENT_MS`.
      if !sret.is_null() {
         let _ = std::panic::catch_unwind(|| {
            // SAFETY: Discord's live window and app during the workspace render.
            if let Some(notices) = unsafe { crate::notices::build(window, app) } {
               push_overlay(sret, notices, raised());
            }
            if let Some(brief) = crate::notices::brief::build() {
               push_overlay(sret, brief, raised());
            }
            if let Some(bar) = crate::notices::bar::build() {
               push_overlay(sret, bar, None);
            }
         });
      }
   });
   out
}

static NOT_A_VEC: AtomicBool = AtomicBool::new(false);

/// Whether `sret` holds a plausible `Vec<AnyElement>` header, checked before
/// anything is pushed onto it.
fn holds_vec(sret: *const RawVecAny) -> bool {
   if sret.is_null() || !sret.is_aligned() {
      return false;
   }
   // SAFETY: `sret` is the return slot the original render just filled, and
   // all three words are plain integers or pointers.
   let vec = unsafe { ptr::read(sret) };
   vec.len <= vec.cap && vec.cap <= 1 << 16 && !vec.ptr.is_null() && vec.ptr.is_aligned()
}

/// The elements in the `Vec` at `sret`.
///
/// # Safety
///
/// `sret` passed [`holds_vec`] and nothing changes it while the slice lives.
const unsafe fn drawn<'a>(sret: *const RawVecAny) -> &'a [RawAnyElement] {
   // SAFETY: the caller's guarantee.
   unsafe {
      let vec = ptr::read(sret);
      if vec.len == 0 {
         &[]
      } else {
         std::slice::from_raw_parts(vec.ptr.cast_const().cast(), vec.len)
      }
   }
}

/// The priority the open modal is drawn at over a dialog of Discord's.
fn raised() -> Option<usize> {
   Some(RAISED.load(Ordering::Acquire)).filter(|priority| *priority != 0)
}

/// The priority over the open modal and every window of Discord's, `None` when
/// both are where they are without one.
fn over_all() -> Option<usize> {
   raised().max(crate::stacking::top())
}

/// Appends `div` to the overlays Discord rendered into `sret`, over the bars
/// of the chat, or at `priority`. They keep the order they are pushed in.
fn push_overlay(sret: *mut RawVecAny, div: RawDiv, priority: Option<usize>) {
   let (Some(msym), Some(any)) = (MODAL_SYM.get(), gpui::div_any(div)) else {
      return;
   };
   let mut any = crate::deferred::overlay(any, priority);
   // SAFETY: `vec_push_any` appends to Discord's `Vec<AnyElement>` the way its
   // own builders do, and takes `any` over.
   unsafe {
      msym
         .vec_push_any
         .push(sret.cast(), (&raw mut any).cast());
   }
}

/// Whether the render of what covers the page, Settings among it, is hooked.
pub fn sees_layers() -> bool {
   ORIG_SETTINGS_LAYER.get().is_some()
}

/// Whether Settings drew within [`SETTINGS_RECENT_MS`], drawing the overlays
/// over itself. Redraws once that passes, in case it closed.
fn settings_drawn_recently() -> bool {
   drawn_recently(&SETTINGS_AT)
}

/// Waits up to `wait` for Settings to draw after `since`, on the clock of
/// [`gpui::now_ms`], `false` if it never did. Says `true` at once where its
/// draws are not seen.
#[cfg(any(x86_desktop, target_os = "macos"))]
pub fn settings_drawn_since(since: u64, wait: std::time::Duration) -> bool {
   if ORIG_SETTINGS_LAYER.get().is_none() {
      return true;
   }
   let since = since.max(1);
   let end = std::time::Instant::now() + wait;
   while std::time::Instant::now() < end {
      if SETTINGS_AT.load(Ordering::Acquire) >= since {
         return true;
      }
      std::thread::sleep(std::time::Duration::from_millis(50));
   }
   false
}

/// Whether a plugin page drawn inside Settings owns the open page menu, so
/// Settings draws it over itself and the workspace overlay leaves it alone.
pub fn settings_holds_menu() -> bool {
   crate::settings_pages::inside_id().is_some_and(panes::menu_belongs_to)
}

/// Whether the layer that stamps `at` drew within [`SETTINGS_RECENT_MS`].
/// Redraws once that passes, in case it closed.
fn drawn_recently(at: &AtomicU64) -> bool {
   let at = at.load(Ordering::Acquire);
   if at == 0 || gpui::now_ms().saturating_sub(at) >= SETTINGS_RECENT_MS {
      return false;
   }
   if !RECHECK.swap(true, Ordering::AcqRel) {
      std::thread::spawn(|| {
         std::thread::sleep(std::time::Duration::from_millis(SETTINGS_RECENT_MS + 100));
         RECHECK.store(false, Ordering::Release);
         refresh_overlays();
      });
   }
   true
}

fn push_modal(sret: *mut RawVecAny, window: *mut c_void, cx: *mut c_void) {
   if !MODAL_OPEN.load(Ordering::Acquire) {
      IN_SETTINGS.store(false, Ordering::Release);
      IN_PROFILE.store(false, Ordering::Release);
      RAISED.store(0, Ordering::Release);
      clear_modal_selects();
      // Nothing draws a queued page's keys in this state, and no modal
      // frame comes to free them, so the GPUI thread hands them back here.
      flush_recycles();
      return;
   }
   let opening = OPENINGS.load(Ordering::Acquire);
   let place = PLACE
      .of(opening)
      .filter(|_| PROFILE_DREW.load(Ordering::Acquire) != opening);
   if IN_PROFILE.load(Ordering::Acquire) {
      if PROFILE_MISSED.fetch_add(1, Ordering::AcqRel) + 1 < PROFILE_MISSES {
         return;
      }
      // ponytail: a popout GPUI only replays (never re-renders) for this many
      // workspace renders gets the modal drawn in both places.
      IN_PROFILE.store(false, Ordering::Release);
   }
   if sret.is_null() || cx.is_null() {
      return;
   }
   // Opened over a dialog of Discord's, which is over Settings too. A profile
   // popout draws the modal over itself, and the press that opened the modal
   // from it rendered it first.
   if let Some(place) = place
      && !drawn_recently(&PROFILE_AT)
   {
      RAISED.store(place, Ordering::Release);
      IN_SETTINGS.store(false, Ordering::Release);
      draw_modal(sret, window, cx, Some(place));
      return;
   }
   RAISED.store(0, Ordering::Release);
   // ponytail: closing Settings under an open modal hides the modal until
   // Settings opens again or the modal is replaced; nothing tells this render
   // apart from one where Settings only replays its last frame.
   if IN_SETTINGS.load(Ordering::Acquire) {
      return;
   }
   // Settings rendering after this in the same frame would build the modal a
   // second time, so leave it to Settings while it was just on screen, and look
   // again once that has passed in case it closed.
   // ponytail: Settings left idle past this before a modal opens from a timer
   // still gets one frame with the modal built in both places.
   if settings_drawn_recently() {
      return;
   }
   // Likewise while a profile popout that draws the modal over itself was
   // just on screen: the press that opens a modal from it renders it first.
   if drawn_recently(&PROFILE_AT) {
      return;
   }
   draw_modal(sret, window, cx, None);
}

/// Draws the open modal among the page's overlays, at `place` over a dialog of
/// Discord's.
fn draw_modal(
   sret: *mut RawVecAny,
   window: *mut c_void,
   cx: *mut c_void,
   place: Option<usize>,
) {
   let _ = std::panic::catch_unwind(|| {
      // SAFETY: `[cx]` is `*mut App` inside `Context<Workspace>`, not null.
      let app = unsafe { *(cx.cast::<*mut c_void>()) };
      if let Some(scrim) = build_overlay(window, app) {
         push_overlay(sret, scrim, place);
         // Escape is for a dialog that opened over it later.
         if place.is_none_or(crate::stacking::topmost) {
            register_dismiss("sunbird-modal", window, app);
         }
         MODAL_RENDERED.store(true, Ordering::Release);
      }
   });
}

unsafe extern "C" fn profile_layer_detour(
   sret: *mut RawAnyElement,
   this: *mut c_void,
   cx: *mut c_void,
   captures: *mut c_void,
) -> *mut RawAnyElement {
   let Some(orig) = ORIG_PROFILE_LAYER.get().copied() else {
      return sret;
   };
   // SAFETY: Discord's own render first, with its own arguments.
   let out = unsafe { orig(sret, this, cx, captures) };
   let _ = std::panic::catch_unwind(|| {
      // SAFETY: the arguments Discord just rendered the popout with.
      unsafe { draw_over_profile(sret, cx, captures) };
   });
   out
}

/// Moves the open modal, and the small popout opened from the profile, over the
/// profile popout the render left in `sret`, wrapping them in one full-window
/// layer, like [`settings_layer_detour`].
///
/// # Safety
///
/// `sret`, `cx` and `captures` are what the popout render was just called
/// with: an `Option<AnyElement>` (all zero first word when no popout is open),
/// a `Context` whose first word is the `App`, and the closure state it reads
/// its window from.
unsafe fn draw_over_profile(sret: *mut RawAnyElement, cx: *mut c_void, captures: *mut c_void) {
   let modal = MODAL_OPEN.load(Ordering::Acquire);
   let drop_modal = || {
      if IN_PROFILE.swap(false, Ordering::AcqRel) && modal {
         refresh_overlays();
      }
   };
   // SAFETY: the render wrote all of `sret`; `None` has a zero first word.
   let shown = !sret.is_null() && unsafe { sret.cast::<usize>().read_unaligned() } != 0;
   if !shown || cx.is_null() || captures.is_null() {
      drop_modal();
      if !shown {
         crate::popout::profile_closed();
      }
      return;
   }
   // SAFETY: the render read both words itself before drawing.
   let (app, window) = unsafe {
      (
         cx.cast::<usize>().read_unaligned(),
         captures
            .cast::<u8>()
            .add(PROFILE_WINDOW_AT)
            .cast::<usize>()
            .read_unaligned(),
      )
   };
   let last_app = LAST_APP.load(Ordering::Acquire);
   if app == 0 || app != last_app || window != LAST_WINDOW.load(Ordering::Acquire) {
      if last_app != 0 && !PROFILE_MISMATCH.swap(true, Ordering::AcqRel) {
         log::warn!(
            "desktop modal: the profile popout drew with another window or app, modals stay \
             under it"
         );
      }
      drop_modal();
      return;
   }
   let window = ptr::with_exposed_provenance_mut::<c_void>(window);
   let app = ptr::with_exposed_provenance_mut::<c_void>(app);
   // Registered before any modal opens, so the redraw that opening one asks
   // for reaches this popout, which the workspace now leaves the modal to.
   #[cfg(any(x86_desktop, target_os = "macos"))]
   // SAFETY: the window and app of this UI-thread render, checked above.
   unsafe {
      crate::redraw::observe_app(app);
      crate::redraw::capture(crate::redraw::Target::Overlays, window);
   }
   // The popout can take the modal: the workspace leaves it to this render.
   PROFILE_AT.store(gpui::now_ms().max(1), Ordering::Release);
   if !modal {
      IN_PROFILE.store(false, Ordering::Release);
   }
   let opening = OPENINGS.load(Ordering::Acquire);
   let (card, scrim) = gpui::with_app(app, || {
      // SAFETY: as above.
      let card = unsafe { crate::popout::build_over_profile(window, app) };
      let scrim = if modal {
         build_overlay(window, app)
      } else {
         None
      };
      if scrim.is_some() {
         register_dismiss("sunbird-modal-over-profile", window, app);
      }
      (card, scrim)
   });
   if card.is_none() && scrim.is_none() {
      return;
   }
   let Some(mut over) = gpui::raw_div() else {
      return;
   };
   gpui::style_div(&mut over, |s| {
      s.set(s.at.position, POSITION_ABSOLUTE);
      s.lengths(&s.at.inset, gpui_px(0.0));
      s.lengths(&s.at.size, W_FULL);
   });
   let after = crate::popout::shield(&mut over);
   // SAFETY: takes the popout's `AnyElement` out of `sret`; a replacement is
   // written back below either way.
   let mut popout = unsafe { ptr::read(sret) };
   if !gpui::push_any(&mut over, &mut popout) {
      // SAFETY: puts the untouched popout back.
      unsafe { ptr::write(sret, popout) };
      return;
   }
   if let Some(card) = card {
      over = gpui::push_div(over, card);
   }
   let drew_modal = scrim.is_some();
   if let Some(scrim) = scrim {
      over = gpui::push_div(over, scrim);
   }
   if let Some(after) = after {
      over = gpui::push_div(over, after);
   }
   gpui::write_any(over, sret);
   if drew_modal {
      PROFILE_MISSED.store(0, Ordering::Release);
      RAISED.store(0, Ordering::Release);
      PROFILE_DREW.store(opening, Ordering::Release);
      IN_PROFILE.store(true, Ordering::Release);
      MODAL_RENDERED.store(true, Ordering::Release);
   }
}

/// The theme's floor `color` over the whole window, for under Settings.
fn floor_div(color: [f32; 4]) -> Option<RawDiv> {
   let mut floor = gpui::raw_div()?;
   gpui::style_div(&mut floor, |s| {
      s.set(s.at.position, POSITION_ABSOLUTE);
      s.lengths(&s.at.inset, gpui_px(0.0));
      s.lengths(&s.at.size, W_FULL);
      s.solid_background(color);
   });
   Some(floor)
}

/// Tells what places our windows that a layer like Settings rendered.
///
/// # Safety
///
/// `out` holds the live element the layer's render just wrote, and `window` is
/// that render's live Window, on the UI thread.
unsafe fn layer_drew(out: *const RawAnyElement, window: *mut c_void) {
   // SAFETY: the caller's guarantee. With nothing open it is a bare `Div`.
   let empty = unsafe { crate::views::root_div(out).and_then(|div| crate::views::children(div)) }
      .is_some_and(<[_]>::is_empty);
   crate::deferred::layer_drew(!empty);
   crate::settings_pages::header::layer_drew(!empty);
   // SAFETY: as above.
   unsafe { crate::stacking::layer_drew(window, !empty) };
}

unsafe extern "C" fn settings_layer_detour(
   sret: *mut RawAnyElement,
   layer: *mut c_void,
   window: *mut c_void,
   cx: *mut c_void,
) -> *mut RawAnyElement {
   let app = if cx.is_null() {
      ptr::null_mut()
   } else {
      // SAFETY: `[cx]` is `*mut App` inside the layer's `Context`.
      unsafe { *(cx.cast::<*mut c_void>()) }
   };
   #[cfg(any(x86_desktop, target_os = "macos"))]
   // SAFETY: the Settings layer's Window and Context belong to this UI-thread render.
   unsafe {
      crate::redraw::observe_app(app);
      crate::redraw::capture(crate::redraw::Target::Overlays, window);
   }
   let Some(orig) = ORIG_SETTINGS_LAYER.get().copied() else {
      return sret;
   };
   // SAFETY: Discord's own render first, with its own arguments.
   let out = unsafe { orig(sret, layer, window, cx) };
   SETTINGS_AT.store(gpui::now_ms().max(1), Ordering::Release);
   if LAST_WINDOW.load(Ordering::Acquire) == window.expose_provenance() && !sret.is_null() {
      // SAFETY: the element Discord's render just wrote, and its live Window.
      unsafe { layer_drew(sret, window) };
   }
   #[cfg(any(x86_desktop, target_os = "macos"))]
   // SAFETY: the Settings layer's live Window and App, on GPUI's UI thread.
   unsafe {
      crate::gpui_actions::deliver(window, app);
      crate::avatar_viewer::deliver(window, app);
   }
   crate::discord_text::deliver();
   let open = MODAL_OPEN.load(Ordering::Acquire);
   let raised = open && raised().is_some();
   let modal = open && !raised && !IN_PROFILE.load(Ordering::Acquire);
   if !modal {
      IN_SETTINGS.store(false, Ordering::Release);
   }
   if sret.is_null() || cx.is_null() {
      return out;
   }
   if modal {
      IN_SETTINGS.store(true, Ordering::Release);
   }
   let _ = std::panic::catch_unwind(|| {
      let (scrim, notices, menu) = gpui::with_app(app, || {
         // The workspace draws a raised modal, whose buttons a frame of this
         // layer's alone would drop.
         if !raised {
            start_frame();
         }
         let scrim = if modal {
            build_overlay(window, app)
         } else {
            None
         };
         if scrim.is_some() {
            register_dismiss("sunbird-modal-over-settings", window, app);
         }
         // Settings draws over the workspace's overlays, so banners go on it too.
         // SAFETY: Discord's live window and app during the Settings render.
         let notices = unsafe { crate::notices::build(window, app) };
         // A menu opened on a plugin page Settings shows inside itself.
         let menu = scrim
            .is_none()
            .then(|| {
               crate::settings_pages::read_spec(|id, spec| {
                  // SAFETY: Discord's live window and app during the Settings render.
                  unsafe { panes::inside_menu(id, spec, window, app) }
               })
            })
            .flatten()
            .flatten();
         if menu.is_some() {
            register_dismiss("sunbird-panel-menu", window, app);
         }
         (scrim, [notices, crate::notices::brief::build()], menu)
      });
      let floor = crate::mana_theme::floor_color().and_then(floor_div);
      // The cross is known for the main window only.
      let mut layers = if LAST_WINDOW.load(Ordering::Acquire) == window.expose_provenance() {
         gpui::with_app(app, crate::settings_pages::header::build)
      } else {
         Vec::new()
      };
      let modal = scrim.is_some();
      layers.extend([scrim, menu].into_iter().chain(notices).flatten());
      if layers.is_empty() && floor.is_none() {
         return;
      }
      if modal {
         MODAL_RENDERED.store(true, Ordering::Release);
      }
      let Some(mut over) = gpui::raw_div() else {
         return;
      };
      gpui::style_div(&mut over, |s| {
         s.set(s.at.position, POSITION_ABSOLUTE);
         s.lengths(&s.at.inset, gpui_px(0.0));
         s.lengths(&s.at.size, W_FULL);
      });
      if let Some(floor) = floor {
         over = gpui::push_div(over, floor);
      }
      // SAFETY: takes the rendered Settings `AnyElement` out of `sret`; a
      // replacement is written back below either way.
      let mut settings = unsafe { ptr::read(sret) };
      if !gpui::push_any(&mut over, &mut settings) {
         // SAFETY: puts the untouched Settings element back.
         unsafe { ptr::write(sret, settings) };
         return;
      }
      for layer in layers {
         over = gpui::push_div(over, layer);
      }
      gpui::write_any(over, sret);
   });
   out
}

const WHITE_SPACE_NOWRAP: u8 = 1;
const FLEX_NOWRAP: u8 = 0;
pub const FLEX_WRAP: u8 = 1;
pub const OVERFLOW_SCROLL: u8 = 3;
/// Room above a slider for its value bubble. With a label row above it, the
/// bubble rose 15px past a modal body's top edge (measured on Windows), so
/// this clears that with a few pixels to spare.
const SLIDER_BUBBLE_ROOM: f32 = 20.0;
const POSITION_ABSOLUTE: u8 = 1;
/// Corners of the opaque floor under a modal card on a see-through theme:
/// rounder than the card's, so none pokes out past it.
const CARD_FLOOR_RADIUS: f32 = 12.0;
/// Opacity of a page button its plugin disabled, as Discord fades its own.
const DISABLED_OPACITY: f32 = 0.5;
const DISPLAY_FLEX: u8 = 1;
const ALIGN_CENTER: u8 = 4;
const JUSTIFY_CENTER: u8 = 4;
const ALIGN_START: u8 = 2;

/// Lines the plugin code editor shows; it scrolls past them.
const EDITOR_ROWS: u8 = 30;
const CODE_PLACEHOLDER: &str = "// Plugin JavaScript source...";
/// Rows of a multiline setting's field.
const SETTING_ROWS: u8 = 8;

fn set_mono_font(s: &Style, font_px: f32, line_px: f32) {
   s.length(s.at.font_size, gpui::at_zoom(font_px));
   s.length(s.at.line_height, gpui::at_zoom(line_px));
   s.shared_string(s.at.font_family, SharedString::from_static(MONO_FONT));
   s.set(s.at.white_space, WHITE_SPACE_NOWRAP);
}

fn div_with_id(msym: &ModalSymbols, mut div: RawDiv, id: &str) -> RawDiv {
   let id_s = intern_str(id);
   let mut out = RawDiv::zeroed();
   // SAFETY: `Div::id` moves `div` into `out` and enables native mouse-wheel
   // scrolling via `Interactivity.element_id`.
   unsafe { (msym.div_id)(&raw mut out, &raw mut div, id_s.as_ptr(), id_s.len()) };
   out
}

/// Whether [`set_div_id`] can name a `Div`.
pub fn supports_div_id() -> bool {
   MODAL_SYM.get().is_some()
}

/// Assigns a stable GPUI element ID so it can keep interaction state across frames.
pub fn set_div_id(div: &mut RawDiv, id: &str) -> bool {
   let Some(symbols) = MODAL_SYM.get() else {
      return false;
   };
   *div = div_with_id(symbols, std::mem::replace(div, RawDiv::zeroed()), id);
   true
}

fn make_modal_button(
   id: &str,
   label: &str,
   variant: BtnVariant,
   size: BtnSize,
   action: ModalAction,
) -> Option<RawButton> {
   let action_id = register_modal_action(action);
   gpui::build_raw_button(
      id,
      label,
      variant,
      size,
      &raw const MODAL_BTN_VTBL,
      action_id,
   )
}

fn push_modal_button(
   parent: RawDiv,
   id: &str,
   label: &str,
   variant: BtnVariant,
   size: BtnSize,
   action: ModalAction,
) -> RawDiv {
   let Some(btn) = make_modal_button(id, label, variant, size, action) else {
      return parent;
   };
   gpui::push_raw_button(parent, btn)
}

fn mono_span(text: &str, argb: u32) -> Option<RawDiv> {
   mono_div(gpui::str_to_any(text)?, argb)
}

/// `text` as [`crate::selectable::text`] when page code selects, plain
/// otherwise. `key` counts the texts in one region.
fn code_text(text: &str, key: &mut u64) -> Option<RawAnyElement> {
   if crate::selectable::ready() {
      *key += 1;
      crate::selectable::text(text, *key)
   } else {
      gpui::str_to_any(text)
   }
}

/// `any` in a monospace span colored `argb`.
fn mono_div(mut any: RawAnyElement, argb: u32) -> Option<RawDiv> {
   let mut d = gpui::raw_div()?;
   let hsla = argb_to_hsla(argb);
   gpui::style_div(&mut d, |s| {
      set_mono_font(s, 12.5, 18.0);
      s.hsla(s.at.text_color, hsla);
      // Prevent token spans from shrinking inside flex-row lines.
      s.float(s.at.flex_shrink, 0.0);
   });
   if !gpui::push_any(&mut d, &mut any) {
      return None;
   }
   Some(d)
}

/// A plugin's image from `url`, `width` by `height` pixels.
/// The picture at `url`, all of it inside `width` by `height`. GPUI makes a
/// tall one taller than it is told to unless it is out of the flow.
fn image_div(url: &str, width: u32, height: u32) -> Option<RawDiv> {
   let px = |len: u32| f32::from(u16::try_from(len).unwrap_or(u16::MAX));
   image_rounded(url, px(width), px(height), None)
}

/// [`image_div`] with corners of `radius`, or those a picture of Discord's
/// has.
fn image_rounded(url: &str, width: f32, height: f32, radius: Option<f32>) -> Option<RawDiv> {
   let square = width.to_bits() == height.to_bits();
   let radius = radius.unwrap_or_else(|| {
      match url.strip_prefix("https://cdn.discordapp.com/") {
         Some(path) if square && path.starts_with("icons/") => width * 0.3,
         Some(path) if square && path.contains("avatars/") => width * 0.5,
         _ => 0.0,
      }
   });
   let mut image = gpui::image_fitted(url, width, height, radius)?;
   let mut wrap = gpui::raw_div()?;
   gpui::style_div(&mut wrap, |s| {
      s.length(s.at.size[0], gpui_px(width));
      s.length(s.at.size[1], gpui_px(height));
      s.float(s.at.flex_shrink, 0.0);
   });
   gpui::push_any(&mut wrap, &mut image).then_some(wrap)
}

/// `image` with a white tick on the theme's color in its corner.
fn with_tick(image: RawDiv) -> Option<RawDiv> {
   let mut circle = gpui::h_row(0.0, false)?;
   gpui::style_div(&mut circle, |s| {
      s.set(s.at.position, POSITION_ABSOLUTE);
      s.set(s.at.align_items, ALIGN_CENTER);
      s.set(s.at.justify_content, JUSTIFY_CENTER);
      s.lengths(&[s.at.inset[0], s.at.inset[1]], gpui_px(-4.0));
      s.lengths(&s.at.size, gpui_px(16.0));
      s.lengths(&s.at.corner_radii, gpui_px(8.0));
      if let Some(brand) = boxes::variable("background-brand") {
         s.solid_background(brand);
      }
   });
   if let Some(path) = crate::icons::path(&IconSpec::Svg(TICK.to_owned()))
      && let Some(mut tick) = gpui::svg_any(path, gpui_px(12.0), argb_to_hsla(0xFFFF_FFFF))
   {
      gpui::push_any(&mut circle, &mut tick);
   }
   Some(gpui::push_div(image, circle))
}

/// The picture at `url`, round and `size` pixels wide.
fn avatar_div(url: &str, size: u32) -> Option<RawDiv> {
   avatar_rounded(url, f32::from(u16::try_from(size).unwrap_or(u16::MAX)))
}

fn avatar_rounded(url: &str, px: f32) -> Option<RawDiv> {
   let mut image = gpui::image_any(url, px, px, px / 2.0)?;
   let mut wrap = gpui::raw_div()?;
   gpui::push_any(&mut wrap, &mut image).then_some(wrap)
}

/// `text` in `argb`, or without a color of its own when `None`, which takes
/// the modal's, light or dark with Discord's theme.
fn plain_text_div(text: &str, argb: Option<u32>, font_px: f32) -> Option<RawDiv> {
   plain_div(gpui::str_to_any(text)?, argb, font_px)
}

fn plain_div(mut any: RawAnyElement, argb: Option<u32>, font_px: f32) -> Option<RawDiv> {
   let mut d = gpui::raw_div()?;
   gpui::style_div(&mut d, |s| {
      s.length(s.at.font_size, gpui::at_zoom(font_px));
      s.length(s.at.line_height, gpui::at_zoom(font_px + 5.0));
      if let Some(argb) = argb {
         s.hsla(s.at.text_color, argb_to_hsla(argb));
      }
   });
   if !gpui::push_any(&mut d, &mut any) {
      return None;
   }
   Some(d)
}

/// Joins same-colored neighbors and folds whitespace into a neighbor. Every
/// span is a full GPUI `Div` rebuilt each frame, so a JSON line drops from
/// about six to three or four.
fn coalesce<'a>(tokens: impl Iterator<Item = (u32, &'a str)>) -> Vec<(u32, String)> {
   let mut spans: Vec<(u32, String)> = Vec::new();
   for (color, tok) in tokens {
      let blank = tok.trim().is_empty();
      match spans.last_mut() {
         Some((last, text)) if blank || *last == color || text.trim().is_empty() => {
            if !blank {
               *last = color;
            }
            text.push_str(tok);
         },
         _ => spans.push((color, tok.to_owned())),
      }
   }
   spans
}

/// The plain text color and the syntax palette for code, light or dark with
/// Discord's theme.
fn code_colors() -> (u32, &'static SyntaxColors) {
   let pal = crate::mana_theme::sunbird_palette();
   let syntax = if pal.bg_code.relative_luminance() > 0.35 {
      &SYNTAX_LIGHT
   } else {
      &SYNTAX_DARK
   };
   (crate::mana_theme::color_to_argb(pal.text), syntax)
}

const fn js_color(kind: Kind, syntax: &SyntaxColors, plain: u32) -> u32 {
   match kind {
      Kind::Keyword => syntax.keyword,
      Kind::String => syntax.string,
      Kind::Number => syntax.number,
      Kind::Comment => syntax.comment,
      Kind::Plain => plain,
   }
}

/// The rounded, scrolling box code sections draw in.
fn code_frame(msym: &ModalSymbols, box_id: &str, monospace: bool) -> Option<RawDiv> {
   let pal = crate::mana_theme::sunbird_palette();
   let mut box_div = gpui::v_stack(1.0)?;
   box_div = div_with_id(msym, box_div, box_id);
   gpui::style_div(&mut box_div, |s| {
      s.solid_background(crate::mana_theme::color_to_hsla(pal.bg_code, Some(1.0)));
      s.lengths(&s.at.border_widths, gpui_px(1.0));
      s.lengths(&s.at.corner_radii, gpui_px(8.0));
      s.lengths(&s.at.padding, gpui_px(12.0));
      s.length(s.at.size[0], W_FULL);
      s.hsla(
         s.at.border_color,
         crate::mana_theme::color_to_hsla(pal.border, Some(0.35)),
      );
      s.set(s.at.overflow_x, OVERFLOW_SCROLL);
      // A vertical wheel scrolls the page, not the code sideways.
      if let Some(restrict) = s.at.restrict_scroll {
         s.set(restrict, 1);
      }
      // Lines keep their own width instead of stretching to the box's, so a
      // long one leaves the box something to scroll.
      s.set(s.at.align_items, ALIGN_START);
      if monospace {
         set_mono_font(s, 12.5, 18.0);
      }
   });
   Some(box_div)
}

fn build_code_box(
   msym: &ModalSymbols,
   box_id: &str,
   text: &str,
   monospace: bool,
   do_highlight: bool,
) -> Option<RawDiv> {
   let (plain, syntax) = code_colors();
   let mut box_div = code_frame(msym, box_id, monospace)?;
   let mut key = 0;
   let span = |text: &str, argb: u32, key: &mut u64| mono_div(code_text(text, key)?, argb);

   let is_json = do_highlight && highlight::looks_like_json(text);
   for (idx, line) in text.split('\n').enumerate() {
      let line = line.strip_suffix('\r').unwrap_or(line);
      if line.is_empty() {
         if let Some(sp) = span(" ", plain, &mut key) {
            box_div = gpui::push_div(box_div, sp);
         }
         continue;
      }
      if do_highlight && idx < MAX_HIGHLIGHT_LINES {
         let Some(mut row) = gpui::h_row(0.0, false) else {
            continue;
         };
         gpui::style_div(&mut row, |s| {
            s.set(s.at.white_space, WHITE_SPACE_NOWRAP);
            s.set(s.at.flex_wrap, FLEX_NOWRAP);
         });
         let spans = if is_json {
            coalesce(highlight::json(line).into_iter().map(|(kind, tok)| {
               let color = match kind {
                  JsonKind::Key => syntax.key,
                  JsonKind::String => syntax.string,
                  JsonKind::Number => syntax.number,
                  JsonKind::Bool => syntax.bool_,
                  JsonKind::Null => syntax.null,
                  JsonKind::Punctuation => syntax.punct,
                  JsonKind::Plain => plain,
               };
               (color, tok)
            }))
         } else {
            coalesce(
               highlight::js(line)
                  .into_iter()
                  .map(|(kind, tok)| (js_color(kind, syntax, plain), tok)),
            )
         };
         for (color, text) in &spans {
            if let Some(span) = span(text, *color, &mut key) {
               row = gpui::push_div(row, span);
            }
         }
         box_div = gpui::push_div(box_div, row);
      } else if monospace {
         if let Some(span) = span(line, plain, &mut key) {
            box_div = gpui::push_div(box_div, span);
         }
      } else if let Some(div) =
         code_text(line, &mut key).and_then(|any| plain_div(any, Some(plain), 13.0))
      {
         box_div = gpui::push_div(box_div, div);
      }
   }
   Some(box_div)
}

fn push_code_box(mut parent: RawDiv, code: RawDiv, id: &str, page: u64, key: u64) -> RawDiv {
   if crate::selectable::ready() {
      let mut region = crate::selectable::code_box(code, id, page, key);
      gpui::push_any(&mut parent, &mut region);
      parent
   } else {
      gpui::push_div(parent, code)
   }
}

/// What a tab stands for in drawn code, which has no tab stops.
const TAB: &str = "    ";

/// Code split into lines of JavaScript tokens, once, since a preview draws
/// anew every frame and tokenizing the whole plugin each time slows it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct CodeLines {
   /// Each line as written, for placing the caret.
   text:   Vec<String>,
   /// Each line's tokens, tabs drawn as [`TAB`], neighbors of a kind joined.
   tokens: Vec<Vec<(Kind, String)>>,
}

impl CodeLines {
   /// The whole text is tokenized at once, so a comment or template string
   /// spanning lines keeps its color.
   fn of(code: &str) -> Self {
      let code = code.replace("\r\n", "\n");
      let mut tokens: Vec<Vec<(Kind, String)>> = vec![Vec::new()];
      for (kind, token) in highlight::js(&code) {
         for (idx, piece) in token.split('\n').enumerate() {
            if idx > 0 {
               tokens.push(Vec::new());
            }
            let Some(line) = tokens.last_mut().filter(|_| !piece.is_empty()) else {
               continue;
            };
            let piece = piece.replace('\t', TAB);
            match line.last_mut() {
               Some((last, text)) if *last == kind => text.push_str(&piece),
               _ => line.push((kind, piece)),
            }
         }
      }
      Self {
         text: code.split('\n').map(str::to_owned).collect(),
         tokens,
      }
   }
}

/// Where a caret under `column` of `line` goes, counting tabs as [`TAB`].
fn caret_indent(line: &str, column: usize) -> usize {
   line
      .chars()
      .take(column.saturating_sub(1))
      .map(|c| if c == '\t' { TAB.len() } else { 1 })
      .sum()
}

/// Plugin `code` numbered from line `first` and colored as JavaScript, with a
/// caret under `caret`'s line and column.
fn numbered_code_box(
   msym: &ModalSymbols,
   box_id: &str,
   first: usize,
   code: &CodeLines,
   caret: Option<(usize, usize)>,
) -> Option<RawDiv> {
   let (plain, syntax) = code_colors();
   let mut box_div = code_frame(msym, box_id, true)?;
   let width = (first + code.tokens.len()).saturating_sub(1).to_string().len();
   for (idx, spans) in code.tokens.iter().enumerate() {
      let number = first + idx;
      let failing = caret.filter(|&(line, _)| line == number);
      let Some(mut row) = gpui::h_row(0.0, false) else {
         continue;
      };
      gpui::style_div(&mut row, |s| {
         s.set(s.at.white_space, WHITE_SPACE_NOWRAP);
         s.set(s.at.flex_wrap, FLEX_NOWRAP);
      });
      let gutter_color = if failing.is_some() {
         col_error()
      } else {
         col_muted()
      };
      if let Some(gutter) = mono_span(&format!("{number:>width$}  "), gutter_color) {
         row = gpui::push_div(row, gutter);
      }
      if idx < MAX_HIGHLIGHT_LINES {
         for (kind, text) in spans {
            if let Some(span) = mono_span(text, js_color(*kind, syntax, plain)) {
               row = gpui::push_div(row, span);
            }
         }
      } else {
         let text: String = spans.iter().map(|(_, text)| text.as_str()).collect();
         if let Some(span) = mono_span(&text, plain) {
            row = gpui::push_div(row, span);
         }
      }
      box_div = gpui::push_div(box_div, row);
      if let Some((_, column)) = failing {
         let line = code.text.get(idx).map_or("", String::as_str);
         let pad = width + 2 + caret_indent(line, column);
         if let Some(mark) = mono_span(&format!("{:pad$}^", ""), col_error()) {
            box_div = gpui::push_div(box_div, mark);
         }
      }
   }
   Some(box_div)
}

/// [`build_page_body`] for a caller outside a modal, such as a floating
/// panel, with `page` from [`page_outside_modal`].
///
/// # Safety
///
/// Called during a GPUI render with its live `window` and `app` pointers.
pub unsafe fn draw_page_body(
   spec: &PageModalSpec,
   page: u64,
   width: BodyWidth,
   window: *mut c_void,
   app: *mut c_void,
) -> Option<RawDiv> {
   let _scope = scope_actions(page);
   gpui::with_app(app, || {
      build_page_body(MODAL_SYM.get()?, spec, page, width, window, app, true)
   })
}

/// `root`'s nodes drawn outside a body, in a floating panel's header,
/// reporting through `on_event` like the body's own.
///
/// # Safety
///
/// Called during a GPUI render with its live `window` and `app` pointers.
pub unsafe fn draw_page_nodes(
   root: &PageNode,
   page: u64,
   on_event: &Arc<dyn Fn(PageEvent) + Send + Sync>,
   width: BodyWidth,
   window: *mut c_void,
   app: *mut c_void,
) -> Option<RawDiv> {
   let _scope = scope_actions(page);
   let tree = Tree {
      msym: MODAL_SYM.get()?,
      page,
      section: HEADER_SECTION,
      on_event,
      width,
      window,
      app,
      compact: true,
      interactive: true,
      listing: Listing::Off,
   };
   gpui::with_app(app, || tree.build(root))
}

/// `root`'s nodes drawn over the account row, for wasm page `page`.
///
/// # Safety
///
/// Called during a GPUI render with its live `app` pointer.
pub unsafe fn draw_user_panel(
   root: &PageNode,
   page: u64,
   on_event: &Arc<dyn Fn(PageEvent) + Send + Sync>,
   app: *mut c_void,
) -> Option<RawDiv> {
   begin_panel_actions(page);
   let page = page_outside_modal(page);
   let _scope = scope_actions(page);
   // The render is not handed its window, which is the workspace's. One that
   // renders nothing now is another, and GPUI panics when that is asked for a
   // frame.
   #[cfg(x86_desktop)]
   let window = {
      let window = last_window();
      // SAFETY: on the UI thread, with the window of a live workspace or null.
      let renders = unsafe { crate::redraw::read_current_view(window) }.is_some();
      if renders { window } else { ptr::null_mut() }
   };
   #[cfg(not(x86_desktop))]
   let window = ptr::null_mut();
   let tree = Tree {
      msym: MODAL_SYM.get()?,
      page,
      section: 0,
      on_event,
      width: BodyWidth::Fitted(0.0),
      window,
      app,
      compact: false,
      interactive: true,
      listing: Listing::Off,
   };
   let mut drawn = tree.build(root)?;
   over::listen(&mut drawn, page, root.key);
   Some(drawn)
}

/// Whether [`draw_user_panel`] and [`draw_box_nodes`] can draw anything.
pub fn draws_nodes() -> bool {
   MODAL_SYM.get().is_some()
}

/// Whether what lies over the page, shows under the pointer, moves, is a bar
/// or tells of its end can be drawn, by its [`phoenix_runtime::PageControl`].
pub fn draws_extra(control: phoenix_runtime::PageControl) -> bool {
   use phoenix_runtime::PageControl;
   match control {
      PageControl::Layer => true,
      PageControl::Floating => crate::deferred::ready() && listens(),
      PageControl::HoverShown => over::ready() && gpui::supports_hover_style(),
      PageControl::Motion => ANIMATION_FRAME.get().is_some(),
      PageControl::SliderBar => bar::ready(),
      PageControl::ScrollEnd => crate::scrolling::ready(),
      _ => false,
   }
}

/// `root`'s nodes drawn in a box of Discord's own, as wasm page `page`.
///
/// # Safety
///
/// Called while GPUI renders or lays out, with its live `window` and `app`.
pub unsafe fn draw_box_nodes(
   root: &PageNode,
   page: u64,
   on_event: &Arc<dyn Fn(PageEvent) + Send + Sync>,
   window: *mut c_void,
   app: *mut c_void,
) -> Option<RawDiv> {
   /// What a slider in one spans.
   const WIDTH: f32 = 400.0;
   let page = page_outside_modal(page);
   let _scope = scope_actions(page);
   let tree = Tree {
      msym: MODAL_SYM.get()?,
      page,
      section: 0,
      on_event,
      width: BodyWidth::Fitted(WIDTH),
      window,
      app,
      compact: false,
      interactive: true,
      listing: Listing::Off,
   };
   gpui::with_app(app, || tree.build(root))
}

/// The header's tree, told apart from the body's: both are drawn for the one
/// page, and a track is named by the section it is in.
const HEADER_SECTION: usize = usize::MAX;

#[expect(clippy::too_many_lines, reason = "one arm per section kind")]
fn build_page_body(
   msym: &ModalSymbols,
   spec: &PageModalSpec,
   page: u64,
   // How wide the body is drawn, which a slider's track maps a drag to.
   width: BodyWidth,
   window: *mut c_void,
   app: *mut c_void,
   interactive: bool,
) -> Option<RawDiv> {
   let mut body = gpui::v_stack(14.0)?;
   gpui::style_div(&mut body, |s| s.length(s.at.size[0], W_FULL));
   // The body above the settings, which `body` is once they start.
   let mut above: Option<RawDiv> = None;
   // The body around the open card, which `body` is while one is open.
   let mut outer: Option<RawDiv> = None;
   for (sec_idx, section) in spec.sections.iter().enumerate() {
      let frame = spec.frames.get(sec_idx).copied().unwrap_or_default();
      // A greyed out one is drawn into a box of its own first.
      let (section, around) = match section {
         ModalSection::Off(section) => {
            let own = std::mem::replace(&mut body, gpui::v_stack(0.0)?);
            (&**section, Some(own))
         },
         section => (section, None),
      };
      match section {
         ModalSection::Warning { title, text } => {
            body = push_section(body, warning_box(title, text)?, frame);
         },
         ModalSection::Settings => {
            body = gpui::push_div(body, section_title("Settings", "", 16.0)?);
            if above.is_none() {
               let mut settings = gpui::v_stack(settings_gap(&spec.sections))?;
               gpui::style_div(&mut settings, |s| s.length(s.at.size[0], W_FULL));
               above = Some(std::mem::replace(&mut body, settings));
            }
         },
         ModalSection::SettingAction {
            label,
            description,
            button,
         } => {
            let control = push_modal_button(
               gpui::h_row(0.0, false)?,
               &format!("sunbird-setting-{sec_idx}"),
               &button.label,
               if button.danger {
                  BtnVariant::Critical
               } else {
                  BtnVariant::Secondary
               },
               BtnSize::Small,
               ModalAction::PageButton(Arc::clone(&button.on_press)),
            );
            body = gpui::push_div(body, setting_row(label, description.as_deref(), control)?);
         },
         ModalSection::Secret {
            field,
            description,
            set,
            editor,
         } => {
            let control = secret_control(page, &field.key, *set, editor.as_deref(), app, window)?;
            body = gpui::push_div(
               body,
               setting_row(&field.title, description.as_deref(), control)?,
            );
         },
         ModalSection::Buttons { title, buttons } => {
            let mut block = titled_block(8.0, None, title.as_deref())?;
            let mut row = gpui::h_row(8.0, frame.align == SectionAlign::Spread)?;
            gpui::style_div(&mut row, |s| s.set(s.at.flex_wrap, FLEX_WRAP));
            block = gpui::push_div(block, button_row(row, sec_idx, buttons));
            body = push_section(body, block, frame);
         },
         ModalSection::Line { text, buttons } => {
            let mut line = gpui::h_row(12.0, true)?;
            gpui::style_div(&mut line, |s| {
               s.length(s.at.size[0], W_FULL);
               s.lengths(&s.at.padding, gpui_px(8.0));
            });
            let mut words = gpui::markup_div(
               &*crate::markup::prepare_dialog(text)?,
               &phoenix_runtime::MarkupLook::default(),
               None,
            )?;
            gpui::style_div(&mut words, |s| s.length(s.at.min_size[0], gpui_px(0.0)));
            line = gpui::push_div(line, words);
            let mut row = gpui::h_row(8.0, false)?;
            gpui::style_div(&mut row, |s| s.float(s.at.flex_shrink, 0.0));
            line = gpui::push_div(line, button_row(row, sec_idx, buttons));
            body = push_section(body, line, frame);
         },
         ModalSection::Tags(tags) => {
            body = push_section(body, tag_row(tags)?, frame);
         },
         ModalSection::Links { buttons, icons } => {
            let mut line = gpui::h_row(8.0, true)?;
            gpui::style_div(&mut line, |s| s.length(s.at.size[0], W_FULL));
            line = gpui::push_div(line, button_row(gpui::h_row(8.0, false)?, sec_idx, buttons));
            line = gpui::push_div(line, link_icons(sec_idx, icons)?);
            body = push_section(body, line, frame);
         },
         ModalSection::Off(_)
         | ModalSection::Footer(_)
         | ModalSection::Dialog { .. }
         | ModalSection::Head { .. } => {},
         ModalSection::RoleDetails(details) => {
            body = gpui::push_div(body, crate::role_details::draw(details)?);
         },
         ModalSection::Track {
            title,
            readout,
            values,
            range,
            scale,
            on_slide,
         } => {
            let row = slider_row(&SliderRow {
               page,
               section: sec_idx,
               node: 0,
               title: title.as_deref(),
               readout: readout.as_deref(),
               values: *values,
               shape: scale.shape(*range),
               scale: *scale,
               width: width.within(frame.max_width),
               on_slide,
            })?;
            body = push_section(body, row, frame);
         },
         ModalSection::Text { title, text } => {
            let mut block = titled_block(6.0, None, title.as_deref())?;
            for line in text.lines() {
               if let Some(d) = plain_text_div(line, None, 13.5) {
                  block = gpui::push_div(block, d);
               }
            }
            body = push_section(body, block, frame);
         },
         ModalSection::Card { title, text } => {
            let around = match outer.take() {
               Some(around) => gpui::push_div(around, body),
               None => body,
            };
            outer = Some(around);
            body = if title.is_empty() && text.is_empty() {
               plain_card()?
            } else {
               gpui::push_div(card()?, section_title(title, text, 19.0)?)
            };
         },
         ModalSection::Heading { title, text } => {
            body = gpui::push_div(body, section_title(title, text, 16.0)?);
         },
         ModalSection::Notice {
            title,
            text,
            danger,
         } => {
            let mut block = gpui::v_stack(6.0)?;
            let pal = crate::mana_theme::sunbird_palette();
            gpui::style_div(&mut block, |s| {
               s.length(s.at.size[0], W_FULL);
               s.lengths(&s.at.padding, gpui_px(12.0));
               s.lengths(&s.at.corner_radii, gpui_px(8.0));
               s.lengths(&s.at.border_widths, gpui_px(1.0));
               if *danger {
                  s.solid_background(crate::mana_theme::color_to_hsla(pal.danger, Some(0.10)));
                  s.hsla(
                     s.at.border_color,
                     crate::mana_theme::color_to_hsla(pal.danger, Some(0.42)),
                  );
               } else {
                  s.solid_background(crate::mana_theme::color_to_hsla(pal.text, Some(0.03)));
                  s.hsla(
                     s.at.border_color,
                     crate::mana_theme::color_to_hsla(pal.border, Some(0.24)),
                  );
               }
            });
            let title_color = danger.then_some(crate::mana_theme::color_to_argb(pal.danger));
            if !title.is_empty()
               && let Some(heading) = plain_text_div(title, title_color, 14.0)
            {
               block = gpui::push_div(block, heading);
            }
            for line in text.lines() {
               if let Some(paragraph) = plain_text_div(line, None, 13.5) {
                  block = gpui::push_div(block, paragraph);
               }
            }
            body = push_section(body, block, frame);
         },
         ModalSection::Code {
            title,
            text,
            monospace,
            highlight,
         } => {
            let mut block = titled_block(6.0, None, title.as_deref())?;
            let id = format!("sunbird-code-{sec_idx}");
            if let Some(code_box) = build_code_box(msym, &id, text, *monospace, *highlight) {
               block = push_code_box(block, code_box, &id, page, sec_idx as u64);
            }
            body = push_section(body, block, frame);
         },
         ModalSection::Switch {
            id,
            label,
            description,
            checked,
            on_toggle,
         } => {
            let action = register_modal_action(ModalAction::Switch(Arc::clone(on_toggle)));
            if let Some(mut row) = gpui::build_raw_switch(
               id,
               label,
               description.as_deref(),
               *checked,
               &raw const MODAL_SWITCH_VTBL,
               action,
            ) {
               crate::floating_panels::leave_press_to_control(&mut row);
               body = push_section(body, row, frame);
            }
         },
         ModalSection::Select {
            id,
            label,
            description,
            chosen,
            open,
            menu,
            checks,
            search,
            toggle,
            options,
         } => {
            let mut block = if above.is_some() {
               setting_block(label, description.as_deref())?
            } else {
               titled_block(6.0, Some(label), description.as_deref())?
            };
            crate::floating_panels::leave_press_to_control(&mut block);
            let select = Select {
               id,
               chosen,
               open: *open || (*menu).is_some_and(select_open),
               checks: *checks,
               toggle,
               options,
               values: None,
            };
            let block = match search {
               Some(placeholder) => {
                  select.push_searched(block, &search_select::Search {
                     placeholder,
                     window,
                     app,
                  })?
               },
               None => select.push(block, above.is_some()),
            };
            body = push_section(body, block, frame);
         },
         ModalSection::Keybind {
            label,
            description,
            keys,
            recording,
            on_edit,
            on_reset,
         } => {
            let keybind = Keybind {
               id: sec_idx,
               keys,
               recording: *recording,
               on_edit,
               on_reset: on_reset.as_ref(),
            };
            let field = gpui::push_div(setting_column(0.5)?, keybind.build()?);
            body = gpui::push_div(body, setting_row(label, description.as_deref(), field)?);
         },
         ModalSection::Field {
            id,
            label,
            description,
            initial,
            placeholder,
            multiline,
            on_change,
            ..
         } => {
            let field = PageFieldSpec {
               id,
               initial,
               placeholder: gpui::intern_str(placeholder),
               multiline: *multiline,
               set: 0,
               focus: 0,
               keys: None,
               on_change,
            };
            let block = if above.is_some() {
               setting_block(label, description.as_deref())?
            } else {
               titled_block(6.0, Some(label), description.as_deref())?
            };
            body = push_section(body, field_block(window, app, block, &field)?, frame);
         },
         ModalSection::Tree {
            label,
            page,
            root,
            on_event,
         } => {
            let tree = Tree {
               msym,
               page: *page,
               section: sec_idx,
               on_event,
               width: width.within(frame.max_width),
               window,
               app,
               compact: false,
               interactive,
               listing: Listing::Off,
            };
            if let Some(mut div) = tree.build(root) {
               if let Some((title, description)) = label {
                  div = gpui::push_div(setting_block(title, description.as_deref())?, div);
               }
               body = push_section(body, div, frame);
            }
         },
      }
      if let Some(around) = around {
         body = gpui::push_div(around, greyed_out(body)?);
      }
   }
   for around in [outer, above].into_iter().flatten() {
      body = gpui::push_div(around, body);
   }
   Some(body)
}

/// `row` with `buttons` in it, the row's own presses theirs.
fn button_row(mut row: RawDiv, sec_idx: usize, buttons: &[ModalButton]) -> RawDiv {
   for (btn_idx, b) in buttons.iter().enumerate() {
      let style = if b.danger {
         ButtonStyle::Danger
      } else if b.primary {
         ButtonStyle::Primary
      } else {
         ButtonStyle::Secondary
      };
      let size = b.size.unwrap_or(BtnSize::Small);
      let drawn = b.icon.as_ref().and_then(|icon| {
         icon_button(
            &b.label,
            Some(icon),
            style,
            Some(size),
            false,
            false,
            Arc::clone(&b.on_press),
         )
      });
      row = if let Some(btn) = drawn {
         gpui::push_div(row, btn)
      } else {
         let variant = b.look.unwrap_or(match style {
            ButtonStyle::Danger => BtnVariant::Critical,
            ButtonStyle::Primary => BtnVariant::Primary,
            _ => BtnVariant::Secondary,
         });
         push_modal_button(
            row,
            &format!("sunbird-modal-btn-{sec_idx}-{btn_idx}"),
            &b.label,
            variant,
            size,
            ModalAction::PageButton(Arc::clone(&b.on_press)),
         )
      };
   }
   crate::floating_panels::leave_press_to_control(&mut row);
   row
}

/// Equicord's space between settings, or the smaller one of its lists of
/// cards.
fn settings_gap(sections: &[ModalSection]) -> f32 {
   let plain = |section: &ModalSection| matches!(section, ModalSection::Card { title, text } if title.is_empty() && text.is_empty());
   if sections.iter().any(plain) {
      16.0
   } else {
      20.0
   }
}

/// `section` faded, under a cover that takes its presses.
fn greyed_out(mut section: RawDiv) -> Option<RawDiv> {
   gpui::style_div(&mut section, |s| {
      s.length(s.at.size[0], W_FULL);
      s.float(s.at.opacity, DISABLED_OPACITY);
   });
   let mut cover = gpui::raw_div()?;
   gpui::style_div(&mut cover, |s| {
      s.set(s.at.position, POSITION_ABSOLUTE);
      s.lengths(&s.at.inset, gpui_px(0.0));
   });
   swallow_presses(&mut cover);
   // The cover goes over all of it from a box of the same size.
   let mut wrap = gpui::raw_div()?;
   gpui::style_div(&mut wrap, |s| s.length(s.at.size[0], W_FULL));
   Some(gpui::push_div(gpui::push_div(wrap, section), cover))
}

/// Equicord's `Notice.Warning`: a yellow box with a warning sign before its
/// words.
fn warning_box(title: &str, text: &str) -> Option<RawDiv> {
   const ICON: &str = "icons/Warning.svg";
   let mut row = gpui::h_row(8.0, false)?;
   gpui::style_div(&mut row, |s| {
      s.length(s.at.size[0], W_FULL);
      s.lengths(&s.at.padding, gpui_px(8.0));
      s.lengths(&s.at.corner_radii, gpui_px(8.0));
      s.lengths(&s.at.border_widths, gpui_px(1.0));
      s.set(s.at.align_items, align_items(Align::Start));
      s.solid_background(feedback("background-feedback-warning", 0.16));
      s.hsla(s.at.border_color, feedback("icon-feedback-warning", 1.0));
   });
   if let Some(mut icon) =
      gpui::svg_any(ICON, gpui_px(20.0), feedback("icon-feedback-warning", 1.0))
   {
      gpui::push_any(&mut row, &mut icon);
   }
   let mut words = gpui::v_stack(8.0)?;
   gpui::style_div(&mut words, |s| {
      s.length(s.at.min_size[0], gpui_px(0.0));
      s.float(s.at.flex_shrink, 1.0);
   });
   for line in std::iter::once(title)
      .chain(text.lines())
      .filter(|line| !line.is_empty())
   {
      words = gpui::push_div(words, gpui::text_line(line, over_dialog(1.0), 14.0, Some(500.0))?);
   }
   Some(gpui::push_div(row, words))
}

/// The theme's warning color `name`, or Discord's yellow at `alpha`.
fn feedback(name: &str, alpha: f32) -> [f32; 4] {
   const YELLOW: [f32; 3] = [0.105, 0.78, 0.45];
   crate::mana_theme::read_token(name).map_or_else(
      || [YELLOW[0], YELLOW[1], YELLOW[2], alpha],
      |color| crate::mana_theme::color_to_hsla(color, None),
   )
}

/// An untitled [`ModalSection::Card`]'s box, Equicord's `Card`.
fn plain_card() -> Option<RawDiv> {
   let mut card = gpui::v_stack(16.0)?;
   gpui::style_div(&mut card, |s| {
      s.length(s.at.size[0], W_FULL);
      s.lengths(&s.at.padding, gpui_px(16.0));
      s.lengths(&s.at.corner_radii, gpui_px(8.0));
      s.lengths(&s.at.border_widths, gpui_px(1.0));
      let border =
         crate::mana_theme::color_to_hsla(crate::mana_theme::sunbird_palette().border, None);
      s.hsla(s.at.border_color, border);
      if let Some(fill) = crate::mana_theme::read_token("card-background-default") {
         s.solid_background(crate::mana_theme::color_to_hsla(fill, None));
      }
   });
   Some(card)
}

/// A [`ModalSection::Card`]'s box.
fn card() -> Option<RawDiv> {
   let mut card = gpui::v_stack(14.0)?;
   gpui::style_div(&mut card, |s| {
      s.length(s.at.size[0], W_FULL);
      s.lengths(&s.at.padding, gpui_px(8.0));
      s.lengths(&s.at.corner_radii, gpui_px(3.0));
      s.length(s.at.border_widths[3], gpui_px(3.0));
      let bar = crate::mana_theme::color_to_hsla(crate::mana_theme::sunbird_palette().text, None);
      s.hsla(s.at.border_color, bar);
   });
   Some(card)
}

/// A page's title over what it holds, as Equicord's settings tabs draw theirs.
pub fn page_title(title: &str) -> Option<RawDiv> {
   if title.trim().is_empty() {
      return None;
   }
   let mut heading = plain_text_div(title, None, 20.0)?;
   gpui::style_div(&mut heading, |s| {
      if let Some(weight) = s.at.font_weight {
         s.float(weight, 700.0);
      }
      s.length(s.at.line_height, gpui_px(26.0));
      s.length(s.at.margin[2], gpui_px(16.0));
   });
   Some(heading)
}

/// A card's or heading's title over what it is for.
fn section_title(title: &str, text: &str, font_px: f32) -> Option<RawDiv> {
   let mut block = gpui::v_stack(5.0)?;
   let mut heading = plain_text_div(title, None, font_px)?;
   gpui::style_div(&mut heading, |s| {
      if let Some(weight) = s.at.font_weight {
         s.float(weight, if font_px > 16.0 { 600.0 } else { 500.0 });
      }
   });
   block = gpui::push_div(block, heading);
   let mut lines = text.lines().filter(|line| !line.is_empty()).peekable();
   if lines.peek().is_none() {
      return Some(block);
   }
   let mut paragraphs = gpui::v_stack(8.0)?;
   for line in lines {
      paragraphs = gpui::push_div(paragraphs, plain_text_div(line, None, 14.0)?);
   }
   Some(gpui::push_div(block, paragraphs))
}

/// A setting's name and description, for its control to go under at full
/// width as Equicord's does.
fn setting_block(label: &str, description: Option<&str>) -> Option<RawDiv> {
   let mut block = gpui::v_stack(8.0)?;
   gpui::style_div(&mut block, |s| s.length(s.at.size[0], W_FULL));
   let mut text = gpui::v_stack(4.0)?;
   let mut title = plain_text_div(label, None, 16.0)?;
   gpui::style_div(&mut title, |s| {
      if let Some(weight) = s.at.font_weight {
         s.float(weight, 500.0);
      }
   });
   text = gpui::push_div(text, title);
   for line in description
      .unwrap_or_default()
      .lines()
      .filter(|line| !line.is_empty())
   {
      text = gpui::push_div(text, plain_text_div(line, None, 14.0)?);
   }
   Some(gpui::push_div(block, text))
}

fn setting_column(width: f32) -> Option<RawDiv> {
   let mut column = gpui::v_stack(6.0)?;
   gpui::style_div(&mut column, |s| {
      s.length(s.at.size[0], gpui::fraction(width));
   });
   Some(column)
}

fn setting_row(label: &str, description: Option<&str>, mut control: RawDiv) -> Option<RawDiv> {
   let mut row = gpui::h_row(16.0, true)?;
   gpui::style_div(&mut row, |s| s.length(s.at.size[0], W_FULL));
   let mut text = gpui::text_block(label, description.unwrap_or_default())?;
   gpui::style_div(&mut text, |s| s.length(s.at.min_size[0], gpui_px(0.0)));
   gpui::style_div(&mut control, |s| s.float(s.at.flex_shrink, 0.0));
   Some(gpui::push_div(gpui::push_div(row, text), control))
}

fn secret_control(
   page: u64,
   key: &str,
   set: bool,
   editor: Option<&AtomicBool>,
   app: *mut c_void,
   window: *mut c_void,
) -> Option<RawDiv> {
   let mut row = gpui::h_row(10.0, false)?;
   let button = |row, label, variant, action| {
      push_modal_button(
         row,
         &format!("sunbird-secret-{key}-{label}"),
         label,
         variant,
         BtnSize::Small,
         ModalAction::Secret(page, key.to_owned(), action),
      )
   };
   if let Some(pending) = editor {
      if let Some(input) = masked_input(app, window, pending) {
         row = gpui::push_div(row, input);
         row = button(row, "Save", BtnVariant::Primary, SecretAction::Save);
      } else {
         row = gpui::push_div(
            row,
            plain_text_div("Input unavailable", Some(col_error()), 13.0)?,
         );
      }
      row = button(row, "Cancel", BtnVariant::Secondary, SecretAction::Cancel);
   } else {
      row = gpui::push_div(
         row,
         plain_text_div(if set { "Set" } else { "Not set" }, Some(col_muted()), 14.0)?,
      );
      row = button(row, "Edit", BtnVariant::Secondary, SecretAction::Edit);
   }
   if set {
      row = button(row, "Clear", BtnVariant::Critical, SecretAction::Clear);
   }
   Some(row)
}

/// Keep the native input for keyboard, paste and selection, but paint only a
/// mask. Neither the saved value nor a draft goes through page field callbacks.
fn masked_input(app: *mut c_void, window: *mut c_void, pending: &AtomicBool) -> Option<RawDiv> {
   let tf = FIELD_SYM.get()?;
   // SAFETY: called on the GPUI render thread with the live window and app.
   let entity = unsafe { ensure_field_entity(app, window, FieldSlot::Secret, "") }?;
   let blank = pending.swap(false, Ordering::AcqRel);
   if blank {
      // SAFETY: the private entity is live and not leased during this render.
      unsafe { set_field_text(app, window, &entity, "") };
   }
   let count = if blank {
      0
   } else {
      read_field(app, FieldSlot::Secret)?.chars().take(16).count()
   };
   let pal = crate::mana_theme::sunbird_palette();
   let mut field = gpui::h_row(0.0, false)?;
   gpui::style_div(&mut field, |s| {
      s.length(s.at.size[0], gpui_px(180.0));
      s.length(s.at.size[1], gpui_px(38.0));
      s.length(s.at.padding[3], gpui_px(10.0));
      s.lengths(&s.at.corner_radii, gpui_px(8.0));
      s.lengths(&s.at.border_widths, gpui_px(1.0));
      s.hsla(
         s.at.border_color,
         crate::mana_theme::color_to_hsla(pal.border, Some(0.7)),
      );
      s.solid_background(crate::mana_theme::color_to_hsla(pal.bg_code, Some(0.55)));
   });
   let hint = if count == 0 {
      plain_text_div("Enter a new value", Some(col_muted()), 14.0)?
   } else {
      plain_text_div(&"\u{2022}".repeat(count), None, 14.0)?
   };
   field = gpui::push_div(field, hint);
   let mut input = gpui::raw_div()?;
   gpui::style_div(&mut input, |s| {
      s.set(s.at.position, POSITION_ABSOLUTE);
      s.lengths(&s.at.inset, gpui_px(0.0));
      s.float(s.at.opacity, 0.0);
   });
   // SAFETY: this is the live, single-line entity initialized above.
   let mut element = unsafe { field_element(tf, entity, None, "") };
   gpui::push_any(&mut input, &mut element).then(|| gpui::push_div(field, input))
}

/// A [`ModalSection::Keybind`]'s box.
struct Keybind<'a> {
   id:        usize,
   keys:      &'a str,
   recording: bool,
   on_edit:   &'a OnPress,
   on_reset:  Option<&'a OnPress>,
}

impl Keybind<'_> {
   fn build(&self) -> Option<RawDiv> {
      let pal = crate::mana_theme::sunbird_palette();
      let mut field = gpui::h_row(8.0, true)?;
      gpui::style_div(&mut field, |s| {
         s.length(s.at.size[0], W_FULL);
         s.lengths(&s.at.padding, gpui_px(6.0));
         s.length(s.at.padding[3], gpui_px(14.0));
         s.lengths(&s.at.corner_radii, gpui_px(8.0));
         s.lengths(&s.at.border_widths, gpui_px(1.0));
         s.set(s.at.align_items, ALIGN_CENTER);
         s.solid_background(crate::mana_theme::color_to_hsla(pal.bg_code, Some(0.55)));
         let border = if self.recording {
            crate::mana_theme::color_to_hsla(pal.danger, Some(0.9))
         } else {
            crate::mana_theme::color_to_hsla(pal.border, Some(0.4))
         };
         s.hsla(s.at.border_color, border);
      });
      let (shown, color) = if self.recording {
         (
            "Recording...".to_owned(),
            Some(crate::mana_theme::color_to_argb(pal.danger)),
         )
      } else {
         (self.keys.to_uppercase(), None)
      };
      if let Some(text) = plain_text_div(&shown, color, 14.0) {
         field = gpui::push_div(field, text);
      }
      let mut buttons = gpui::h_row(8.0, false)?;
      if let Some(on_reset) = self.on_reset {
         buttons = push_modal_button(
            buttons,
            &format!("sunbird-keybind-{}-reset", self.id),
            "Reset",
            BtnVariant::Secondary,
            BtnSize::Small,
            ModalAction::PageButton(Arc::clone(on_reset)),
         );
      }
      let (label, variant) = if self.recording {
         ("Stop Recording", BtnVariant::Critical)
      } else {
         ("Edit Keybind", BtnVariant::Secondary)
      };
      buttons = push_modal_button(
         buttons,
         &format!("sunbird-keybind-{}-edit", self.id),
         label,
         variant,
         BtnSize::Small,
         ModalAction::PageButton(Arc::clone(self.on_edit)),
      );
      Some(gpui::push_div(field, buttons))
   }
}

/// Discord's own single select where this build has one, else Sunbird's
/// dropdown showing `chosen`, with its menu of `options` (label, whether
/// chosen, what picking it does) under it while `open`, checkmarks on chosen
/// options when `checks`, and `toggle` opening and closing it.
struct Select<'a> {
   id:      &'a str,
   chosen:  &'a str,
   open:    bool,
   checks:  bool,
   toggle:  &'a OnPress,
   options: &'a [(String, bool, OnPress)],
   values:  Option<&'a [&'a str]>,
}

impl Select<'_> {
   /// `div` picking option `at` when pressed, or opening and closing the menu.
   fn pressable(&self, mut div: RawDiv, at: Option<usize>) -> RawDiv {
      let press = at.map_or(self.toggle, |at| &self.options[at].2);
      let action = register_modal_action(ModalAction::PageButton(Arc::clone(press)));
      gpui::pointing(&mut div);
      if !listen_mouse_down(&mut div, (action + 1) as *mut u8, &MODAL_PRESS_VTBL)
         && !SELECT_UNPRESSABLE.swap(true, Ordering::Relaxed)
      {
         log::warn!("desktop modal: no mouse-down listener, selects can't be pressed");
      }
      div
   }

   /// `block` with the select at its end.
   fn push(&self, mut block: RawDiv, in_column: bool) -> RawDiv {
      let options = self.options;
      if !self.checks && gpui::supports_push_any() {
         let labels: Vec<&str> = options.iter().map(|(label, ..)| label.as_str()).collect();
         let picked = options.iter().position(|(_, chosen, _)| *chosen);
         let presses = options.iter().map(|(.., press)| Arc::clone(press)).collect();
         let fingerprint = self.values.map_or_else(
            || select_fingerprint(labels.iter().map(|&label| (label, label))),
            |values| select_fingerprint(values.iter().copied().zip(labels.iter().copied())),
         );
         let action = register_select_action(self.id, fingerprint, presses);
         if let Some(mut select) =
            gpui::native_select(self.id, &labels, picked, &raw const MODAL_SELECT_VTBL, action)
            && gpui::push_any(&mut block, &mut select)
         {
            return block;
         }
      }
      let labels: Vec<(&str, bool)> = options
         .iter()
         .map(|(label, chosen, _)| (label.as_str(), *chosen))
         .collect();
      if let Some((picker, menu)) =
         gpui::dropdown(self.chosen, self.open, &labels, self.checks, |div, at| {
            self.pressable(div, at)
         })
      {
         // The fallback dropdown normally takes half a page. A settings
         // row has already reserved just the control column for it.
         for mut part in std::iter::once(picker).chain(menu) {
            if in_column {
               gpui::style_div(&mut part, |s| s.length(s.at.size[0], W_FULL));
            }
            block = gpui::push_div(block, part);
         }
      }
      block
   }
}

/// The page selects whose Sunbird dropdown is open, by page and node key (or
/// section place for a JS page). Discord's own select keeps its menu open
/// itself.
static OPEN_SELECTS: Mutex<BTreeSet<(u64, u32)>> = Mutex::new(BTreeSet::new());

/// Opens or closes the fallback menu of the select at `at`, a page and the
/// place it draws in.
pub fn set_select_open(at: (u64, u32), open: bool) {
   let mut selects = OPEN_SELECTS.lock().unwrap_or_else(PoisonError::into_inner);
   if open {
      selects.insert(at);
   } else {
      selects.remove(&at);
   }
   drop(selects);
   force_redraw();
}

pub fn toggle_select(at: (u64, u32)) {
   set_select_open(at, !select_open(at));
}

/// Shuts the fallback menus open in `pages`, which a closed page or panel
/// drew, so a select drawn later under the same numbers opens shut.
pub fn forget_selects(pages: &[u64]) {
   OPEN_SELECTS
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .retain(|(page, _)| !pages.contains(page));
}

/// Shuts `owner`'s fallback menus at places `sections` no longer holds a
/// select in, so one put there by a later update opens shut.
pub fn keep_selects(owner: u64, sections: &[ModalSection]) {
   OPEN_SELECTS
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .retain(|&(page, at)| {
         page != owner
            || usize::try_from(at)
               .ok()
               .and_then(|at| sections.get(at))
               .is_some_and(|section| matches!(section, ModalSection::Select { .. }))
      });
}

fn select_open(at: (u64, u32)) -> bool {
   OPEN_SELECTS
      .lock()
      .unwrap_or_else(PoisonError::into_inner)
      .contains(&at)
}

/// `node` of wasm page `page`, a field or a slider, as a page `width` wide
/// draws it, for a menu.
pub fn menu_control(
   page: u64,
   node: &PageNode,
   width: f32,
   on_event: &Arc<dyn Fn(PageEvent) + Send + Sync>,
   window: *mut c_void,
   app: *mut c_void,
) -> Option<RawDiv> {
   Tree {
      msym: MODAL_SYM.get()?,
      page,
      section: 0,
      on_event,
      width: BodyWidth::Fitted(width),
      window,
      app,
      compact: false,
      interactive: true,
      listing: Listing::Off,
   }
   .build(node)
}

/// What drawing a wasm page's tree needs at every node.
#[derive(Clone, Copy)]
struct Tree<'a> {
   msym:     &'a ModalSymbols,
   page:     u64,
   /// Which section of the page the tree is, so a track in it is named apart
   /// from one in another tree of the same page.
   section:  usize,
   on_event: &'a Arc<dyn Fn(PageEvent) + Send + Sync>,
   /// What a range's track spans, as the body gave it.
   width:    BodyWidth,
   window:   *mut c_void,
   app:      *mut c_void,
   /// Drawn in a panel's header rather than a body, where Discord's own
   /// button is half again as tall as the line the collapse and close
   /// controls sit on: a button is drawn like those instead.
   compact:     bool,
   interactive: bool,
   /// Which part of a dialog the node is in, when that is laid out as one of
   /// Vencord's.
   listing:  Listing,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Listing {
   Off,
   /// The sides of the permission viewer's panes.
   List,
   Details,
}

/// A button of ours, since Discord's own `Button` has no icon field: a row
/// of the icon and the label drawn like the variant it asked for, or with no
/// `size` the compact glyph or short label a panel header's controls are,
/// whose line Discord's button is half again as tall as. None when nothing
/// can be drawn, and then the caller draws Discord's own button instead. A
/// disabled one takes no press.
fn icon_button(
   label: &str,
   icon: Option<&IconSpec>,
   style: ButtonStyle,
   size: Option<BtnSize>,
   active: bool,
   disabled: bool,
   on_press: OnPress,
) -> Option<RawDiv> {
   if !gpui::supports_push_any() {
      return None;
   }
   let path = icon.and_then(crate::icons::path);
   let pal = crate::mana_theme::sunbird_palette();
   let filled = size.is_some() && (active || matches!(style, ButtonStyle::Primary));
   let color = |color| crate::mana_theme::color_to_hsla(color, None);
   let text = match style {
      ButtonStyle::Danger if !filled => color(pal.danger),
      ButtonStyle::Primary if size.is_none() => color(pal.accent),
      // On the accent, Discord's own primary label is white.
      _ if filled => [0.0, 0.0, 1.0, 1.0],
      _ if size.is_none() => color(pal.text_muted),
      _ => color(pal.text),
   };
   let mut row = gpui::h_row(6.0, false)?;
   let icon_only = path.is_some() && (matches!(style, ButtonStyle::Icon) || label.is_empty());
   // The row is ours rather than Mana's, so each size carries its own.
   let (pad_x, pad_y, glyph_px, label_px) = match (size, icon_only) {
      (None, _) => (4.0, 0.0, 16.0, 15.0),
      (Some(BtnSize::Small), false) => (12.0, 6.0, 16.0, 13.0),
      (Some(BtnSize::Small), true) => (8.0, 6.0, 16.0, 13.0),
      (Some(BtnSize::Medium), false) => (16.0, 9.0, 18.0, 14.0),
      (Some(BtnSize::Medium), true) => (10.0, 9.0, 18.0, 14.0),
   };
   // A panel's header keeps one size.
   let zoom = if size.is_some() {
      crate::headers::zoom_px(1.0)
   } else {
      1.0
   };
   gpui::style_div(&mut row, |s| {
      if size.is_some() && style == ButtonStyle::Pill && path.is_none() {
         s.pad_xy(8.0, 0.0);
         s.length(s.at.min_size[0], gpui_px(30.0));
         s.length(s.at.size[1], gpui_px(30.0));
         s.set(s.at.justify_content, JUSTIFY_CENTER);
      } else {
         s.pad_xy(pad_x, pad_y);
      }
      s.float(s.at.flex_shrink, 0.0);
      if disabled {
         s.float(s.at.opacity, 0.5);
      }
      if size.is_none() {
         return;
      }
      s.lengths(
         &s.at.corner_radii,
         gpui_px(if matches!(style, ButtonStyle::Pill) { 999.0 } else { 6.0 }),
      );
      if filled {
         s.solid_background(color(pal.accent));
      } else if !matches!(style, ButtonStyle::Ghost | ButtonStyle::Icon) {
         // Not `bg_code`: a panel's card is already that, and a button
         // the same colour as what it sits on reads as no button at all.
         s.solid_background(crate::mana_theme::color_to_hsla(pal.border, Some(0.45)));
         s.lengths(&s.at.border_widths, gpui_px(1.0));
         s.hsla(
            s.at.border_color,
            crate::mana_theme::color_to_hsla(pal.border, Some(0.85)),
         );
      }
   });
   match path {
      Some(path) => {
         let mut glyph = gpui::svg_any(path, gpui_px(glyph_px * zoom), text)?;
         if !gpui::push_any(&mut row, &mut glyph) {
            return None;
         }
      },
      None if size.is_some() && style != ButtonStyle::Pill => return None,
      None => {},
   }
   if !icon_only && let Some(line) = gpui::text_line(label, text, label_px * zoom, Some(500.0)) {
      row = gpui::push_div(row, line);
   }
   // Its own press: a panel that drags anywhere would otherwise follow the
   // pointer while one of its buttons is held.
   crate::floating_panels::leave_press_to_control(&mut row);
   if disabled {
      return Some(row);
   }
   let action = register_modal_action(ModalAction::PageButton(on_press));
   gpui::pointing(&mut row);
   listen_mouse_down(&mut row, (action + 1) as *mut u8, &MODAL_PRESS_VTBL).then_some(row)
}

/// The text's color at `alpha`, which shades a dialog's background in every
/// theme, where a border's or a code block's color can match it.
/// Discord's theme color `name`, or the text color at `alpha` when the
/// theme can't be read.
fn theme_color(name: &str, alpha: f32) -> [f32; 4] {
   crate::mana_theme::read_token(name).map_or_else(
      || over_dialog(alpha),
      |color| crate::mana_theme::color_to_hsla(color, None),
   )
}

fn over_dialog(alpha: f32) -> [f32; 4] {
   crate::mana_theme::color_to_hsla(crate::mana_theme::sunbird_palette().text, Some(alpha))
}

impl Tree<'_> {
   fn id(&self, node: &PageNode) -> String {
      format!("sunbird-tree-{}-{}", self.page, node.key)
   }

   fn children(&self, mut div: RawDiv, node: &PageNode) -> RawDiv {
      let mut follows = false;
      for child in &node.children {
         let mut drawn = self.build(child);
         if child.extras.hover_shown {
            follows |= child.extras.layer.is_none();
            drawn = drawn.and_then(|drawn| self.under_pointer(node, child, drawn));
         }
         if let Some(drawn) = drawn {
            div = gpui::push_div(div, drawn);
         }
      }
      if follows {
         over::listen(&mut div, self.page, node.key);
      }
      div
   }

   #[cfg(x86_desktop)]
   fn hover_row(&self, node: &PageNode) -> Option<RawDiv> {
      let (content, actions) = node.children.split_first()?;
      let mut row = gpui::v_stack(0.0)?;
      gpui::style_div(&mut row, |s| {
         s.length(s.at.size[0], W_FULL);
         s.pad_xy(8.0, 6.0);
         s.float(s.at.flex_shrink, 0.0);
      });
      row = gpui::push_div(row, self.build(content)?);
      if actions.is_empty() {
         return Some(row);
      }
      let pal = crate::mana_theme::sunbird_palette();
      // Discord's message toolbar: a strip of icon buttons, each lit on
      // hover. Drawn from the dialog's own background and text, since a
      // theme's border colour can be anything.
      let mut tools = gpui::h_row(0.0, false)?;
      gpui::style_div(&mut tools, |s| {
         s.set(s.at.position, POSITION_ABSOLUTE);
         s.length(s.at.inset[0], gpui_px(6.0));
         s.length(s.at.inset[1], gpui_px(64.0));
         s.lengths(&s.at.padding, gpui_px(2.0));
         s.lengths(&s.at.corner_radii, gpui_px(8.0));
         s.solid_background(crate::mana_theme::color_to_hsla(pal.bg_surface, Some(1.0)));
         s.lengths(&s.at.border_widths, gpui_px(1.0));
         s.hsla(s.at.border_color, crate::mana_theme::color_to_hsla(pal.text, Some(0.08)));
      });
      for action in actions {
         let Some(button) = self.build(action) else {
            continue;
         };
         let mut cell = gpui::h_row(0.0, false)?;
         gpui::style_div(&mut cell, |s| {
            s.lengths(&s.at.corner_radii, gpui_px(6.0));
         });
         gpui::hover_style(&mut cell, &format!("{}-tool", self.id(action)), |s| {
            s.solid_background(crate::mana_theme::color_to_hsla(pal.text, Some(0.1)));
         });
         tools = gpui::push_div(tools, gpui::push_div(cell, button));
      }
      // Hover the whole row, including the controls, without fading its content.
      let mut layer = gpui::raw_div()?;
      gpui::style_div(&mut layer, |s| {
         s.set(s.at.position, POSITION_ABSOLUTE);
         s.lengths(&s.at.inset, gpui_px(0.0));
         s.lengths(&s.at.corner_radii, gpui_px(6.0));
         s.float(s.at.opacity, 0.0);
         s.solid_background(crate::mana_theme::color_to_hsla(pal.border, Some(0.22)));
      });
      gpui::hover_style(&mut layer, &self.id(node), |s| s.float(s.at.opacity, 1.0));
      Some(gpui::push_div(row, gpui::push_div(layer, tools)))
   }

   fn badged_image(&self, image: &PageNode, color: u32) -> Option<RawDiv> {
      let wrap = self.build(image)?;
      let mut ring = gpui::raw_div()?;
      let mut dot = gpui::raw_div()?;
      let bg = crate::mana_theme::sunbird_palette().bg_surface;
      gpui::style_div(&mut ring, |s| {
         s.set(s.at.position, POSITION_ABSOLUTE);
         s.lengths(&[s.at.inset[1], s.at.inset[2]], gpui_px(-1.0));
         s.lengths(&s.at.corner_radii, gpui_px(7.0));
         s.pad_xy(2.0, 2.0);
         s.solid_background(crate::mana_theme::color_to_hsla(bg, Some(1.0)));
      });
      gpui::style_div(&mut dot, |s| {
         s.lengths(&s.at.size, gpui_px(10.0));
         s.lengths(&s.at.corner_radii, gpui_px(5.0));
         s.solid_background(argb_to_hsla(0xFF00_0000 | color));
      });
      Some(gpui::push_div(wrap, gpui::push_div(ring, dot)))
   }

   /// `node` with what [`phoenix_runtime::NodeExtras`] puts around it.
   fn build(&self, node: &PageNode) -> Option<RawDiv> {
      let mut drawn = match node.extras.reveal {
         Some(reveal) => self.revealed(node, reveal)?,
         None => self.build_whole(node)?,
      };
      if let Some(motion) = &node.extras.motion {
         drawn = self.moved(node, motion, drawn)?;
      }
      match node.extras.layer {
         Some(layer) => self.layered(node, layer, drawn),
         None => Some(drawn),
      }
   }

   /// `node` with its tooltip, colors and lines.
   fn build_whole(&self, node: &PageNode) -> Option<RawDiv> {
      let drawn = match &node.extras.hover_color {
         Some(color) => self.recolored(node, color)?,
         None => self.build_lined(node)?,
      };
      match &node.extras.tooltip {
         // Around one that fills its parent the tooltip would shrink it.
         Some(tip) if !matches!(&node.kind, PageKind::Box(style) if style.fill) => {
            let id = format!("{}-tip", self.id(node));
            let mut tipped = crate::composer::buttons::with_tooltip(drawn, &id, tip)?;
            let mut wrap = gpui::raw_div()?;
            gpui::push_any(&mut wrap, &mut tipped).then_some(wrap)
         },
         _ => Some(drawn),
      }
   }

   /// `node` with the line [`phoenix_runtime::NodeExtras::underline`] asks for.
   fn build_lined(&self, node: &PageNode) -> Option<RawDiv> {
      let mut drawn = self.build_kind(node)?;
      if let Some(color) = &node.extras.underline {
         boxes::underline(&mut drawn, color);
      }
      Some(drawn)
   }

   #[expect(clippy::too_many_lines, reason = "one arm per node kind")]
   fn build_kind(&self, node: &PageNode) -> Option<RawDiv> {
      match &node.kind {
         PageKind::Row { gap, align, wrap } => {
            if let [image, badge] = node.children.as_slice()
               && matches!(image.kind, PageKind::Image { .. })
               && let PageKind::Badge { text, color: Some(color) } = &badge.kind
               && text.is_empty()
            {
               return self.badged_image(image, *color);
            }
            let mut row = gpui::h_row(gap.px(), false)?;
            gpui::style_div(&mut row, |s| {
               s.set(s.at.align_items, align_items(*align));
               s.set(s.at.flex_wrap, if *wrap { FLEX_WRAP } else { FLEX_NOWRAP });
            });
            Some(self.children(row, node))
         },
         PageKind::Column { gap, align } => {
            let mut column = gpui::v_stack(gap.px())?;
            gpui::style_div(&mut column, |s| {
               s.length(s.at.size[0], W_FULL);
               // Let text wrap in the space left by a row's trailing controls.
               s.length(s.at.min_size[0], gpui_px(0.0));
               s.set(s.at.align_items, align_items(*align));
            });
            Some(self.children(column, node))
         },
         PageKind::Scroll {
            max_height,
            columns,
         } => {
            // What a dialog as tall as Discord's tallest has between its header
            // and footer, so neither is pushed out of the window.
            let room = crate::floating_panels::window_height()
               .map_or(f32::MAX, |window| (window - SCROLL_CHROME).max(SCROLL_LEAST));
            let mut scroll = gpui::v_stack(8.0)?;
            // One that takes all of it is the dialog's own, which Discord
            // draws from edge to edge between two lines.
            let whole = self.listing == Listing::Off
               && !self.compact
               && max_height
                  .is_some_and(|height| u16::try_from(height).is_ok_and(|height| f32::from(height) >= room));
            gpui::style_div(&mut scroll, |s| {
               if whole {
                  let sides = |edges: [usize; 4]| [edges[1], edges[3]];
                  s.lengths(&sides(s.at.margin), gpui_px(-DIALOG_SIDE));
                  s.lengths(&sides(s.at.padding), gpui_px(DIALOG_SIDE));
                  s.length(s.at.margin[0], gpui_px(DIALOG_GAP));
                  s.lengths(
                     &[s.at.border_widths[0], s.at.border_widths[2]],
                     gpui_px(1.0),
                  );
                  s.hsla(s.at.border_color, over_dialog(0.1));
                  s.float(s.at.flex_shrink, 0.0);
               } else {
                  s.length(s.at.size[0], W_FULL);
               }
               if let Some(height) = max_height {
                  let height = f32::from(u16::try_from(*height).unwrap_or(u16::MAX));
                  s.length(s.at.max_size[1], gpui_px(height.min(room)));
                  s.set(s.at.overflow_y, OVERFLOW_SCROLL);
               }
            });
            if max_height.is_some() {
               let id = self.id(node);
               scroll = div_with_id(self.msym, scroll, &id);
               if let Some(margin) = node.extras.scroll_end
                  && crate::scrolling::at_end(
                     &mut scroll,
                     &id,
                     &node.children,
                     margin,
                     self.window,
                     self.app,
                  )
               {
                  let on_event = Arc::clone(self.on_event);
                  let key = node.key;
                  page_work(move || on_event(PageEvent::Pressed(key)));
               }
            }
            if *columns <= 1 {
               return Some(self.children(scroll, node));
            }
            for chunk in node.children.chunks(usize::from(*columns)) {
               let mut row = gpui::h_row(8.0, false)?;
               for child in chunk {
                  if let Some(drawn) = self.build(child) {
                     row = gpui::push_div(row, drawn);
                  }
               }
               scroll = gpui::push_div(scroll, row);
            }
            Some(scroll)
         },
         PageKind::Text { text, style, color } => self.text(node, text, *style, *color),
         PageKind::Button {
            label,
            icon,
            style,
            active,
            disabled,
         } => {
            if *style == ButtonStyle::Ghost && icon.is_none() && !self.compact {
               return self.list_row(node, label, *active, *disabled);
            }
            if *style == ButtonStyle::Icon
               && self.listing == Listing::Details
               && let Some(icon) = icon
            {
               return self.bare_icon(node, icon, label, *disabled);
            }
            let drawn = (self.compact || icon.is_some() || *style == ButtonStyle::Pill)
               .then(|| {
                  let on_event = Arc::clone(self.on_event);
                  let key = node.key;
                  icon_button(
                     label,
                     icon.as_ref(),
                     *style,
                     (!self.compact).then_some(BtnSize::Small),
                     *active,
                     *disabled,
                     Arc::new(move || on_event(PageEvent::Pressed(key))),
                  )
               })
               .flatten();
            if let Some(cell) = drawn {
               if *style == ButtonStyle::Icon && !label.is_empty() && !self.compact {
                  let mut wrap = gpui::raw_div()?;
                  let mut tip = crate::composer::buttons::with_tooltip(cell, &self.id(node), label)?;
                  return gpui::push_any(&mut wrap, &mut tip).then_some(wrap);
               }
               return Some(cell);
            }
            self.button(node, label, *style, *active, *disabled)
         },
         PageKind::Input {
            text,
            placeholder,
            multiline,
            set,
            focus,
            ..
         } => self.input(node, text, placeholder, *multiline, [*set, *focus]),
         PageKind::Toggle { label, on } => {
            let on_event = Arc::clone(self.on_event);
            let key = node.key;
            let action = register_modal_action(ModalAction::Switch(Arc::new(move |on| {
               on_event(PageEvent::Toggled(key, on));
            })));
            let switch = gpui::build_raw_switch(
               &self.id(node),
               label,
               None,
               *on,
               &raw const MODAL_SWITCH_VTBL,
               action,
            )?;
            if !label.is_empty() {
               return Some(switch);
            }
            // Mana's switch row fills its parent, so a bare switch beside text
            // in a row took the free width and pushed the text to the far end.
            let mut wrap = gpui::raw_div()?;
            gpui::style_div(&mut wrap, |s| {
               s.length(s.at.size[0], gpui_px(44.0));
               s.float(s.at.flex_shrink, 0.0);
            });
            Some(gpui::push_div(wrap, switch))
         },
         PageKind::Icon {
            icon: icon @ (IconSpec::Svg(_) | IconSpec::Mana(_)),
            color: own,
         } => {
            let draw = |icon: &IconSpec, color: Option<u32>| {
               let path = crate::icons::path(icon)?;
               let tint = argb_to_hsla(color.unwrap_or_else(col_muted));
               let size = if own.is_some() { 16.0 } else { self.icon_px(icon) };
               let mut icon = gpui::svg_any(path, gpui_px(size), tint)?;
               let mut wrap = gpui::raw_div()?;
               gpui::push_any(&mut wrap, &mut icon).then_some(wrap)
            };
            if let Some(color) = node.extras.icon_color.as_deref().and_then(boxes::variable) {
               let size = if own.is_some() { 16.0 } else { self.icon_px(icon) };
               let mut icon = gpui::svg_any(crate::icons::path(icon)?, gpui_px(size), color)?;
               let mut wrap = gpui::raw_div()?;
               return gpui::push_any(&mut wrap, &mut icon).then_some(wrap);
            }
            let (IconSpec::Svg(svg), None) = (icon, own) else {
               return draw(icon, *own);
            };
            let Some([(lines, stroke), (shapes, fill)]) = crate::icons::layers(svg) else {
               return draw(icon, crate::icons::fill(svg));
            };
            let mut over = draw(&shapes, Some(fill))?;
            gpui::style_div(&mut over, |s| {
               s.set(s.at.position, POSITION_ABSOLUTE);
               s.lengths(&s.at.inset, gpui_px(0.0));
            });
            Some(gpui::push_div(draw(&lines, Some(stroke))?, over))
         },
         PageKind::Divider => {
            let mut line = gpui::raw_div()?;
            gpui::style_div(&mut line, |s| {
               s.length(s.at.size[0], W_FULL);
               s.length(s.at.size[1], gpui_px(1.0));
               s.float(s.at.flex_shrink, 0.0);
               s.solid_background(over_dialog(0.1));
            });
            Some(line)
         },
         PageKind::Icon {
            icon: IconSpec::Url(url),
            ..
         } => image_div(url, 20, 20),
         PageKind::Image { url, width, height } if node.extras.image_radius.is_some() => {
            let px = |len: u32| f32::from(u16::try_from(len).unwrap_or(u16::MAX));
            image_rounded(url, px(*width), px(*height), node.extras.image_radius)
         },
         PageKind::Image { url, width, height } => image_div(url, *width, *height),
         PageKind::Select {
            entries,
            selected,
            search,
         } => self.select(node, entries, selected.as_deref(), search.as_deref()),
         PageKind::Tabs { entries, selected } => self.tabs(node, entries, selected.as_deref()),
         PageKind::TabBar { entries, selected } => {
            self.tab_bar(node, entries, selected.as_deref())
         },
         PageKind::Panes { width, height } => self.panes(node, *width, *height),
         PageKind::ContextMenu => self.with_menu(node, false),
         PageKind::ClickMenu => self.with_menu(node, true),
         PageKind::Avatar { url, size } => avatar_div(url, *size),
         PageKind::PickedImage { url, width, height } => {
            with_tick(image_div(url, *width, *height)?)
         },
         PageKind::Box(style) => self.styled_box(node, style),
         PageKind::Label(label) if node.extras.hover_underline => self.underlined(node, label),
         PageKind::Label(label) => boxes::label_div(label),
         // Segmented controls, progress bars, radios, checkboxes and badges.
         _ => self.discords(node),
      }
   }

   /// A control only Discord's own component draws, which the runtime only
   /// lets a page hold where this build has it.
   #[expect(clippy::too_many_lines, reason = "one arm for each control")]
   fn discords(&self, node: &PageNode) -> Option<RawDiv> {
      match &node.kind {
         PageKind::Segmented { entries, selected } => {
            self.segmented(node, entries, selected.as_deref())
         },
         PageKind::Radio { entries, selected } => {
            let labels: Vec<&str> = entries.iter().map(|entry| entry.label.as_str()).collect();
            let picked = entries
               .iter()
               .position(|entry| selected.as_deref() == Some(entry.value.as_str()));
            let fp = select_fingerprint(entries.iter().map(|e| (e.value.as_str(), e.label.as_str())));
            let action = register_select_action(&self.id(node), fp, self.picks(node, entries));
            let mut group = gpui::hosted::radio(
               "sunbird-radio",
               self.element_key(node),
               &labels,
               picked,
               &raw const MODAL_SELECT_VTBL,
               action,
            )?;
            let mut wrap = gpui::raw_div()?;
            gpui::style_div(&mut wrap, |s| s.length(s.at.size[0], W_FULL));
            crate::floating_panels::leave_press_to_control(&mut wrap);
            gpui::push_any(&mut wrap, &mut group).then_some(wrap)
         },
         PageKind::Checkbox { label, checked } => self.checkbox(node, label, *checked),
         PageKind::ColorPicker { color, revision }
         | PageKind::ColorSwatches {
            color, revision, ..
         } => self.picker(node, *color, *revision),
         PageKind::Badge { text, color } => {
            Self::control_row(gpui::hosted::badge(text, color.map(|rgb| rgb << 8 | 0xFF))?, false)
         },
         #[cfg(x86_desktop)]
         PageKind::HoverRow => self.hover_row(node),
         PageKind::Markup { text, look } => {
            let color = look.color.as_deref().and_then(boxes::variable);
            gpui::markup_div(&*crate::markup::prepare_dialog(text)?, look, color)
         },
         PageKind::MessageText { text, color, note } => {
            let color = color.as_deref().and_then(boxes::variable);
            let prepared = crate::markup::prepare_dialog(text)?;
            gpui::message_text_div(&prepared, color, note.as_deref())
         },
         PageKind::VersionText { runs } => {
            gpui::message_text_div(&*crate::markup::prepare_dialog_runs(runs)?, None, None)
         },
         PageKind::ServerIcon { guild, size } => crate::server_icon::div(*guild, *size),
         PageKind::Slider {
            min,
            max,
            step,
            value,
            marks,
         } => {
            let of = [*min, *max, *step, *value];
            let bar = node.extras.bar.as_ref();
            bar.map_or_else(|| self.slider(node, of, marks), |bar| self.slider_bar(node, of, bar))
         },
         PageKind::Range {
            min,
            max,
            step,
            low,
            high,
         } => {
            let scale = crate::slider::Scale {
               min:  *min,
               max:  *max,
               step: *step,
            };
            let on_event = Arc::clone(self.on_event);
            let key = node.key;
            let on_slide: crate::slider::OnSlide = Arc::new(move |low, high| {
               on_event(PageEvent::Dragged {
                  node: key,
                  low,
                  high,
                  scale: scale.bits(),
               });
            });
            slider_row(&SliderRow {
               page: self.page,
               section: self.section,
               node: key,
               title: None,
               readout: None,
               values: (*low, *high),
               shape: scale.shape(true),
               scale,
               // The body's width in pixels, so a drag maps to exactly what
               // was drawn whatever the parent does.
               width:    BodyWidth::Fitted(self.width.px()),
               on_slide: &on_slide,
            })
         },
         PageKind::Progress { value, label } => {
            let mut bar = gpui::hosted::progress(&self.id(node), *value, label)?;
            let mut wrap = gpui::raw_div()?;
            gpui::style_div(&mut wrap, |s| s.length(s.at.size[0], W_FULL));
            gpui::push_any(&mut wrap, &mut bar).then_some(wrap)
         },
         _ => None,
      }
   }

   fn checkbox(&self, node: &PageNode, label: &str, checked: bool) -> Option<RawDiv> {
      let on_event = Arc::clone(self.on_event);
      let key = node.key;
      let action = register_modal_action(ModalAction::Switch(Arc::new(move |on| {
         on_event(PageEvent::Toggled(key, on));
      })));
      let checkbox = gpui::hosted::checkbox(
         &self.id(node),
         label,
         checked,
         &raw const MODAL_SWITCH_VTBL,
         action,
      )?;
      Self::control_row(checkbox, true)
   }

   fn picker(&self, node: &PageNode, color: u32, revision: u64) -> Option<RawDiv> {
      let mut picks = PICKERS.lock().unwrap_or_else(PoisonError::into_inner);
      let Pickers { live, free } = &mut *picks;
      let at = (self.page, node.key);
      let picker = match live.entry(at) {
         std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
         std::collections::hash_map::Entry::Vacant(entry) => {
            if !self.interactive
               || RETIRED
                  .lock()
                  .unwrap_or_else(PoisonError::into_inner)
                  .holds(&self.id(node))
            {
               return None;
            }
            let (entity, seen) = if let Some(entity) = free.pop() {
               (entity, u32::MAX)
            } else {
               let mut out = MaybeUninit::<RawEntity>::uninit();
               // SAFETY: the frame lends a live App and Window on GPUI's thread.
               if !unsafe {
                  gpui::hosted::new_color_picker_state(
                     out.as_mut_ptr().cast(),
                     self.app,
                     self.window,
                     color,
                  )
               } {
                  return None;
               }
               // SAFETY: the constructor wrote the complete entity.
               (unsafe { out.assume_init() }, color)
            };
            entry.insert(Picker {
               entity,
               seen,
               revision,
               action: NEXT_PAGE_ID.fetch_add(1, Ordering::Relaxed),
               on_event: Arc::clone(self.on_event),
            })
         },
      };
      if self.interactive {
         // SAFETY: this frame's App owns the picker and the state is not leased.
         let state = unsafe { field_ptr(self.app, &picker.entity) }.cast::<u8>();
         if state.addr() <= 1 {
            return None;
         }
         // SAFETY: the live state belongs to this picker and we are outside its own
         // update.
         unsafe {
            let shown = gpui::hosted::shown_color(state)?;
            if picker.revision != revision || picker.seen == u32::MAX {
               if shown != color && !gpui::hosted::show_color(state, color) {
                  return None;
               }
               if picker.revision != revision {
                  picker.action = NEXT_PAGE_ID.fetch_add(1, Ordering::Relaxed);
                  picker.revision = revision;
               }
               picker.seen = color;
            } else {
               picker.report(node.key, shown);
            }
         }
      }
      let element = if let PageKind::ColorSwatches {
         default, presets, ..
      } = &node.kind
      {
         gpui::hosted::color_swatches(
            &picker.id("swatches"),
            *default,
            presets,
            picker.seen,
            &gpui::hosted::SwatchCalls {
               on_change: &raw const SWATCH_PICK_VTBL,
               popout:    &raw const SWATCH_POPOUT_VTBL,
               on_open:   &raw const SWATCH_OPEN_VTBL,
               action_id: picker.action,
            },
         )?
      } else {
         picker.element()?
      };
      drop(picks);
      Self::control_row(element, true)
   }

   fn control_row(mut element: gpui::RawAnyElement, interactive: bool) -> Option<RawDiv> {
      let mut row = gpui::h_row(0.0, false)?;
      if interactive {
         crate::floating_panels::leave_press_to_control(&mut row);
      }
      gpui::push_any(&mut row, &mut element).then_some(row)
   }

   /// Discord's `Slider` over a state entity kept per node: the plugin's
   /// range and value go into the state when they change, and a value the
   /// user dragged to goes to the plugin as `Typed`.
   fn slider(&self, node: &PageNode, set: [f32; 4], marks: &[SliderMark]) -> Option<RawDiv> {
      let layout = gpui::hosted::slider_state()?;
      let id = self.id(node);
      let mut guard = PAGE_SLIDERS.lock().unwrap_or_else(PoisonError::into_inner);
      let PageSliders {
         live: sliders,
         free,
      } = &mut *guard;
      if !sliders.contains_key(&id) {
         // A frame still drawing a closed page would bring its slider back
         // after the close freed it, as with text boxes.
         if RETIRED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .holds(&id)
         {
            return None;
         }
         let entity = if let Some(entity) = free.pop() {
            entity
         } else {
            let mut entity = MaybeUninit::<RawEntity>::uninit();
            // SAFETY: called while the overlay renders on the GPUI main
            // thread, with that frame's live `app`.
            let made = unsafe {
               gpui::hosted::new_slider_state(entity.as_mut_ptr().cast(), self.app, set[3])
            };
            if !made {
               return None;
            }
            // SAFETY: `new_slider_state` wrote the entity.
            unsafe { entity.assume_init() }
         };
         // `NAN` never matches, so the plugin's range and value go in first.
         sliders.insert(id.clone(), PageSliderState {
            entity,
            set: [f32::NAN; 4],
            seen: set[3],
         });
      }
      let slider = sliders.get_mut(&id)?;
      // SAFETY: `app` is live and the entity came from it.
      let state = unsafe { field_ptr(self.app, &slider.entity) }.cast::<u8>();
      if state.is_null() || state as usize == 1 {
         return None;
      }
      let [min, max, step, value] = set;
      if slider.set.map(f32::to_bits) == set.map(f32::to_bits) {
         // SAFETY: `state` is the live `SliderState`, whose value sits at
         // `layout.value` behind a `u32` tag, 0 for a single value.
         let dragged = unsafe {
            (state.add(layout.tag).cast::<u32>().read_unaligned() == 0)
               .then(|| state.add(layout.value).cast::<f32>().read_unaligned())
         };
         let mark = dragged
            .filter(|dragged| {
               node.extras.sticks && dragged.to_bits() != slider.seen.to_bits()
            })
            .and_then(|dragged| nearest_mark(dragged, marks));
         if let Some(mark) = mark
            && dragged != Some(mark)
         {
            // SAFETY: as above.
            unsafe { state.add(layout.value).cast::<f32>().write_unaligned(mark) };
         }
         if let Some(dragged) =
            mark.or(dragged).filter(|&dragged| dragged.to_bits() != slider.seen.to_bits())
         {
            slider.seen = dragged;
            let on_event = Arc::clone(self.on_event);
            let key = node.key;
            page_work(move || on_event(PageEvent::Typed(key, dragged.to_string())));
         }
      } else {
         // SAFETY: as above; these are the state's `f32` fields.
         unsafe {
            state.add(layout.min).cast::<f32>().write_unaligned(min);
            state.add(layout.max).cast::<f32>().write_unaligned(max);
            state.add(layout.step).cast::<f32>().write_unaligned(step);
            state.add(layout.tag).cast::<u32>().write_unaligned(0);
            state.add(layout.value).cast::<f32>().write_unaligned(value);
         }
         slider.set = set;
         slider.seen = value;
      }
      let entity = slider.entity;
      drop(guard);
      let marks = marks
         .iter()
         .map(|mark| (mark.value, mark.label.as_deref()))
         .collect::<Vec<_>>();
      // SAFETY: `entity` is a live `Entity<SliderState>` handle.
      let mut element = unsafe { gpui::hosted::slider(&id, (&raw const entity).cast(), &marks) }?;
      // The value bubble draws about 40px above the thumb, outside the
      // slider's box, and a modal's body clips it when the slider is its
      // first row. Labeled marks hide the bubble, so those need no room.
      let bubble = !marks.iter().any(|(_, label)| label.is_some());
      let mut wrap = gpui::raw_div()?;
      gpui::style_div(&mut wrap, |s| {
         s.length(s.at.size[0], W_FULL);
         if bubble {
            s.length(s.at.padding[0], gpui_px(SLIDER_BUBBLE_ROOM));
         }
      });
      crate::floating_panels::leave_press_to_control(&mut wrap);
      gpui::push_any(&mut wrap, &mut element).then_some(wrap)
   }

   /// A key no other node's `ElementId` uses: the page id's low half and the
   /// node key.
   fn element_key(&self, node: &PageNode) -> u64 {
      self.page << 32 | u64::from(node.key)
   }

   /// What picking entry `at` of `entries` does.
   fn picks(&self, node: &PageNode, entries: &[SelectEntry]) -> Vec<OnPress> {
      entries
         .iter()
         .map(|entry| {
            let on_event = Arc::clone(self.on_event);
            let (key, value) = (node.key, entry.value.clone());
            Arc::new(move || on_event(PageEvent::Typed(key, value.clone()))) as OnPress
         })
         .collect()
   }

   /// Discord's `SegmentedControl`, in a row so it keeps the width of its
   /// options rather than its parent's.
   fn segmented(
      &self,
      node: &PageNode,
      entries: &[SelectEntry],
      selected: Option<&str>,
   ) -> Option<RawDiv> {
      let labels: Vec<&str> = entries.iter().map(|entry| entry.label.as_str()).collect();
      let picked = entries
         .iter()
         .position(|entry| selected == Some(entry.value.as_str()));
      let fingerprint = select_fingerprint(
         entries
            .iter()
            .map(|entry| (entry.value.as_str(), entry.label.as_str())),
      );
      let action = register_select_action(&self.id(node), fingerprint, self.picks(node, entries));
      let mut control = gpui::hosted::segmented(
         &self.id(node),
         &labels,
         picked,
         &raw const MODAL_SELECT_VTBL,
         action,
      )?;
      let mut row = gpui::h_row(0.0, false)?;
      crate::floating_panels::leave_press_to_control(&mut row);
      gpui::push_any(&mut row, &mut control).then_some(row)
   }

   fn select(
      &self,
      node: &PageNode,
      entries: &[SelectEntry],
      selected: Option<&str>,
      search: Option<&str>,
   ) -> Option<RawDiv> {
      let at = (self.page, node.key);
      let options = entries
         .iter()
         .map(|entry| {
            let on_event = Arc::clone(self.on_event);
            let (key, value) = (node.key, entry.value.clone());
            let press: OnPress = Arc::new(move || {
               set_select_open(at, false);
               on_event(PageEvent::Typed(key, value.clone()));
            });
            (entry.label.clone(), selected == Some(entry.value.as_str()), press)
         })
         .collect::<Vec<_>>();
      let open = select_open(at);
      let toggle: OnPress = Arc::new(move || set_select_open(at, !open));
      let chosen = options
         .iter()
         .find_map(|(label, chosen, _)| chosen.then_some(label.as_str()))
         .unwrap_or("Select");
      let mut block = gpui::v_stack(0.0)?;
      gpui::style_div(&mut block, |s| s.length(s.at.size[0], W_FULL));
      crate::floating_panels::leave_press_to_control(&mut block);
      let id = self.id(node);
      let values: Vec<&str> = entries.iter().map(|entry| entry.value.as_str()).collect();
      let select = Select {
         id: &id,
         chosen,
         open,
         checks: false,
         toggle: &toggle,
         options: &options,
         values: Some(&values),
      };
      if let Some(placeholder) = search {
         return select.push_searched(block, &search_select::Search {
            placeholder,
            window: self.window,
            app: self.app,
         });
      }
      Some(select.push(block, false))
   }

   /// Text tabs 16px apart, wrapping, as Vencord's brand `TabBar` draws them:
   /// the picked one in the brand color over a 2px line of it, the others
   /// muted until the pointer is over them.
   fn tabs(
      &self,
      node: &PageNode,
      entries: &[SelectEntry],
      selected: Option<&str>,
   ) -> Option<RawDiv> {
      let pal = crate::mana_theme::sunbird_palette();
      let brand = theme_color("text-brand", 1.0);
      let muted = crate::mana_theme::color_to_hsla(pal.text_muted, None);
      let mut row = gpui::h_row(16.0, false)?;
      gpui::style_div(&mut row, |s| s.set(s.at.flex_wrap, FLEX_WRAP));
      for (at, (entry, press)) in entries.iter().zip(self.picks(node, entries)).enumerate() {
         let picked = selected == Some(entry.value.as_str());
         let mut tab = gpui::raw_div()?;
         gpui::style_div(&mut tab, |s| {
            s.length(s.at.padding[2], gpui_px(4.0));
            s.length(s.at.border_widths[2], gpui_px(2.0));
            s.hsla(s.at.border_color, if picked { brand } else { [0.0; 4] });
         });
         #[cfg_attr(not(x86_desktop), expect(unused_mut, reason = "for the hover style"))]
         let mut line = gpui::text_line(
            &entry.label,
            if picked { brand } else { muted },
            crate::headers::zoom_px(16.0),
            Some(500.0),
         )?;
         #[cfg(not(x86_desktop))]
         let _ = at;
         #[cfg(x86_desktop)]
         if !picked && gpui::supports_hover_style() {
            let hover = crate::mana_theme::color_to_hsla(pal.text, None);
            gpui::hover_style(&mut line, &format!("{}-{at}", self.id(node)), |s| {
               s.hsla(s.at.text_color, hover);
            });
         }
         tab = gpui::push_div(tab, line);
         if !picked {
            let action = register_modal_action(ModalAction::PageButton(press));
            gpui::pointing(&mut tab);
            listen_mouse_down(&mut tab, (action + 1) as *mut u8, &MODAL_PRESS_VTBL);
         }
         row = gpui::push_div(row, tab);
      }
      Some(row)
   }

   /// Discord's own brand `TabBar`: 16px tabs spread over the width on a line
   /// under all of them, the picked one, or the one under the pointer, over a
   /// 2px line of the brand color.
   fn tab_bar(
      &self,
      node: &PageNode,
      entries: &[SelectEntry],
      selected: Option<&str>,
   ) -> Option<RawDiv> {
      let brand = theme_color("text-brand", 1.0);
      let mut row = gpui::h_row(0.0, false)?;
      gpui::style_div(&mut row, |s| {
         s.length(s.at.size[0], W_FULL);
         s.set(s.at.justify_content, SPACE_AROUND);
         s.length(s.at.border_widths[2], gpui_px(1.0));
         s.hsla(s.at.border_color, theme_color("border-subtle", 1.0));
      });
      for (at, (entry, press)) in entries.iter().zip(self.picks(node, entries)).enumerate() {
         let picked = selected == Some(entry.value.as_str());
         let mut label = gpui::str_to_any(&entry.label)?;
         let mut tab = gpui::raw_div()?;
         gpui::style_div(&mut tab, |s| {
            s.length(s.at.font_size, gpui_px(16.0));
            s.length(s.at.line_height, gpui_px(20.0));
            if let Some(weight) = s.at.font_weight {
               s.float(weight, 500.0);
            }
            s.length(s.at.padding[2], gpui_px(12.0));
            s.length(s.at.border_widths[2], gpui_px(2.0));
            s.hsla(s.at.border_color, if picked { brand } else { [0.0; 4] });
            let text = if picked {
               brand
            } else {
               theme_color("text-subtle", 1.0)
            };
            s.hsla(s.at.text_color, text);
         });
         #[cfg(not(x86_desktop))]
         let _ = at;
         #[cfg(x86_desktop)]
         if !picked && gpui::supports_hover_style() {
            gpui::hover_style(&mut tab, &format!("{}-{at}", self.id(node)), |s| {
               s.hsla(s.at.text_color, theme_color("text-strong", 1.0));
               s.hsla(s.at.border_color, brand);
            });
         }
         if !gpui::push_any(&mut tab, &mut label) {
            return None;
         }
         if !picked {
            let action = register_modal_action(ModalAction::PageButton(press));
            gpui::pointing(&mut tab);
            listen_mouse_down(&mut tab, (action + 1) as *mut u8, &MODAL_PRESS_VTBL);
         }
         row = gpui::push_div(row, tab);
      }
      Some(row)
   }

   /// A ghost button as a row of a list like Discord's settings sidebar:
   /// full width, flat, and filled while `active`.
   /// How big an icon is drawn: 20px, or in panes an SVG's own `width`, as
   /// Vencord sizes its role dots and permission marks.
   fn icon_px(&self, icon: &IconSpec) -> f32 {
      let own = match icon {
         IconSpec::Svg(svg) if self.listing != Listing::Off => {
            svg.split_once(" width=\"")
               .and_then(|(_, rest)| rest.split_once('"'))
               .and_then(|(width, _)| width.parse::<u8>().ok())
         },
         _ => None,
      };
      own.map_or(20.0, f32::from)
   }

   /// An icon button drawn bare, as Vencord's info icons are: 24px in
   /// Discord's `interactive-muted`, and `interactive-icon-active` under the
   /// pointer, with `label` on hover.
   fn bare_icon(
      &self,
      node: &PageNode,
      icon: &IconSpec,
      label: &str,
      disabled: bool,
   ) -> Option<RawDiv> {
      let path = crate::icons::path(icon)?;
      let glyph = |name: &str, alpha: f32| {
         let mut svg = gpui::svg_any(path, gpui_px(24.0), theme_color(name, alpha))?;
         let mut wrap = gpui::raw_div()?;
         gpui::push_any(&mut wrap, &mut svg).then_some(wrap)
      };
      let mut lit = glyph("interactive-icon-active", 1.0)?;
      gpui::style_div(&mut lit, |s| {
         s.set(s.at.position, POSITION_ABSOLUTE);
         s.lengths(&s.at.inset, gpui_px(0.0));
         s.float(s.at.opacity, 0.0);
      });
      #[cfg(x86_desktop)]
      if gpui::supports_hover_style() {
         gpui::hover_style(&mut lit, &format!("{}-lit", self.id(node)), |s| {
            s.float(s.at.opacity, 1.0);
         });
      }
      let mut cell = gpui::push_div(glyph("interactive-muted", 0.5)?, lit);
      gpui::style_div(&mut cell, |s| s.float(s.at.flex_shrink, 0.0));
      if !disabled {
         cell = self.pressed(cell, node);
      }
      let mut tip = crate::composer::buttons::with_tooltip(cell, &self.id(node), label)?;
      let mut wrap = gpui::raw_div()?;
      gpui::push_any(&mut wrap, &mut tip).then_some(wrap)
   }

   fn list_row(&self, node: &PageNode, label: &str, active: bool, disabled: bool) -> Option<RawDiv> {
      let pal = crate::mana_theme::sunbird_palette();
      let color = |color, alpha| crate::mana_theme::color_to_hsla(color, alpha);
      let text = if active { color(pal.text, None) } else { color(pal.text_muted, None) };
      let mut row = gpui::h_row(8.0, false)?;
      let listed = self.listing == Listing::List;
      gpui::style_div(&mut row, |s| {
         s.length(s.at.size[0], W_FULL);
         if listed {
            s.lengths(&s.at.padding, gpui_px(8.0));
            s.lengths(&s.at.corner_radii, gpui_px(5.0));
            s.length(s.at.margin[2], gpui_px(2.0));
         } else {
            s.pad_xy(10.0, 6.0);
            s.lengths(&s.at.corner_radii, gpui_px(4.0));
         }
         if active {
            s.solid_background(if listed {
               theme_color("background-mod-strong", 0.15)
            } else {
               over_dialog(0.15)
            });
         }
         if disabled {
            s.float(s.at.opacity, 0.5);
         }
      });
      #[cfg(x86_desktop)]
      if !active && gpui::supports_hover_style() {
         let hover = if listed {
            theme_color("background-mod-subtle", 0.08)
         } else {
            over_dialog(0.08)
         };
         gpui::hover_style(&mut row, &self.id(node), |s| s.solid_background(hover));
      }
      if !node.children.is_empty() {
         row = self.children(row, node);
      } else if let Some(line) =
         gpui::text_line(label, text, crate::headers::zoom_px(14.0), Some(500.0))
      {
         row = gpui::push_div(row, line);
      }
      crate::floating_panels::leave_press_to_control(&mut row);
      if disabled {
         return Some(row);
      }
      Some(self.pressed(row, node))
   }

   /// `div` reporting a press on `node`.
   fn pressed(&self, mut div: RawDiv, node: &PageNode) -> RawDiv {
      let on_event = Arc::clone(self.on_event);
      let key = node.key;
      let action = register_modal_action(ModalAction::PageButton(Arc::new(move || {
         on_event(PageEvent::Pressed(key));
      })));
      gpui::pointing(&mut div);
      listen_mouse_down(&mut div, (action + 1) as *mut u8, &MODAL_PRESS_VTBL);
      div
   }

   fn button(
      &self,
      node: &PageNode,
      label: &str,
      style: ButtonStyle,
      active: bool,
      disabled: bool,
   ) -> Option<RawDiv> {
      let variant = match style {
         ButtonStyle::Danger if active => BtnVariant::CriticalPrimary,
         ButtonStyle::Danger => BtnVariant::Critical,
         ButtonStyle::Primary => BtnVariant::Primary,
         _ if active => BtnVariant::Primary,
         _ => BtnVariant::Secondary,
      };
      let key = node.key;
      let on_event = Arc::clone(self.on_event);
      let action = ModalAction::PageButton(Arc::new(move || {
         if !disabled {
            on_event(PageEvent::Pressed(key));
         }
      }));
      let mut wrap = gpui::raw_div()?;
      if disabled {
         // Discord's native button has no disabled look, so it is faded as
         // the client's own disabled buttons are; presses already do nothing.
         gpui::style_div(&mut wrap, |s| s.float(s.at.opacity, DISABLED_OPACITY));
      }
      // A press on a button is the button's, not the card's or the header's
      // under it: a panel that drags anywhere would otherwise move while
      // one is being pressed.
      crate::floating_panels::leave_press_to_control(&mut wrap);
      Some(push_modal_button(wrap, &self.id(node), label, variant, BtnSize::Small, action))
   }

   fn input(
      &self,
      node: &PageNode,
      text: &str,
      placeholder: &str,
      multiline: bool,
      [set, focus]: [u32; 2],
   ) -> Option<RawDiv> {
      let on_event = Arc::clone(self.on_event);
      let key = node.key;
      let on_change: Arc<dyn Fn(String) + Send + Sync> =
         Arc::new(move |text| on_event(PageEvent::Typed(key, text)));
      let id = self.id(node);
      let keys = field_keys::FieldKeys::of(&node.extras, key, multiline, self.on_event);
      let field = PageFieldSpec {
         id: &id,
         initial: text,
         // A GPUI field keeps its placeholder as a static `SharedString`.
         placeholder: gpui::intern_str(placeholder),
         multiline,
         set,
         focus,
         keys: keys.as_ref(),
         on_change: &on_change,
      };
      // SAFETY: called while the overlay renders on the GPUI main thread,
      // with that frame's live `window` and `app`.
      let mut element = unsafe { page_field(self.window, self.app, &field) }?;
      let mut wrap = gpui::raw_div()?;
      gpui::style_div(&mut wrap, |s| s.length(s.at.size[0], W_FULL));
      crate::floating_panels::leave_press_to_control(&mut wrap);
      gpui::push_any(&mut wrap, &mut element).then_some(wrap)
   }

   fn text(
      &self,
      node: &PageNode,
      text: &str,
      style: TextStyle,
      color: Option<u32>,
   ) -> Option<RawDiv> {
      let argb = color.map(|rgb| 0xFF00_0000 | rgb);
      let (font_px, argb) = match style {
         TextStyle::Code { highlight } => {
            let id = self.id(node);
            let code = build_code_box(self.msym, &id, text, true, highlight)?;
            let mut outer = gpui::v_stack(0.0)?;
            gpui::style_div(&mut outer, |s| s.length(s.at.size[0], W_FULL));
            return Some(push_code_box(outer, code, &id, self.page, u64::from(node.key)));
         },
         TextStyle::Heading => (17.0, argb),
         TextStyle::Label => (12.0, argb.or_else(|| Some(col_muted()))),
         TextStyle::Muted => (13.5, argb.or_else(|| Some(col_muted()))),
         TextStyle::Body if self.listing != Listing::Off => (16.0, argb),
         TextStyle::Body => (13.5, argb),
      };
      let mut block = gpui::v_stack(2.0)?;
      for line in text.lines() {
         block = gpui::push_div(block, plain_text_div(line, argb, font_px)?);
      }
      Some(block)
   }
}

/// GPUI's `AlignItems`, as `StyleRefinement` stores it.
const fn align_items(align: Align) -> u8 {
   match align {
      Align::Start => 2,
      Align::End => 3,
      Align::Center => ALIGN_CENTER,
      Align::Stretch => 6,
   }
}

/// What [`page_field`] draws and reports to.
struct PageFieldSpec<'a> {
   id:          &'a str,
   initial:     &'a str,
   placeholder: &'static str,
   multiline:   bool,
   /// The plugin's `set` count for the box's text.
   set:         u32,
   /// How many times the text cursor was asked for here.
   focus:       u32,
   /// The keys it takes from the dialog and Discord.
   keys:        Option<&'a field_keys::FieldKeys>,
   on_change:   &'a Arc<dyn Fn(String) + Send + Sync>,
}

/// The width a track takes for itself in a Discord-sized card
/// ([`BodyWidth::Fitted`]), which nothing reads back: a stretched track would
/// make a thumb run ahead of the pointer.
const PAGE_WIDTH: f32 = 420.0;

/// How wide the body a page draws into is.
#[derive(Clone, Copy)]
pub enum BodyWidth {
   /// Exactly this many pixels, so a track spans the whole body.
   Known(f32),
   /// As wide as its own content, so its width is not known before it is
   /// laid out: a track takes these pixels of its own rather than stretching
   /// to a width no drag could map to.
   Fitted(f32),
}

impl BodyWidth {
   const fn px(self) -> f32 {
      match self {
         Self::Known(px) | Self::Fitted(px) => px,
      }
   }

   const fn stretches(self) -> bool {
      matches!(self, Self::Known(_))
   }

   /// The width left for a section its frame caps, which a track has to
   /// know: it spans what a drag maps pointer travel against.
   const fn within(self, cap: Option<f32>) -> Self {
      let Some(cap) = cap else {
         return self;
      };
      match self {
         Self::Known(px) => Self::Known(px.min(cap)),
         Self::Fitted(px) => Self::Fitted(px.min(cap)),
      }
   }
}

/// The track's height, and twice the thumb's radius.
const TRACK_PX: f32 = 6.0;
const THUMB_PX: f32 = 14.0;

/// What [`slider_row`] draws, gathered so the two section kinds share it.
struct SliderRow<'a> {
   page:     u64,
   section:  usize,
   /// The node that drew it in a wasm plugin's tree, zero in a page's own
   /// section ([`crate::slider::Grab::node`]).
   node:     u32,
   title:    Option<&'a str>,
   readout:  Option<&'a str>,
   /// The spec's values, which a drag's own are drawn in place of.
   values:   (f32, f32),
   /// Which track this is, which also says whether it has a second thumb.
   shape:    crate::slider::Shape,
   scale:    crate::slider::Scale,
   width:    BodyWidth,
   on_slide: &'a crate::slider::OnSlide,
}

/// Pushes a section into the body the way its frame asks: capped at a width
/// the plugin set, and pushed to one side when it no longer fills the body.
fn push_section(body: RawDiv, mut section: RawDiv, frame: SectionFrame) -> RawDiv {
   // Taffy's `JustifyContent`, as the align constants in `gpui.rs` are.
   const JUSTIFY_START: u8 = 0;
   const JUSTIFY_END: u8 = 1;

   if frame == SectionFrame::default() {
      return gpui::push_div(body, section);
   }
   if let Some(px) = frame.max_width {
      gpui::style_div(&mut section, |s| {
         s.length(s.at.max_size[0], gpui_px(px));
      });
   }
   let justify = match frame.align {
      SectionAlign::Left => JUSTIFY_START,
      SectionAlign::Center => JUSTIFY_CENTER,
      SectionAlign::Right => JUSTIFY_END,
      // Stretch is the body's own layout, and a spread row handled itself.
      SectionAlign::Stretch | SectionAlign::Spread => return gpui::push_div(body, section),
   };
   let Some(mut row) = gpui::h_row(0.0, false) else {
      return gpui::push_div(body, section);
   };
   gpui::style_div(&mut row, |s| {
      s.length(s.at.size[0], W_FULL);
      s.set(s.at.justify_content, justify);
   });
   gpui::push_div(body, gpui::push_div(row, section))
}

/// A title and readout over a track with one or two thumbs. The values drawn
/// are the drag's while a hand holds a thumb, so the page's own spec never
/// pulls it back mid-drag.
fn slider_row(row: &SliderRow<'_>) -> Option<RawDiv> {
   let pal = crate::mana_theme::sunbird_palette();
   // A value outside the scale is drawn and reported at the end it is past,
   // so a drag of the other thumb never hands the plugin back a value the
   // track does not reach.
   let thumbs = crate::slider::live(row.page, row.section, row.node, row.shape)
      .unwrap_or_else(|| crate::slider::Held::at(row.scale, row.values));
   let (low, high) = (thumbs.at.0.clamp(0.0, 1.0), thumbs.at.1.clamp(0.0, 1.0));
   let mut block = gpui::v_stack(6.0)?;
   gpui::style_div(&mut block, |s| s.length(s.at.size[0], W_FULL));
   if row.title.is_some() || row.readout.is_some() {
      let mut head = gpui::h_row(8.0, true)?;
      gpui::style_div(&mut head, |s| s.length(s.at.size[0], W_FULL));
      if let Some(line) = row.title.and_then(|title| plain_text_div(title, None, 13.5)) {
         head = gpui::push_div(head, line);
      }
      if let Some(line) = row
         .readout
         .and_then(|readout| plain_text_div(readout, Some(col_muted()), 12.0))
      {
         head = gpui::push_div(head, line);
      }
      block = gpui::push_div(block, head);
   }
   // Everything on the track is placed absolutely as a fraction of it: in a
   // flex row the thumbs would push the bars out of place.
   let mut track = gpui::raw_div()?;
   gpui::style_div(&mut track, |s| {
      if row.width.stretches() {
         s.length(s.at.size[0], W_FULL);
      } else {
         // The width the drag assumes, held even in a narrower body.
         s.length(s.at.size[0], gpui_px(row.width.px()));
         s.float(s.at.flex_shrink, 0.0);
      }
      s.length(s.at.size[1], gpui_px(THUMB_PX));
   });
   // Where the thumbs travel, half a thumb clear of each end so one at an
   // extreme is not clipped.
   let mut lane = gpui::raw_div()?;
   gpui::style_div(&mut lane, |s| {
      s.set(s.at.position, POSITION_ABSOLUTE);
      s.length(s.at.inset[0], gpui_px(0.0));
      s.length(s.at.inset[1], gpui_px(THUMB_PX / 2.0));
      s.length(s.at.inset[3], gpui_px(THUMB_PX / 2.0));
      s.length(s.at.size[1], gpui_px(THUMB_PX));
   });
   let (start, span) = if row.shape.range { (low, high - low) } else { (0.0, low) };
   lane = gpui::push_div(lane, rail(0.0, 1.0, false, &pal)?);
   lane = gpui::push_div(lane, rail(start, span, true, &pal)?);
   lane = gpui::push_div(lane, thumb(row, crate::slider::Thumb::Low, thumbs, &pal)?);
   if row.shape.range {
      lane = gpui::push_div(lane, thumb(row, crate::slider::Thumb::High, thumbs, &pal)?);
   }
   track = gpui::push_div(track, lane);
   block = gpui::push_div(block, track);
   Some(block)
}

/// How many pixels a thumb travels: the body's width less the half thumb
/// held clear at each end, which is what a drag maps pointer travel against.
fn lane_px(width: BodyWidth) -> f32 {
   (width.px() - THUMB_PX).max(1.0)
}

/// A piece of the track from `start` spanning `span`, both fractions of its
/// width: the groove when not `filled`, the accented part when it is.
fn rail(
   start: f32,
   span: f32,
   filled: bool,
   pal: &crate::mana_theme::SunbirdPalette,
) -> Option<RawDiv> {
   let mut part = gpui::raw_div()?;
   gpui::style_div(&mut part, |s| {
      s.set(s.at.position, POSITION_ABSOLUTE);
      s.length(s.at.inset[3], gpui::fraction(start.clamp(0.0, 1.0)));
      s.length(s.at.inset[0], gpui_px((THUMB_PX - TRACK_PX) / 2.0));
      s.length(s.at.size[0], gpui::fraction(span.clamp(0.0, 1.0)));
      s.length(s.at.size[1], gpui_px(TRACK_PX));
      s.lengths(&s.at.corner_radii, gpui_px(TRACK_PX / 2.0));
      s.solid_background(if filled {
         crate::mana_theme::color_to_hsla(pal.accent, None)
      } else {
         crate::mana_theme::color_to_hsla(pal.border, Some(0.5))
      });
   });
   Some(part)
}

/// One grabbable thumb, registered so its press names the track it belongs
/// to. It hangs off a zero-width anchor at its value, so its centre sits
/// exactly where the value is and the bars under it are left alone.
fn thumb(
   row: &SliderRow<'_>,
   which: crate::slider::Thumb,
   // The pair as drawn, so a press during a settle starts from what is on
   // screen rather than a spec the plugin has yet to update.
   held: crate::slider::Held,
   pal: &crate::mana_theme::SunbirdPalette,
) -> Option<RawDiv> {
   let (low, high) = held.at;
   let value = match which {
      crate::slider::Thumb::Low => low,
      crate::slider::Thumb::High => high,
   };
   let action = register_modal_action(ModalAction::Thumb(crate::slider::Grab {
      page: row.page,
      section: row.section,
      node: row.node,
      thumb: which,
      shape: row.shape,
      span: lane_px(row.width),
      scale: row.scale,
      held,
      on_slide: Arc::clone(row.on_slide),
   }));
   let mut div = gpui::raw_div()?;
   gpui::style_div(&mut div, |s| {
      s.set(s.at.position, POSITION_ABSOLUTE);
      s.length(s.at.inset[3], gpui_px(-THUMB_PX / 2.0));
      s.length(s.at.inset[0], gpui_px(0.0));
      s.length(s.at.size[0], gpui_px(THUMB_PX));
      s.length(s.at.size[1], gpui_px(THUMB_PX));
      s.lengths(&s.at.corner_radii, gpui_px(THUMB_PX / 2.0));
      s.lengths(&s.at.border_widths, gpui_px(1.0));
      s.hsla(
         s.at.border_color,
         crate::mana_theme::color_to_hsla(pal.accent, None),
      );
      s.solid_background(crate::mana_theme::color_to_hsla(pal.text, None));
   });
   gpui::pointing(&mut div);
   // The action's id plus one, as page presses do, since zero is the null a
   // listener is never given.
   if !listen_mouse_down(&mut div, action.wrapping_add(1) as *mut u8, &THUMB_PRESS_VTBL) {
      return None;
   }
   let mut anchor = gpui::raw_div()?;
   gpui::style_div(&mut anchor, |s| {
      s.set(s.at.position, POSITION_ABSOLUTE);
      s.length(s.at.inset[3], gpui::fraction(value.clamp(0.0, 1.0)));
      s.length(s.at.inset[0], gpui_px(0.0));
      s.length(s.at.size[0], gpui_px(0.0));
      s.length(s.at.size[1], gpui_px(THUMB_PX));
   });
   Some(gpui::push_div(anchor, div))
}

/// Starts a thumb's drag, which [`crate::slider::step`] then follows.
unsafe fn thumb_press(
   data: *const u8,
   event: *const c_void,
   phase: u8,
   hitbox: *const c_void,
   window: *const c_void,
   _app: *mut u8,
) {
   let _ = std::panic::catch_unwind(|| {
      // A released thumb reports where it landed even when it did not move,
      // so a drag the right button started would report as well.
      if phase == PHASE_BUBBLE
         && crate::double_click::primary_press(event)
         && hovered(hitbox, window)
         && let Some(ModalAction::Thumb(grab)) = lookup_modal_action((data as u64).wrapping_sub(1))
      {
         crate::slider::start(grab);
      }
   });
}

/// [`ModalSection::Tags`].
fn tag_row(tags: &[String]) -> Option<RawDiv> {
   let mut row = gpui::h_row(4.0, false)?;
   gpui::style_div(&mut row, |s| s.set(s.at.flex_wrap, FLEX_WRAP));
   for tag in tags {
      let mut chip = gpui::text_line(tag, over_dialog(0.9), 16.0, None)?;
      gpui::style_div(&mut chip, |s| {
         s.pad_xy(12.0, 6.0);
         s.lengths(&s.at.corner_radii, gpui_px(999.0));
         s.lengths(&s.at.border_widths, gpui_px(1.0));
         s.hsla(s.at.border_color, theme_color("border-normal", 0.2));
      });
      row = gpui::push_div(row, chip);
   }
   Some(row)
}

/// The icons of [`ModalSection::Links`] in section `section`.
fn link_icons(section: usize, icons: &[LinkIcon]) -> Option<RawDiv> {
   /// Discord's `yellow-300`.
   const GOLD: u32 = 0xFFF0_B232;
   let mut row = gpui::h_row(4.0, false)?;
   for (at, icon) in icons.iter().enumerate() {
      let mut cell = gpui::h_row(0.0, false)?;
      gpui::style_div(&mut cell, |s| {
         s.lengths(&s.at.size, gpui_px(32.0));
         s.lengths(&s.at.padding, gpui_px(5.0));
         s.lengths(&s.at.corner_radii, gpui_px(16.0));
         s.float(s.at.flex_shrink, 0.0);
         s.solid_background(theme_color("background-base-lowest", 0.06));
      });
      let tint = if icon.gold {
         argb_to_hsla(GOLD)
      } else {
         over_dialog(1.0)
      };
      let mut glyph = gpui::svg_any(crate::icons::register(icon.svg)?, gpui_px(22.0), tint)?;
      gpui::push_any(&mut cell, &mut glyph);
      let action = register_modal_action(ModalAction::PageButton(Arc::clone(&icon.on_press)));
      gpui::pointing(&mut cell);
      listen_mouse_down(&mut cell, (action + 1) as *mut u8, &MODAL_PRESS_VTBL);
      let id = format!("sunbird-page-link-{section}-{at}");
      let mut tipped = crate::composer::buttons::with_tooltip(cell, &id, &icon.tooltip)?;
      gpui::push_any(&mut row, &mut tipped);
   }
   Some(row)
}

/// Caps `div` at `max_px` tall and lets it scroll. `id` is GPUI's element
/// id, which is what keeps a scroll position across frames.
pub fn scrollable(mut div: RawDiv, id: &str, max_px: f32) -> RawDiv {
   gpui::style_div(&mut div, |s| {
      s.length(s.at.max_size[1], gpui_px(max_px));
      s.set(s.at.overflow_y, OVERFLOW_SCROLL);
   });
   match MODAL_SYM.get() {
      Some(msym) => div_with_id(msym, div, id),
      None => div,
   }
}

/// Lets `div` scroll sideways, or `None` when nothing could keep its position.
pub fn scroll_sideways(mut div: RawDiv, id: &str) -> Option<RawDiv> {
   let symbols = MODAL_SYM.get()?;
   gpui::style_div(&mut div, |s| s.set(s.at.overflow_x, OVERFLOW_SCROLL));
   Some(div_with_id(symbols, div, id))
}

/// A column `gap` apart headed by `label` and a muted `description`, the
/// description only when not empty.
fn titled_block(gap: f32, label: Option<&str>, description: Option<&str>) -> Option<RawDiv> {
   let mut block = gpui::v_stack(gap)?;
   if let Some(hdr) = label.and_then(|label| plain_text_div(label, None, 14.0)) {
      block = gpui::push_div(block, hdr);
   }
   if let Some(desc) = description.filter(|desc| !desc.is_empty())
      && let Some(line) = plain_text_div(desc, Some(col_muted()), 12.0)
   {
      block = gpui::push_div(block, line);
   }
   Some(block)
}

/// A [`ModalSection::Field`]: its label, description, and text box.
fn field_block(
   window: *mut c_void,
   app: *mut c_void,
   mut block: RawDiv,
   field: &PageFieldSpec<'_>,
) -> Option<RawDiv> {
   // SAFETY: called while the overlay renders on the GPUI main thread, with
   // that frame's live `window` and `app`.
   if let Some(mut element) = unsafe { page_field(window, app, field) } {
      let mut wrap = gpui::raw_div()?;
      gpui::style_div(&mut wrap, |s| s.length(s.at.size[0], W_FULL));
      crate::floating_panels::leave_press_to_control(&mut wrap);
      if gpui::push_any(&mut wrap, &mut element) {
         block = gpui::push_div(block, wrap);
      }
   }
   Some(block)
}

/// A text box on a page outside the modals, with the cursor in it when it
/// first draws.
pub fn text_box(
   id: &str,
   placeholder: &'static str,
   on_change: &Arc<dyn Fn(String) + Send + Sync>,
   window: *mut c_void,
   app: *mut c_void,
) -> Option<RawDiv> {
   field_block(window, app, gpui::raw_div()?, &PageFieldSpec {
      id,
      initial: "",
      placeholder,
      multiline: false,
      set: 0,
      focus: 1,
      keys: None,
      on_change,
   })
}

/// Empties [`text_box`] `id` for the next time it draws.
pub fn forget_text_box(id: &str) {
   refill_page_fields(id);
   forget_page_focus(id);
}

/// Section `id`'s text box: made and filled with `initial` the first time,
/// filled again after [`refill_page_fields`], and its text handed to
/// `on_change` whenever it differs from the last frame's.
unsafe fn page_field(
   window: *mut c_void,
   app: *mut c_void,
   spec: &PageFieldSpec<'_>,
) -> Option<RawAnyElement> {
   let PageFieldSpec {
      id,
      initial,
      placeholder,
      multiline,
      set,
      focus,
      keys,
      on_change,
   } = *spec;
   let tf = FIELD_SYM.get()?;
   ensure_page_field(app, window, id, multiline, placeholder)?;

   let (entity, fill, cursor) = {
      let mut fields = PAGE_FIELDS.lock().unwrap_or_else(PoisonError::into_inner);
      let field = fields.get_mut(id)?;
      let fill = if field.refill || field.set != set {
         field.refill = false;
         field.set = set;
         field.write = None;
         initial.clone_into(&mut field.given);
         field.reported.clear();
         Some(initial.to_owned())
      } else {
         field.write.take()
      };
      let entity = field.entity;
      let asked = std::mem::replace(&mut field.focus, focus);
      let cursor = (asked != focus && focus != 0).then_some(asked);
      drop(fields);
      (entity, fill, cursor)
   };

   // SAFETY: `app` is live and the field's entity is not leased mid-render.
   let state = unsafe { field_ptr(app, &entity) };
   // SAFETY: the render's live `app` and `window`, and `state` as above.
   if let Some(asked) = cursor
      && !unsafe { focus_field(tf, state, app, window) }
      && let Some(field) = PAGE_FIELDS
         .lock()
         .unwrap_or_else(PoisonError::into_inner)
         .get_mut(id)
   {
      // Its editor isn't laid out yet, so the next draw asks again.
      field.focus = asked;
   }
   // SAFETY: the render's live `app`, and `state` as above.
   unsafe { field_keys::drawn(tf, id, state, app, keys) };
   #[cfg(all(x86_desktop, windows))]
   // SAFETY: as above, and the editor is not leased mid-render either.
   unsafe {
      field_keys::put_link(tf, id, state, app);
   }
   'sync: {
      if let Some(fill) = fill {
         // SAFETY: the render's live `app` and `window`, with `PAGE_FIELDS`
         // released above.
         unsafe { set_field_text(app, window, &entity, &fill) };
         let mut fields = PAGE_FIELDS.lock().unwrap_or_else(PoisonError::into_inner);
         if let Some(field) = fields.get_mut(id) {
            field.written = Some(fill);
         }
         drop(fields);
         break 'sync;
      }

      // SAFETY: `state` is the live `FieldState` behind `entity`, if any.
      if unsafe { field_has_pending(tf, state) } {
         break 'sync;
      }

      // SAFETY: as above.
      let Some(text) = (unsafe { read_field_text(app, &entity) }) else {
         log::warn!("page field {id}: native text read failed");
         break 'sync;
      };

      let mut fields = PAGE_FIELDS.lock().unwrap_or_else(PoisonError::into_inner);
      let Some(field) = fields.get_mut(id) else {
         break 'sync;
      };
      let changed = if let Some(written) = field.written.take() {
         let changed = text != written;
         field.seen.clone_from(&text);
         changed
      } else {
         let changed = text != field.seen;
         if changed {
            field.seen.clone_from(&text);
         }
         changed
      };
      if changed {
         if field.reported.len() == MOST_REPORTED {
            field.reported.pop_front();
         }
         field.reported.push_back(text.clone());
      }
      drop(fields);

      if changed {
         let on_change = Arc::clone(on_change);
         page_work(move || on_change(text));
      }
   }

   // SAFETY: `entity` is a live `Entity<FieldState>` mapped in this GPUI app,
   // and `multiline` matches the field's section shape.
   Some(unsafe { field_element(tf, entity, multiline.then_some(SETTING_ROWS), placeholder) })
}

/// Puts the text cursor in the field at `state`, so typing goes to it at once.
/// False while its editor's focus can't be told, as before GPUI laid it out
/// where only the caret observer knows it.
///
/// # Safety
///
/// `state` is a live `FieldState`, null or the lookup's sentinel, with the
/// render's live `app` and `window`.
unsafe fn focus_field(
   tf: &TextFieldSymbols,
   state: *const c_void,
   app: *mut c_void,
   window: *mut c_void,
) -> bool {
   let Some(at) = tf.layout.editor_id.filter(|_| state as usize > 1) else {
      return false;
   };
   // SAFETY: the locator found the id of the field's editor, an
   // `Entity<RichTextState>` like the message box's, at `at`, and the caller
   // lends its live App and Window.
   unsafe {
      let editor = state.cast::<u8>().add(at);
      if crate::composer::draft::reads_focus() {
         let focus = crate::composer::draft::editor_focus(editor, app.cast());
         if focus != 0 {
            crate::composer::draft::restore_focus(window, focus, true);
            return true;
         }
      }
      #[cfg(any(x86_desktop, target_os = "macos"))]
      let focused = crate::ctrl_enter::focus(window.cast(), editor.cast::<u64>().read_unaligned());
      #[cfg(not(any(x86_desktop, target_os = "macos")))]
      let focused = false;
      focused
   }
}

/// A one-line text box of the runtime's own with its current text, kept under
/// `id` for as long as Discord runs. `on_change` hears each new text.
///
/// # Safety
///
/// `window` and `app` are the live ones of the render this is called in.
#[cfg(x86_desktop)]
pub unsafe fn own_field(
   window: *mut c_void,
   app: *mut c_void,
   id: &str,
   placeholder: &'static str,
   on_change: &Arc<dyn Fn(String) + Send + Sync>,
) -> Option<(RawAnyElement, String)> {
   let spec = PageFieldSpec {
      id,
      initial: "",
      placeholder,
      multiline: false,
      set: 0,
      focus: 0,
      keys: None,
      on_change,
   };
   // SAFETY: the caller's live `window` and `app`.
   let element = unsafe { page_field(window, app, &spec) }?;
   let entity = ensure_page_field(app, window, id, false, placeholder)?;
   // SAFETY: the field's own entity, which nothing leases during a render.
   let text = unsafe { read_field_text(app, &entity) }.unwrap_or_default();
   Some((element, text))
}

/// A hosted `TextArea` `rows` lines tall, or a `TextInput` without `rows`,
/// for `entity`. Builds from 2383 keep `placeholder` in the element rather
/// than the field.
unsafe fn field_element(
   tf: &TextFieldSymbols,
   entity: RawEntity,
   rows: Option<u8>,
   placeholder: &'static str,
) -> RawAnyElement {
   let mut any = MaybeUninit::<RawAnyElement>::uninit();
   if let Some(lines) = rows {
      let mut ta = RawTextArea::zeroed();
      // SAFETY: `entity` is a live handle and `ta` is a zeroed local the
      // constructor writes an initialised `RawTextArea` into.
      crate::composer::fields::ours(|| unsafe {
         (tf.text_area_new)(&raw mut ta, &raw const entity);
      });
      if let Some(rows) = tf.layout.text_area_rows {
         ta.put(rows, [1u8, lines]);
         ta.put(rows + 2, [1u8, lines]);
      }
      // The constructor leaves the slot `None`, so nothing is dropped.
      if let Placeholders::Elements { text_area, .. } = tf.layout.placeholders {
         ta.put(text_area, SharedString::from_static(placeholder));
      }
      // SAFETY: constructor initialized `ta`; `text_area_into_any` initializes
      // all of `any` before it is read.
      unsafe { (tf.text_area_into_any)(any.as_mut_ptr(), &raw mut ta) };
   } else {
      let mut ti = RawTextInput::zeroed();
      // SAFETY: `entity` is a live handle and `ti` is a zeroed local the
      // constructor writes an initialised `RawTextInput` into.
      crate::composer::fields::ours(|| unsafe {
         (tf.text_input_new)(&raw mut ti, &raw const entity);
      });
      if let Placeholders::Elements { text_input, .. } = tf.layout.placeholders {
         ti.put(text_input, SharedString::from_static(placeholder));
      }
      // SAFETY: constructor initialized `ti`; `text_input_into_any` initializes
      // all of `any` before it is read.
      unsafe { (tf.text_input_into_any)(any.as_mut_ptr(), &raw mut ti) };
   }
   // SAFETY: the matching `*_into_any` call initialized all of `any` before it
   // is read; whichever branch ran wrote a `RawAnyElement`.
   unsafe { any.assume_init() }
}

#[expect(
   clippy::too_many_lines,
   reason = "assembles the single active native Mana Modal and scrim overlay"
)]
fn build_overlay(window: *mut c_void, app: *mut c_void) -> Option<RawDiv> {
   let msym = MODAL_SYM.get()?;

   let RenderFrame {
      snapshot: modal_snapshot,
      progress,
      animating,
      interactive,
      instance_id,
   } = active_modal().render_frame(Instant::now())?;
   // The frame took the field's starting text; a frame that bails before
   // drawing the field gives it back for the next one.
   let mut keep_init = KeepInit(
      match &modal_snapshot {
         Snapshot::CodeEditor(ed) => ed.pending_init.clone(),
         Snapshot::InstallUrl(inst) => inst.pending_init.clone(),
         _ => None,
      }
      .map(|init| (instance_id, init)),
   );
   if animating {
      schedule_next_frame(window, app);
   }
   panes::start_frame();

   let append = |div: &mut RawDiv, child: RawDiv| {
      *div = gpui::push_div(std::mem::replace(div, RawDiv::zeroed()), child);
   };
   let footer_button = |id: &str, label: &str, variant: BtnVariant, action: ModalAction| {
      make_modal_button(id, label, variant, BtnSize::Medium, action)
   };

   let mut head: Option<RawDiv> = None;
   let (title, subtitle, size_code, body_opt, footer_buttons): (
      String,
      Option<String>,
      u8,
      Option<RawDiv>,
      Vec<RawButton>,
   ) = match modal_snapshot {
      // By the page's own id rather than the modal's, which a replacement
      // keeps: a slider settling on the old page would draw in the new one.
      Snapshot::Page(page, spec) => {
         let body = build_page_body(
            msym,
            &spec,
            page,
            BodyWidth::Fitted(PAGE_WIDTH),
            window,
            app,
            interactive,
         )
         .and_then(|body| panes::fit_short_window(msym, body, page, window, app));
         head = spec.sections.iter().enumerate().find_map(|(section, found)| {
            let ModalSection::Head {
               page,
               root,
               on_event,
            } = found
            else {
               return None;
            };
            let tree = Tree {
               msym,
               page: *page,
               section,
               on_event,
               width: BodyWidth::Fitted(PAGE_WIDTH),
               window,
               app,
               compact: false,
               interactive,
               listing: Listing::Off,
            };
            tree.build(root)
         });
         let buttons = spec.sections.iter().filter_map(|section| {
            match section {
               ModalSection::Footer(buttons) => Some(buttons),
               _ => None,
            }
         });
         let mut buttons = buttons.peekable();
         let has_footer = buttons.peek().is_some();
         let buttons = buttons.flatten().collect::<Vec<_>>();
         let frame = spec.sections.iter().find_map(|section| {
            match section {
               ModalSection::Dialog { subtitle, size } => Some((subtitle.clone(), *size)),
               _ => None,
            }
         });
         // A page with a main action closes on Cancel left of it, as Discord's
         // own dialogs do; others close on Close, rightmost. A plugin's dialog
         // has the footer it built, even when deliberately empty, or Close.
         let dialog = frame.is_none() && buttons.iter().any(|button| button.primary);
         let close = !dialog && (frame.is_none() || !has_footer);
         let mut footer = Vec::new();
         if dialog {
            footer.extend(footer_button(
               "sunbird-modal-close",
               "Cancel",
               BtnVariant::Secondary,
               ModalAction::Close,
            ));
         }
         for (index, button) in buttons.into_iter().enumerate() {
            let variant = button.look.unwrap_or(if button.danger {
               BtnVariant::Critical
            } else if button.primary {
               BtnVariant::Primary
            } else {
               BtnVariant::Secondary
            });
            footer.extend(footer_button(
               &format!("sunbird-page-footer-{index}"),
               &button.label,
               variant,
               ModalAction::PageButton(Arc::clone(&button.on_press)),
            ));
         }
         if close {
            footer.extend(footer_button(
               "sunbird-modal-close",
               "Close",
               BtnVariant::Secondary,
               ModalAction::Close,
            ));
         }
         // Mana's `ModalSize`, 400, 480, 680 and 960 wide: Choice dialogs are
         // medium and pages large.
         let (subtitle, size) = frame.map_or((None, 3), |(subtitle, size)| {
            let size = match size {
               DialogSize::Narrow => 0,
               DialogSize::Small => 1,
               DialogSize::Medium => 2,
               DialogSize::Large => 3,
               DialogSize::ExtraLarge => 4,
            };
            (subtitle, size)
         });
         // Extra large, as wide as 1280px.
         let lists = |section: &ModalSection| matches!(section, ModalSection::RoleDetails(_));
         let size = if spec.sections.iter().any(lists) {
            4
         } else {
            size
         };
         (spec.title, subtitle, size, body, footer)
      },
      Snapshot::Choice(spec) => {
         // A dialog's options are its footer buttons, the first one rightmost
         // like Discord's own confirms. A picker keeps its list in the body.
         // Either closes from the header's X.
         let dialog = spec
            .sections
            .iter()
            .any(|section| matches!(section, ModalSection::Text { .. }));
         let mut sections = Vec::with_capacity(spec.sections.len());
         let mut footer = Vec::new();
         for section in spec.sections {
            match section {
               ModalSection::Buttons { buttons, .. } if dialog => {
                  for (index, button) in buttons.into_iter().enumerate().rev() {
                     let variant = if button.danger {
                        BtnVariant::Critical
                     } else if index == 0 {
                        BtnVariant::Primary
                     } else {
                        BtnVariant::Secondary
                     };
                     footer.extend(footer_button(
                        &format!("sunbird-choice-{index}"),
                        &button.label,
                        variant,
                        ModalAction::PageButton(button.on_press),
                     ));
                  }
               },
               other => sections.push(other),
            }
         }
         let spec = PageModalSpec {
            title: spec.title,
            sections,
            frames: Vec::new(),
         };
         let body = build_page_body(
            msym,
            &spec,
            instance_id,
            BodyWidth::Fitted(PAGE_WIDTH),
            window,
            app,
            interactive,
         );
         (spec.title, None, 2, body, footer)
      },
      Snapshot::CodeEditor(ed) => {
         let mut body = gpui::v_stack(10.0);
         if let Some(ref mut b) = body {
            gpui::style_div(b, |s| s.length(s.at.size[0], W_FULL));
            if let Some((msg, color)) = ed.status.line()
               && let Some(st) = plain_text_div(msg, Some(color), 13.0)
            {
               append(b, st);
            }
            if let Some(excerpt) = &ed.excerpt
               && let Some(lines) = numbered_code_box(
                  msym,
                  "sunbird-edit-excerpt",
                  excerpt.first,
                  &CodeLines::of(&excerpt.text),
                  excerpt.caret,
               )
            {
               append(b, lines);
            }
            if let Some(code) = &ed.preview {
               if let Some(view) = numbered_code_box(msym, "sunbird-edit-preview", 1, code, None) {
                  append(b, view);
               }
            } else if let Some(tf) = FIELD_SYM.get()
               && let Some(ent) =
                  unsafe { ensure_field_entity(app, window, FieldSlot::Code, CODE_PLACEHOLDER) }
            {
               if let Some(init) = &ed.pending_init {
                  // SAFETY: the render's live `app` and `window`, and `ent` is
                  // the editor's field, which nothing leases here.
                  unsafe { set_field_text(app, window, &ent, init) };
               }
               // Unset, Mana shows a few lines; fix it at a page of code.
               // SAFETY: `ent` is the live editor field's entity.
               let mut ta_any =
                  unsafe { field_element(tf, ent, Some(EDITOR_ROWS), CODE_PLACEHOLDER) };
               if let Some(mut wrap) = gpui::v_stack(4.0) {
                  gpui::style_div(&mut wrap, |s| {
                     s.length(s.at.size[0], W_FULL);
                     s.shared_string(s.at.font_family, SharedString::from_static(MONO_FONT));
                     s.length(s.at.font_size, gpui_px(12.5));
                  });
                  if gpui::push_any(&mut wrap, &mut ta_any) {
                     append(b, wrap);
                  }
               }
            } else if let Some(msg) = plain_text_div(
               "Native TextArea could not be resolved on this Discord build.",
               Some(col_error()),
               13.5,
            ) {
               append(b, msg);
            }
         }
         let preview = if ed.preview.is_some() {
            "Edit"
         } else {
            "Preview"
         };
         let footer = [
            footer_button(
               "sunbird-edit-cancel",
               "Cancel",
               BtnVariant::Secondary,
               ModalAction::Close,
            ),
            footer_button(
               "sunbird-edit-copy",
               "Copy Source",
               BtnVariant::Secondary,
               ModalAction::CopyCode,
            ),
            footer_button(
               "sunbird-edit-preview",
               preview,
               BtnVariant::Secondary,
               ModalAction::TogglePreview,
            ),
            footer_button(
               "sunbird-edit-save",
               "Save & Reload",
               BtnVariant::Primary,
               ModalAction::SaveCode(ed.id, ed.plugin.clone()),
            ),
         ];
         (
            format!("Edit Plugin · {}", ed.plugin),
            None,
            3,
            body,
            footer.into_iter().flatten().collect(),
         )
      },
      Snapshot::InstallUrl(inst) => {
         let mut body = gpui::v_stack(10.0);
         if let Some(ref mut b) = body {
            gpui::style_div(b, |s| s.length(s.at.size[0], W_FULL));
            let (slot, placeholder) = match &inst.target {
               FieldTarget::Install => (FieldSlot::Url, "https://example.com/plugin.js"),
               FieldTarget::Prompt(_) => (FieldSlot::Prompt, ""),
            };
            if let Some(tf) = FIELD_SYM.get()
               && let Some(ent) = unsafe { ensure_field_entity(app, window, slot, placeholder) }
            {
               if let Some(init) = &inst.pending_init {
                  // SAFETY: the render's live `app` and `window`, and `ent` is
                  // the one-line field, which nothing leases here.
                  unsafe { set_field_text(app, window, &ent, init) };
                  #[cfg(any(x86_desktop, target_os = "macos"))]
                  FOCUS_FIELD.store(true, Ordering::Release);
               }
               #[cfg(any(x86_desktop, target_os = "macos"))]
               // SAFETY: as above.
               if interactive
                  && FOCUS_FIELD.load(Ordering::Acquire)
                  && unsafe { focus_field(tf, field_ptr(app, &ent), app, window) }
               {
                  FOCUS_FIELD.store(false, Ordering::Release);
               }
               // SAFETY: `ent` is the live URL field's entity.
               let mut ti_any = unsafe { field_element(tf, ent, None, placeholder) };
               if let Some(mut wrap) = gpui::v_stack(4.0) {
                  gpui::style_div(&mut wrap, |s| s.length(s.at.size[0], W_FULL));
                  if gpui::push_any(&mut wrap, &mut ti_any) {
                     append(b, wrap);
                  }
               }
            } else if let Some(msg) = plain_text_div(
               "Native TextInput could not be resolved on this Discord build.",
               Some(col_error()),
               13.5,
            ) {
               append(b, msg);
            }
            if let Some((msg, color)) = inst.status.line()
               && let Some(st) = plain_text_div(msg, Some(color), 13.0)
            {
               append(b, st);
            }
         }
         let mut footer = Vec::from_iter(footer_button(
            "sunbird-url-cancel",
            "Cancel",
            BtnVariant::Secondary,
            ModalAction::Close,
         ));
         if !matches!(inst.status, FieldStatus::Working(_)) {
            let submit = match &inst.target {
               FieldTarget::Install => "Install Plugin",
               FieldTarget::Prompt(prompt) => prompt.submit,
            };
            footer.extend(footer_button(
               "sunbird-url-install",
               submit,
               BtnVariant::Primary,
               ModalAction::SubmitInstallUrl,
            ));
         }
         let (title, subtitle) = match &inst.target {
            FieldTarget::Prompt(prompt) => (prompt.title.clone(), None),
            FieldTarget::Install => {
               (
                  "Install Plugin from URL".to_owned(),
                  Some(
                     "Paste an https:// URL pointing to a Cindercord .js or .wasm plugin."
                        .to_owned(),
                  ),
               )
            },
         };
         (title, subtitle, 2, body, footer)
      },
   };

   let mut body_div = body_opt?;
   let close_rc = gpui::alloc_rc_u64(0)?;

   // Build `mana_html::hosted::modal::Modal`.
   let at = &msym.layout;
   let title_ss = SharedString::from_str(&title);
   let mut m = RawModal::zeroed();
   // SAFETY: `Modal::new` builds into a buffer that fits a `Modal`.
   unsafe { (msym.modal_new)(&raw mut m, &raw const title_ss) };
   m.put(at.scale, size_code);
   if let Some(sub) = subtitle {
      m.put(at.subtitle, SharedString::from_str(&sub));
   }
   m.put(at.on_close, close_rc);
   m.put(at.on_close + 8, &raw const MODAL_CLOSE_VTBL);
   // SAFETY: `modal_child_div`, `modal_footer_button` and `modal_into_any`
   // take the `Modal` by value and return it through buffers that fit it.
   let modal_any = unsafe {
      let mut next = RawModal::zeroed();
      (msym.modal_child_div)(&raw mut next, &raw mut m, &raw mut body_div);
      let mut m = next;

      for mut btn in footer_buttons {
         let mut next = RawModal::zeroed();
         (msym.modal_footer_button)(&raw mut next, &raw mut m, &raw mut btn);
         m = next;
      }

      let mut any = MaybeUninit::<RawAnyElement>::uninit();
      (msym.modal_into_any)(any.as_mut_ptr(), &raw mut m);
      any.assume_init()
   };

   // A theme whose modal surface is see-through leaves the card see-through,
   // with the chat showing through its text under a scrim that only dims it.
   // An opaque floor right under the modal keeps it solid. It wraps the modal
   // itself, inside the scale and fade, so it always has the card's size and
   // moves with it; its corners stay inside the card's own.
   let floor = crate::mana_theme::card_floor_color();
   let modal_any = if floor.is_some() || head.is_some() {
      let mut backed = gpui::raw_div()?;
      gpui::style_div(&mut backed, |s| {
         s.set(s.at.display, DISPLAY_FLEX);
         if let Some(floor) = floor {
            s.solid_background(floor);
         }
         s.lengths(&s.at.corner_radii, gpui_px(CARD_FLOOR_RADIUS));
      });
      let mut modal_any = modal_any;
      if !gpui::push_any(&mut backed, &mut modal_any) {
         return None;
      }
      if let Some(head) = head {
         let mut over = gpui::raw_div()?;
         gpui::style_div(&mut over, |s| {
            s.set(s.at.position, POSITION_ABSOLUTE);
            s.length(s.at.inset[0], gpui_px(HEAD_TOP));
            s.length(s.at.inset[1], gpui_px(0.0));
            s.length(s.at.inset[3], gpui_px(0.0));
         });
         backed = gpui::push_div(backed, gpui::push_div(over, head));
      }
      gpui::div_any(backed)?
   } else {
      modal_any
   };

   let alpha = progress.clamp(0.0, 1.0);
   let mut scrim = gpui::raw_div()?;
   gpui::style_div(&mut scrim, |s| {
      s.set(s.at.position, POSITION_ABSOLUTE);
      s.lengths(&s.at.inset, gpui_px(0.0));
      s.lengths(&s.at.size, W_FULL);
      s.set(s.at.display, DISPLAY_FLEX);
      s.set(s.at.align_items, ALIGN_CENTER);
      s.set(s.at.justify_content, ALIGN_CENTER);
      s.solid_background([0.0, 0.0, 0.0, 0.68 * alpha]);
   });
   let mut card = gpui::raw_div()?;
   // Keep ScaleFade mounted at progress 1.0 once settled so layout does not shift.
   let mut wrapped = match wrap_scale_fade(modal_any, progress, instance_id) {
      Ok(scaled) => {
         gpui::style_div(&mut card, |s| s.set(s.at.display, DISPLAY_FLEX));
         scaled
      },
      Err(raw) => {
         gpui::style_div(&mut card, |s| {
            s.set(s.at.display, DISPLAY_FLEX);
            if alpha < 1.0 {
               s.float(s.at.opacity, alpha);
            }
         });
         raw
      },
   };
   if !gpui::push_any(&mut card, &mut wrapped) {
      return None;
   }
   if interactive {
      on_mouse_down(&mut scrim, &SCRIM_PRESS_VTBL);
      on_mouse_down(&mut card, &CARD_PRESS_VTBL);
   }

   scrim = gpui::push_div(scrim, card);
   if let Some(menu) = panes::take_menu(false) {
      scrim = gpui::push_div(scrim, menu);
   }
   // SAFETY: this render's live window and app.
   if let Some(menu) = unsafe { crate::popout::build_menu(window, app) } {
      scrim = gpui::push_div(scrim, menu);
   }
   keep_init.0 = None;
   Some(scrim)
}

/// GPUI's `JustifyContent::SpaceAround`, as `StyleRefinement` stores it.
const SPACE_AROUND: u8 = 8;

/// The window's height a dialog's scrolling part leaves to its header, its
/// footer, a field above it and the space around it.
const SCROLL_CHROME: f32 = 344.0;

/// The space at a dialog's sides.
const DIALOG_SIDE: f32 = 24.0;

/// What the space between a page's rows lacks of the space Discord leaves over
/// a dialog's scrolling part.
const DIALOG_GAP: f32 = 12.0;

/// The least height that cap leaves.
const SCROLL_LEAST: f32 = 160.0;
/// What marks a picked picture.
const TICK: &str = r##"<svg width="12" height="12" viewBox="0 0 24 24"><path fill="none" stroke="#ffffff" stroke-width="4" stroke-linecap="round" stroke-linejoin="round" d="M5 13l5 5L20 7"/></svg>"##;

/// How far below its own top a dialog draws its title.
const HEAD_TOP: f32 = 24.0;

/// A field's starting text that goes back to its modal when dropped, unless
/// the frame that took it drew it.
struct KeepInit(Option<(u64, String)>);

impl Drop for KeepInit {
   fn drop(&mut self) {
      let Some((instance_id, text)) = self.0.take() else {
         return;
      };
      let mut state = active_modal();
      // A modal that replaced this one keeps its own text.
      if state.instance_id == instance_id {
         match state.active.as_mut() {
            Some(ActiveModal::CodeEditor(editor)) => {
               editor.pending_init.get_or_insert(text);
            },
            Some(ActiveModal::InstallUrl(install)) => {
               install.pending_init.get_or_insert(text);
            },
            _ => {},
         }
      }
      drop(state);
   }
}

#[cfg(test)]
mod tests {
   #[test]
   fn a_thumb_stops_on_the_nearest_mark() {
      let marks = [5.0, 10.0, 15.0, 30.0, 60.0].map(|value| {
         phoenix_runtime::SliderMark { value, label: None }
      });
      for (at, stop) in [(5.0, 5.0), (20.0, 15.0), (25.0, 30.0), (44.0, 30.0), (46.0, 60.0)] {
         assert_eq!(super::nearest_mark(at, &marks), Some(stop));
      }
      assert_eq!(super::nearest_mark(5.0, &[]), None);
   }

   #[test]
   fn a_dialog_over_a_dialog_gives_it_back() {
      use std::time::Instant;

      use super::{
         ActiveModal,
         ModalState,
         PageModalSpec,
      };

      let page = |id| {
         ActiveModal::Page {
            id,
            spec: PageModalSpec {
               title:    id.to_string(),
               sections: Vec::new(),
               frames:   Vec::new(),
            },
         }
      };
      let shown = |state: &ModalState| {
         match state.active.as_ref() {
            Some(ActiveModal::Page { id, .. }) => Some(*id),
            _ => None,
         }
      };
      let now = Instant::now();
      let mut state = ModalState::empty();
      state.open_over(page(1), now);
      assert_eq!(state.beneath.len(), 0, "nothing was open to cover");
      state.open_over(page(2), now);
      state.open_over(page(3), now);
      assert_eq!(shown(&state), Some(3));

      assert!(state.drop_beneath(2));
      assert!(!state.drop_beneath(2));
      assert!(state.close(now));
      assert_eq!(shown(&state), Some(1));
      assert!(state.closing.is_none());

      assert!(state.close(now));
      assert_eq!(shown(&state), None);
      assert!(state.closing.is_some(), "the last one fades out");
   }

   #[test]
   fn finished_work_closes_only_the_dialog_it_started_in() {
      use std::{
         sync::Arc,
         time::Instant,
      };

      use super::{
         ActiveModal,
         Choice,
         CodeEditorModal,
         FieldStatus,
         FieldTarget,
         InstallUrlModal,
         ModalState,
         PageModalSpec,
      };

      let page = || {
         PageModalSpec {
            title:    String::new(),
            sections: Vec::new(),
            frames:   Vec::new(),
         }
      };
      let install = |id| {
         ActiveModal::InstallUrl(InstallUrlModal {
            id,
            target: FieldTarget::Install,
            pending_init: None,
            status: FieldStatus::Idle,
            under: None,
         })
      };
      let editor = |id| {
         ActiveModal::CodeEditor(CodeEditorModal {
            id,
            plugin: String::new(),
            pending_init: None,
            status: FieldStatus::Idle,
            excerpt: None,
            preview: None,
            under: Some((9, page())),
         })
      };
      let now = Instant::now();

      for dialog in [install(1), editor(1)] {
         let mut state = ModalState::empty();
         state.open(dialog, now);
         state.open(
            ActiveModal::Choice {
               spec:   page(),
               choice: Arc::new(Choice::new()),
               under:  None,
            },
            now,
         );
         assert!(!state.close_field(1, now));
         assert!(matches!(state.active, Some(ActiveModal::Choice { .. })));
      }

      let mut state = ModalState::empty();
      state.open(install(1), now);
      state.open(install(2), now);
      assert!(!state.close_field(1, now));
      assert!(state.close_field(2, now));
      assert!(state.active.is_none());

      state.open(editor(3), now);
      assert!(state.close_field(3, now));
      assert!(matches!(state.active, Some(ActiveModal::Page { id: 9, .. })));
      assert!(!state.close_field(3, now));
   }

   #[test]
   fn an_update_retires_only_the_sliders_it_dropped() {
      use phoenix_runtime::{
         Align,
         PageKind,
         PageNode,
         Space,
      };

      use super::{
         PAGE_SLIDERS,
         PageSliderState,
         RawEntity,
         retire_sliders,
      };

      let state = || {
         PageSliderState {
            entity: RawEntity {
               id_lo: 0,
               id_hi: 0,
               rest:  [0; 3],
            },
            set:    [0.0; 4],
            seen:   0.0,
         }
      };
      let slider = |key| {
         PageNode {
            key,
            kind: PageKind::Slider {
               min:   0.0,
               max:   1.0,
               step:  0.0,
               value: 0.0,
               marks: Vec::new(),
            },
            children: Vec::new(),
            extras: phoenix_runtime::NodeExtras::NONE,
         }
      };
      let (page, other) = (0x5eed_0001_u64, 0x5eed_0002_u64);
      let freed = {
         let mut held = PAGE_SLIDERS.lock().unwrap();
         for id in [
            format!("sunbird-tree-{page}-1"),
            format!("sunbird-tree-{page}-2"),
            format!("sunbird-tree-{page}-3"),
            format!("sunbird-tree-{other}-2"),
         ] {
            held.live.insert(id, state());
         }
         held.free.len()
      };
      // Key 1 stays a slider, key 2 becomes a column and key 3 is gone.
      let tree = PageNode {
         key:      2,
         kind:     PageKind::Column {
            gap:   Space::None,
            align: Align::Start,
         },
         children: vec![slider(1)],
         extras: phoenix_runtime::NodeExtras::NONE,
      };
      retire_sliders(page, Some(&tree));
      let held = PAGE_SLIDERS.lock().unwrap();
      assert!(held.live.contains_key(&format!("sunbird-tree-{page}-1")));
      assert!(!held.live.contains_key(&format!("sunbird-tree-{page}-2")));
      assert!(!held.live.contains_key(&format!("sunbird-tree-{page}-3")));
      assert!(held.live.contains_key(&format!("sunbird-tree-{other}-2")));
      assert_eq!(held.free.len(), freed + 2);
   }

   #[test]
   fn a_field_follows_new_values_but_not_echoes() {
      use std::collections::VecDeque;

      let mut given = String::new();
      let mut reported: VecDeque<String> = ["a", "ab", "abc"].map(String::from).into();
      // Echoes trail the keyboard and leave the typed text alone.
      assert!(!super::follows(&mut given, &mut reported, "a"));
      assert!(!super::follows(&mut given, &mut reported, "ab"));
      assert_eq!(reported, ["abc"]);
      // The same value again is no change.
      assert!(!super::follows(&mut given, &mut reported, "ab"));
      // A value the box never reported is the plugin setting it.
      assert!(super::follows(&mut given, &mut reported, ""));
      assert_eq!(reported, VecDeque::<String>::new());
      assert!(super::follows(&mut given, &mut reported, "AB"));
   }

   #[test]
   fn coalesce_folds_whitespace_and_same_colors() {
      let tokens = [
         (1, "  "),
         (2, "\"k\""),
         (3, ":"),
         (1, " "),
         (4, "1"),
         (4, "2"),
         (3, ","),
      ];
      assert_eq!(super::coalesce(tokens.into_iter()), vec![
         (2, "  \"k\"".to_owned()),
         (3, ": ".to_owned()),
         (4, "12".to_owned()),
         (3, ",".to_owned()),
      ]);
   }

   const CODE: &str = "// @name p\n\"use strict\";\nconst a = 1;\nconst b = ;\nphoenix.log(a);\n\n";

   #[test]
   fn an_excerpt_holds_the_lines_around_the_error() {
      let excerpt = super::Excerpt::of(CODE, super::At::Line {
         line:   4,
         column: 11,
      })
      .unwrap();
      assert_eq!(excerpt.first, 2);
      assert_eq!(
         excerpt.text,
         "\"use strict\";\nconst a = 1;\nconst b = ;\nphoenix.log(a);\n"
      );
      assert_eq!(excerpt.caret, Some((4, 11)));
      let top = super::Excerpt::of(CODE, super::At::Line {
         line:   1,
         column: 1,
      })
      .unwrap();
      assert_eq!((top.first, top.text.lines().count()), (1, 3));
   }

   #[test]
   fn an_excerpt_at_the_end_shows_the_last_code() {
      let excerpt = super::Excerpt::of(CODE, super::At::End).unwrap();
      assert_eq!(excerpt.first, 3);
      assert_eq!(excerpt.text, "const a = 1;\nconst b = ;\nphoenix.log(a);");
      assert_eq!(excerpt.caret, None);
      assert_eq!(super::Excerpt::of(CODE, super::At::Nowhere), None);
   }

   #[test]
   fn code_lines_keep_a_comment_across_lines() {
      use phoenix_runtime::highlight::Kind::{
         Comment,
         Plain,
      };
      let code = super::CodeLines::of("a /* x\ny */ b\r\n\tc");
      assert_eq!(code.tokens, vec![
         vec![(Plain, "a ".to_owned()), (Comment, "/* x".to_owned())],
         vec![(Comment, "y */".to_owned()), (Plain, " b".to_owned())],
         vec![(Plain, "    c".to_owned())],
      ]);
      assert_eq!(code.text, ["a /* x", "y */ b", "\tc"]);
   }

   #[test]
   fn the_caret_counts_tabs_as_drawn() {
      assert_eq!(super::caret_indent("\tconst b = ;", 12), 14);
      assert_eq!(super::caret_indent("x", 1), 0);
   }

   #[test]
   fn select_actions_keep_a_stable_id_across_frames_until_cleared() {
      use std::sync::{
         Arc,
         atomic::{
            AtomicUsize,
            Ordering,
         },
      };

      let first_hits = Arc::new(AtomicUsize::new(0));
      let first_counter = Arc::clone(&first_hits);
      let fp = super::select_fingerprint([("recent", "Most recent"), ("custom", "Custom")]);
      let id = super::register_select_action(
         "sunbird-set-pin-dms-pinOrder",
         fp,
         vec![Arc::new(move || {
            first_counter.fetch_add(1, Ordering::Relaxed);
         })],
      );

      for _ in 0..3 {
         super::modal_actions().advance_frame();
      }

      let Some(super::ModalAction::Select(presses)) = super::lookup_modal_action(id) else {
         panic!("select action should survive frame eviction");
      };
      presses[0]();
      assert_eq!(first_hits.load(Ordering::Relaxed), 1);

      let second_hits = Arc::new(AtomicUsize::new(0));
      let second_counter = Arc::clone(&second_hits);
      let same_id = super::register_select_action(
         "sunbird-set-pin-dms-pinOrder",
         fp,
         vec![Arc::new(move || {
            second_counter.fetch_add(1, Ordering::Relaxed);
         })],
      );
      assert_eq!(same_id, id);

      let Some(super::ModalAction::Select(updated)) = super::lookup_modal_action(id) else {
         panic!("re-registered select action should remain registered");
      };
      updated[0]();
      assert_eq!(first_hits.load(Ordering::Relaxed), 1);
      assert_eq!(second_hits.load(Ordering::Relaxed), 1);

      // Reordering or replacing options must allocate a new id and invalidate
      // the previous id so stale popups cannot invoke the wrong choice.
      let reordered_fp =
         super::select_fingerprint([("custom", "Custom"), ("recent", "Most recent")]);
      let new_id = super::register_select_action(
         "sunbird-set-pin-dms-pinOrder",
         reordered_fp,
         vec![Arc::new(|| {})],
      );
      assert_ne!(new_id, id);
      assert!(super::lookup_modal_action(id).is_none());
      assert!(super::lookup_modal_action(new_id).is_some());

      super::clear_modal_selects();
      assert!(super::lookup_modal_action(id).is_none());
   }

   #[test]
   fn an_install_only_finishes_its_own_field() {
      use std::{
         sync::Arc,
         time::{
            Duration,
            Instant,
         },
      };

      use super::{
         ActiveModal,
         Choice,
         FieldStatus,
         FieldTarget,
         InstallUrlModal,
         ModalState,
         PageModalSpec,
      };

      let mut state = ModalState::empty();
      let first = Arc::new(());
      let second = Arc::new(());
      let field = |id| {
         ActiveModal::InstallUrl(InstallUrlModal {
            id:           1,
            target:       FieldTarget::Install,
            pending_init: None,
            status:       FieldStatus::Working(id),
            under:        None,
         })
      };

      state.open(field(Arc::clone(&first)), Instant::now());
      assert!(state.finish_install(&first, None));
      assert!(state.active.is_none());

      state.open(field(Arc::clone(&second)), Instant::now());
      assert!(!state.finish_install(&first, None));
      assert!(!state.finish_install(&first, Some("stale".into())));
      assert!(state.finish_install(&second, Some("failed".into())));
      assert!(
         matches!(&state.active, Some(ActiveModal::InstallUrl(inst)) if matches!(&inst.status, FieldStatus::Failed(msg) if msg == "failed"))
      );

      let choice = Arc::new(Choice::new());
      state.open(
         ActiveModal::Choice {
            spec:   PageModalSpec {
               title:    String::new(),
               sections: Vec::new(),
               frames:   Vec::new(),
            },
            choice: Arc::clone(&choice),
            under:  None,
         },
         Instant::now(),
      );
      assert!(!state.finish_install(&second, None));
      assert!(matches!(state.active, Some(ActiveModal::Choice { .. })));
      assert_eq!(choice.wait(Duration::ZERO), None);
   }
}
