//! Discord's interface as Windows UI Automation has it.

use std::{
   ffi::c_void,
   fmt::Write as _,
   ptr,
};

use crate::audio::com::{
   self,
   Apartment,
   CLSCTX_ALL,
   CoCreateInstance,
   Com,
   Guid,
   HResult,
   Object,
   check,
   method,
   out_object,
};

static CUI_AUTOMATION: Guid = Guid(0xFF48_DBA4, 0x60EF, 0x4201, [
   0xAA, 0x87, 0x54, 0x10, 0x3E, 0xEF, 0x59, 0x4E,
]);
static IUI_AUTOMATION: Guid = Guid(0x30CB_E57D, 0xD9D0, 0x452A, [
   0xAB, 0x13, 0x7A, 0xC5, 0xAC, 0x48, 0x25, 0xEE,
]);

const SUBTREE: i32 = 7;
const VALUE: i32 = 30045;
const EXPANDED: i32 = 30070;
const SELECTED: i32 = 30079;
const TOGGLED: i32 = 30086;
/// Bounds, role, name, focus, enabled, id, help text and offscreen, then the
/// states that only some roles have.
const PROPERTIES: [i32; 12] = [
   30001, 30003, 30005, 30008, 30010, 30011, 30013, 30022, VALUE, EXPANDED, SELECTED, TOGGLED,
];

/// Role names, from UI Automation's control type 50000 up.
const ROLES: [&str; 41] = [
   "Button",
   "Calendar",
   "CheckBox",
   "ComboBox",
   "Edit",
   "Hyperlink",
   "Image",
   "ListItem",
   "List",
   "Menu",
   "MenuBar",
   "MenuItem",
   "ProgressBar",
   "RadioButton",
   "ScrollBar",
   "Slider",
   "Spinner",
   "StatusBar",
   "Tab",
   "TabItem",
   "Text",
   "ToolBar",
   "ToolTip",
   "Tree",
   "TreeItem",
   "Custom",
   "Group",
   "Thumb",
   "DataGrid",
   "DataItem",
   "Document",
   "SplitButton",
   "Window",
   "Pane",
   "Header",
   "HeaderItem",
   "Table",
   "TitleBar",
   "Separator",
   "SemanticZoom",
   "AppBar",
];

#[repr(C)]
#[derive(Default)]
struct Rect {
   left:   i32,
   top:    i32,
   right:  i32,
   bottom: i32,
}

/// A `VARIANT`: its type, padding and a 16-byte union.
#[repr(C)]
struct Variant {
   kind:  u16,
   pad:   [u16; 3],
   value: [usize; 2],
}

const VT_I4: u16 = 3;
const VT_BSTR: u16 = 8;
const VT_BOOL: u16 = 11;

#[link(name = "oleaut32")]
unsafe extern "system" {
   fn SysAllocString(text: *const u16) -> *mut u16;
   fn SysFreeString(text: *mut u16);
   fn VariantClear(value: *mut Variant) -> HResult;
}

/// One element, in client pixels.
#[derive(Default, serde::Serialize)]
pub struct Node {
   pub depth:     usize,
   pub role:      &'static str,
   pub name:      String,
   #[serde(skip_serializing_if = "String::is_empty")]
   pub id:        String,
   #[serde(skip_serializing_if = "String::is_empty")]
   pub help:      String,
   #[serde(skip_serializing_if = "String::is_empty")]
   pub value:     String,
   pub x:         i32,
   pub y:         i32,
   pub w:         i32,
   pub h:         i32,
   /// Any of disabled, focused, offscreen, checked, selected and expanded.
   #[serde(skip_serializing_if = "Vec::is_empty")]
   pub states:    Vec<&'static str>,
   #[serde(skip)]
   pub offscreen: bool,
}

impl Node {
   /// Whether it takes up room on screen.
   pub const fn is_seen(&self) -> bool {
      !self.offscreen && self.w > 0 && self.h > 0
   }

   pub const fn covers(&self, x: i32, y: i32) -> bool {
      self.is_seen() && x >= self.x
         && x < self.x.saturating_add(self.w)
         && y >= self.y
         && y < self.y.saturating_add(self.h)
   }

   /// The element on one line, indented by its depth.
   pub fn line(&self) -> String {
      let mut line = format!("{}{} {:?}", "  ".repeat(self.depth), self.role, self.name);
      if !self.id.is_empty() {
         let _ = write!(line, " #{}", self.id);
      }
      let _ = write!(line, " {},{} {}x{}", self.x, self.y, self.w, self.h);
      for state in &self.states {
         let _ = write!(line, " {state}");
      }
      line
   }
}

/// What `POST /ui/press` does to an element.
#[derive(Clone, Copy, Default, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
   #[default]
   Invoke,
   Focus,
   Toggle,
   Expand,
   Collapse,
   Select,
   Scroll,
   Value,
}

/// The whole window, with the element behind each node. The elements are
/// declared, and so dropped, before the apartment they live in.
pub struct Tree {
   pub nodes: Vec<Node>,
   elements:  Vec<Object>,
   _com:      Apartment,
}

type Put = unsafe extern "system" fn(Com, i32) -> HResult;
type GetText = unsafe extern "system" fn(Com, *mut *mut u16) -> HResult;
type GetInt = unsafe extern "system" fn(Com, *mut i32) -> HResult;
type GetObject = unsafe extern "system" fn(Com, *mut Com) -> HResult;
type Plain = unsafe extern "system" fn(Com) -> HResult;

/// The text the getter at `slot` of an element answers.
fn text(element: &Object, slot: usize) -> String {
   let mut raw = ptr::null_mut();
   // SAFETY: `slot` is a cached text getter, which stores a string this
   // frees or leaves null.
   unsafe {
      if method::<GetText>(element.raw(), slot)(element.raw(), &raw mut raw) < 0 || raw.is_null() {
         return String::new();
      }
      let text = com::from_wide(raw);
      SysFreeString(raw);
      text
   }
}

/// The number the getter at `slot` answers, 0 when it fails.
fn int(element: &Object, slot: usize) -> i32 {
   let mut value = 0;
   // SAFETY: `slot` is a getter that stores one 32-bit number.
   unsafe { method::<GetInt>(element.raw(), slot)(element.raw(), &raw mut value) };
   value
}

/// A cached property as a number and a text, for what only some roles have.
fn property(element: &Object, id: i32) -> (Option<i32>, String) {
   type Get = unsafe extern "system" fn(Com, i32, *mut Variant) -> HResult;
   let mut value = Variant {
      kind:  0,
      pad:   [0; 3],
      value: [0; 2],
   };
   // SAFETY: slot 12 is `GetCachedPropertyValue`, which fills `value`; the
   // union is read by the type it says, and cleared once.
   unsafe {
      if method::<Get>(element.raw(), 12)(element.raw(), id, &raw mut value) < 0 {
         return (None, String::new());
      }
      let [a, b, c, d, ..] = value.value[0].to_le_bytes();
      let read = match value.kind {
         VT_I4 => (Some(i32::from_le_bytes([a, b, c, d])), String::new()),
         VT_BOOL => (Some(i32::from(a != 0)), String::new()),
         VT_BSTR if value.value[0] != 0 => {
            (
               None,
               com::from_wide(ptr::with_exposed_provenance(value.value[0])),
            )
         },
         _ => (None, String::new()),
      };
      VariantClear(&raw mut value);
      read
   }
}

fn states(element: &Object, role: &str, offscreen: bool) -> Vec<&'static str> {
   // A role without the state answers its default, so each is asked only
   // where it means something.
   let on = |id| property(element, id).0 == Some(1);
   [
      ("disabled", int(element, 60) == 0),
      ("focused", int(element, 58) != 0),
      ("offscreen", offscreen),
      (
         "checked",
         matches!(role, "CheckBox" | "Button") && on(TOGGLED),
      ),
      (
         "selected",
         matches!(role, "RadioButton" | "TabItem" | "ListItem" | "TreeItem") && on(SELECTED),
      ),
      (
         "expanded",
         matches!(role, "Button" | "ComboBox" | "MenuItem" | "TreeItem") && on(EXPANDED),
      ),
   ]
   .into_iter()
   .filter_map(|(state, is)| is.then_some(state))
   .collect()
}

impl Tree {
   /// Reads the window in one cached call, off the window's own thread.
   pub fn read() -> Result<Self, String> {
      type FromHandle = unsafe extern "system" fn(Com, *mut c_void, Com, *mut Com) -> HResult;
      let hwnd = phoenix_ui_desktop::input::window();
      if hwnd.is_null() {
         return Err("Discord has no window yet".to_owned());
      }
      let com = Apartment::enter();
      // SAFETY: the class and interface are UI Automation's, and the slots
      // are its interfaces' with the signatures its header gives.
      let root = unsafe {
         let client = out_object("UI Automation", |out| {
            CoCreateInstance(
               &raw const CUI_AUTOMATION,
               ptr::null_mut(),
               CLSCTX_ALL,
               &raw const IUI_AUTOMATION,
               out,
            )
         })?;
         let request = out_object("CreateCacheRequest", |out| {
            method::<GetObject>(client.raw(), 20)(client.raw(), out)
         })?;
         for property in PROPERTIES {
            check(
               method::<Put>(request.raw(), 3)(request.raw(), property),
               "AddProperty",
            )?;
         }
         check(
            method::<Put>(request.raw(), 7)(request.raw(), SUBTREE),
            "TreeScope",
         )?;
         out_object("ElementFromHandle", |out| {
            method::<FromHandle>(client.raw(), 10)(client.raw(), hwnd, request.raw(), out)
         })?
      };
      let mut tree = Self {
         nodes:    Vec::new(),
         elements: Vec::new(),
         _com:     com,
      };
      tree.add(root, 0)?;
      Ok(tree)
   }

   fn add(&mut self, element: Object, depth: usize) -> Result<(), String> {
      type Bounds = unsafe extern "system" fn(Com, *mut Rect) -> HResult;
      type GetAt = unsafe extern "system" fn(Com, i32, *mut Com) -> HResult;
      let mut rect = Rect::default();
      let mut children: Com = ptr::null_mut();
      // SAFETY: slot 75 stores the cached bounds and slot 19 the cached
      // children, or null for none.
      unsafe {
         method::<Bounds>(element.raw(), 75)(element.raw(), &raw mut rect);
         check(
            method::<GetObject>(element.raw(), 19)(element.raw(), &raw mut children),
            "GetCachedChildren",
         )?;
      }
      let (x, y) = phoenix_ui_desktop::input::to_client(rect.left, rect.top).unwrap_or_default();
      let role = usize::try_from(int(&element, 53).saturating_sub(50000))
         .ok()
         .and_then(|role| ROLES.get(role))
         .copied()
         .unwrap_or("Unknown");
      let offscreen = int(&element, 70) != 0;
      self.nodes.push(Node {
         depth,
         role,
         name: text(&element, 55),
         id: text(&element, 61),
         help: text(&element, 63),
         value: property(&element, VALUE).1,
         x,
         y,
         w: rect.right.saturating_sub(rect.left),
         h: rect.bottom.saturating_sub(rect.top),
         states: states(&element, role, offscreen),
         offscreen,
      });
      self.elements.push(element);
      if children.is_null() {
         return Ok(());
      }
      let children = out_object("children", |out| {
         // SAFETY: `out` is the local this call passes.
         unsafe { *out = children };
         0
      })?;
      let mut length = 0;
      // SAFETY: slot 3 of an element array stores its length.
      let counted =
         unsafe { method::<GetInt>(children.raw(), 3)(children.raw(), &raw mut length) };
      check(counted, "counting the children")?;
      for index in 0..length {
         let child = out_object("GetElement", |out| {
            // SAFETY: `index` is inside the array's length.
            unsafe { method::<GetAt>(children.raw(), 4)(children.raw(), index, out) }
         })?;
         self.add(child, depth + 1)?;
      }
      Ok(())
   }

   /// Does `action` to the element behind node `index`.
   pub fn act(&self, index: usize, action: Action, value: &str) -> Result<(), String> {
      type Pattern = unsafe extern "system" fn(Com, i32, *mut Com) -> HResult;
      type SetText = unsafe extern "system" fn(Com, *mut u16) -> HResult;
      let element = self.elements.get(index).ok_or("no such element")?;
      // The pattern that does it and the method's slot in it.
      let (pattern, slot) = match action {
         Action::Focus => {
            // SAFETY: slot 3 of an element is `SetFocus`.
            let done = unsafe { method::<Plain>(element.raw(), 3)(element.raw()) };
            return check(done, "focusing it");
         },
         Action::Invoke => (10000, 3),
         Action::Value => (10002, 3),
         Action::Expand => (10005, 3),
         Action::Collapse => (10005, 4),
         Action::Select => (10010, 3),
         Action::Toggle => (10015, 3),
         Action::Scroll => (10017, 3),
      };
      let object = out_object("the action (it may not take that one)", |out| {
         // SAFETY: slot 16 is `GetCurrentPattern`, which stores the
         // pattern's own interface or null.
         unsafe { method::<Pattern>(element.raw(), 16)(element.raw(), pattern, out) }
      })?;
      if matches!(action, Action::Value) {
         let text = com::wide(value);
         // SAFETY: `SetValue` copies the string, which this frees.
         return unsafe {
            let text = SysAllocString(text.as_ptr());
            let done = method::<SetText>(object.raw(), slot)(object.raw(), text);
            SysFreeString(text);
            check(done, "setting the value")
         };
      }
      // SAFETY: the remaining methods take nothing.
      check(
         unsafe { method::<Plain>(object.raw(), slot)(object.raw()) },
         "the action",
      )
   }
}
