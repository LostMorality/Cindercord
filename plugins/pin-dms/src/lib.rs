use std::{
   cell::RefCell,
   collections::{
      BTreeMap,
      HashMap,
      HashSet,
   },
};

use exports::sunbird::plugin::ui_handler::Event as UiEvent;
use sunbird::plugin::{
   gateway::{
      self,
      Filter,
      GatewayError,
      Payload,
      Subscription,
   },
   host::{
      current_user,
      now,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   settings::{
      self,
      Choice as SettingChoice,
      Kind as SettingKind,
      Select as SettingSelect,
      Spec as SettingSpec,
      Value as SettingValue,
   },
   storage,
   stores::{
      Cell as SqlCell,
      sql,
   },
   types::Place,
   ui::{
      self,
      Action,
      Align,
      Button,
      ButtonStyle,
      Choice,
      ColorSwatches,
      Component,
      Dialog,
      DialogSize,
      DmList,
      DmListLayout,
      DmSection,
      DmSectionEvent,
      DmSectionOrder,
      Input,
      InputStyle,
      MenuAction,
      MenuSide,
      MenuTarget,
      Mounted,
      Node,
      Select,
      SelectEntry,
      Space,
      Stack,
      Text,
      TextStyle,
      UiError,
   },
};
use sunbird_sdk::{
   Event as GatewayEvent,
   MenuRow,
};

const STATE_KEY: &str = "state";
const PIN_ORDER_KEY: &str = "pinOrder";
const COLLAPSE_DM_KEY: &str = "canCollapseDmSection";
const ADD_CATEGORY_KEY: &str = "addCategory";
const DEFAULT_COLOR: u32 = 0x99AAB5;

const SWATCHES: [(u32, &str); 21] = [
   (DEFAULT_COLOR, "Default"),
   (0x1ABC9C, "Teal"),
   (0x2ECC71, "Green"),
   (0x3498DB, "Blue"),
   (0x9B59B6, "Purple"),
   (0xE91E63, "Magenta"),
   (0xF1C40F, "Gold"),
   (0xE67E22, "Orange"),
   (0xE74C3C, "Red"),
   (0x95A5A6, "Slate"),
   (0x607D8B, "Cyan"),
   (0x11806A, "Dark Teal"),
   (0x1F8B4C, "Dark Green"),
   (0x206694, "Dark Blue"),
   (0x71368A, "Dark Purple"),
   (0xAD1457, "Dark Magenta"),
   (0xC27C0E, "Dark Gold"),
   (0xA84300, "Dark Orange"),
   (0x992D22, "Dark Red"),
   (0x979C9F, "Light Grey"),
   (0x546E7A, "Dark Grey"),
];

const CHANNELS_SQL: &str =
   "SELECT json_extract(CAST(v AS TEXT), '$.id'), json_extract(CAST(v AS TEXT), '$.type'), \
    json_extract(CAST(v AS TEXT), '$.recipient_ids'), json_extract(CAST(v AS TEXT), \
    '$.recipients') FROM channels WHERE json_extract(CAST(v AS TEXT), '$.type') IN (1, 3) AND \
    (SELECT CAST(json_extract(CAST(v AS TEXT), '$.id') AS TEXT) FROM meta WHERE k = 'me') = ?";

#[derive(Clone, Default, sunbird_sdk::FromJson, sunbird_sdk::ToJson)]
struct Category {
   id:        String,
   name:      String,
   color:     u32,
   #[json(default)]
   channels:  Vec<String>,
   #[json(default)]
   collapsed: bool,
}

#[derive(Default, sunbird_sdk::FromJson, sunbird_sdk::ToJson)]
struct SavedState {
   #[json(rename = "dmSectionCollapsed", default)]
   dm_section_collapsed: bool,
   #[json(default)]
   users:                BTreeMap<String, Vec<Category>>,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Ready,
   ReadySupplemental,
   ChannelCreate,
   ChannelUpdate,
   ChannelDelete,
   MenuPin,
   MenuUnpin,
   MenuUnpinMove,
   MenuUnpinMoves,
   DialogRoot,
   DialogName,
   DialogColorSelect,
   DialogColorHex,
   DialogSwatches,
   DialogSave,
   DialogCancel,
}

struct CategoryDialog {
   _mounted:        Mounted,
   account_key:     String,
   editing_id:      Option<String>,
   initial_channel: Option<u64>,
   name:            String,
   color:           u32,
   hex_input:       String,
   /// The color name list and hex box, where Discord's swatches are missing.
   typed:           Option<TypedColor>,
   save_node:       Node,
   is_edit:         bool,
   error_node:      Node,
}

struct TypedColor {
   hex_node:     Node,
   preview_node: Node,
}

impl CategoryDialog {
   fn set_preview(&self) {
      let Some(typed) = &self.typed else {
         return;
      };
      let _ = typed.preview_node.update(&text_comp(
         preview_text(&self.name, self.color),
         TextStyle::Heading,
         Some(self.color & 0x00FF_FFFF),
      ));
   }

   /// Nothing to save without a name.
   fn set_save(&self) {
      let _ = self
         .save_node
         .update(&save_button(self.is_edit, self.name.trim().is_empty()));
   }

   fn set_error(&self, msg: &str) {
      let color = (!msg.is_empty()).then_some(0x00FF_7B72);
      let _ = self
         .error_node
         .update(&text_comp(msg, TextStyle::Muted, color));
   }
}

fn save_button(is_edit: bool, disabled: bool) -> Component {
   Component::Button(Button {
      label: if is_edit { "Save" } else { "Create" }.to_owned(),
      icon: None,
      style: ButtonStyle::Primary,
      active: false,
      disabled,
   })
}

/// A row of the "Pin DMs" submenu.
#[derive(Clone)]
enum PinRow {
   AddCategory,
   /// The category's id and name.
   Category(String, String),
   Unpin,
   MoveUp,
   MoveDown,
}

impl PinRow {
   fn choice(&self) -> Choice {
      match self {
         Self::AddCategory => choice("Add Category", false),
         Self::Category(_, name) => choice(name, false),
         Self::Unpin => choice("Unpin DM", true),
         Self::MoveUp => choice("Move Up", false),
         Self::MoveDown => choice("Move Down", false),
      }
   }
}

#[derive(Default)]
struct State {
   saved:                   SavedState,
   storage_corrupt:         bool,
   user_key:                String,
   account_gen:             u64,
   /// After a second login, channel events no longer identify their account.
   cache_only:              bool,
   custom_order:            bool,
   can_collapse_dm_section: bool,
   user_to_dm:              HashMap<u64, u64>,
   group_dms:               HashSet<u64>,
   dm_list:                 Option<DmList>,
   pin_actions:             Vec<Action>,
   _subs:                   Vec<Subscription>,
   dialog:                  Option<CategoryDialog>,
   next_seq:                u64,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::new(State::default());
}

fn choice(label: impl Into<String>, danger: bool) -> Choice {
   Choice {
      label: label.into(),
      icon: None,
      danger,
   }
}

fn text_comp(value: impl Into<String>, style: TextStyle, color: Option<u32>) -> Component {
   Component::Text(Text {
      value: value.into(),
      style,
      color,
   })
}

struct ChannelMoveResult {
   changed:     bool,
   warn_recent: bool,
}

fn shifted(pos: usize, delta: isize, len: usize) -> Option<usize> {
   pos.checked_add_signed(delta).filter(|&next| next < len)
}

impl State {
   fn pin_order(&self) -> DmSectionOrder {
      if self.custom_order {
         DmSectionOrder::Custom
      } else {
         DmSectionOrder::Recent
      }
   }

   fn categories(&self) -> &[Category] {
      self
         .saved
         .users
         .get(&self.user_key)
         .map_or(&[], Vec::as_slice)
   }

   fn categories_mut(&mut self) -> &mut Vec<Category> {
      self.saved.users.entry(self.user_key.clone()).or_default()
   }

   fn find_channel(&self, channel_id: u64) -> Option<(usize, usize)> {
      let key = channel_id.to_string();
      self.categories().iter().enumerate().find_map(|(ci, cat)| {
         cat.channels
            .iter()
            .position(|ch| ch == &key)
            .map(|pi| (ci, pi))
      })
   }

   fn can_move_channel(&self, channel_id: u64, delta: isize) -> bool {
      self
         .find_channel(channel_id)
         .is_some_and(|(ci, pi)| shifted(pi, delta, self.categories()[ci].channels.len()).is_some())
   }

   fn can_move_category(&self, id: &str, delta: isize) -> bool {
      let cats = self.categories();
      cats
         .iter()
         .position(|c| c.id == id)
         .and_then(|p| shifted(p, delta, cats.len()))
         .is_some()
   }

   fn add_channel(&mut self, channel_id: u64, category_id: &str) -> bool {
      let key = channel_id.to_string();
      for cat in self.categories_mut() {
         cat.channels.retain(|ch| ch != &key);
      }
      let Some(target) = self
         .categories_mut()
         .iter_mut()
         .find(|c| c.id == category_id)
      else {
         return false;
      };
      target.channels.push(key);
      true
   }

   fn remove_channel(&mut self, channel_id: u64) -> bool {
      let key = channel_id.to_string();
      let mut removed = false;
      for cat in self.categories_mut() {
         let before = cat.channels.len();
         cat.channels.retain(|ch| ch != &key);
         removed |= cat.channels.len() != before;
      }
      removed
   }

   fn move_channel(&mut self, channel_id: u64, delta: isize) -> bool {
      let Some((ci, pi)) = self.find_channel(channel_id) else {
         return false;
      };
      let chs = &mut self.categories_mut()[ci].channels;
      let Some(next) = shifted(pi, delta, chs.len()) else {
         return false;
      };
      chs.swap(pi, next);
      true
   }

   fn move_category(&mut self, id: &str, delta: isize) -> bool {
      let cats = self.categories_mut();
      let Some(pos) = cats.iter().position(|c| c.id == id) else {
         return false;
      };
      let Some(next) = shifted(pos, delta, cats.len()) else {
         return false;
      };
      cats.swap(pos, next);
      true
   }

   fn move_section_to(&mut self, section_id: &str, target_id: &str, after: bool) -> bool {
      if section_id == target_id {
         return false;
      }
      let cats = self.categories_mut();
      let Some(old_pos) = cats.iter().position(|c| c.id == section_id) else {
         return false;
      };
      if !cats.iter().any(|c| c.id == target_id) {
         return false;
      }
      let moved = cats.remove(old_pos);
      let tgt_pos = cats
         .iter()
         .position(|c| c.id == target_id)
         .unwrap_or(cats.len());
      let insert_at = (tgt_pos + usize::from(after)).min(cats.len());
      cats.insert(insert_at, moved);
      insert_at != old_pos
   }

   fn move_channel_to(
      &mut self,
      channel_id: u64,
      section: Option<&str>,
      target: Option<u64>,
      after: bool,
   ) -> ChannelMoveResult {
      let Some(sec_id) = section else {
         return ChannelMoveResult {
            changed:     self.remove_channel(channel_id),
            warn_recent: false,
         };
      };
      if target == Some(channel_id) || !self.categories().iter().any(|c| c.id == sec_id) {
         return ChannelMoveResult {
            changed:     false,
            warn_recent: false,
         };
      }
      let prev = self
         .find_channel(channel_id)
         .map(|(ci, pi)| (self.categories()[ci].id.clone(), pi));
      let same_section = prev.as_ref().is_some_and(|(id, _)| id == sec_id);
      let prev_pos = prev.map(|(_, pos)| pos);

      let key = channel_id.to_string();
      for cat in self.categories_mut() {
         cat.channels.retain(|ch| ch != &key);
      }
      let Some(cat) = self.categories_mut().iter_mut().find(|c| c.id == sec_id) else {
         return ChannelMoveResult {
            changed:     false,
            warn_recent: false,
         };
      };
      let insert_at = target
         .map_or(0, |tgt_id| {
            let tgt_key = tgt_id.to_string();
            cat.channels
               .iter()
               .position(|ch| ch == &tgt_key)
               .map_or(cat.channels.len(), |pos| pos + usize::from(after))
         })
         .min(cat.channels.len());
      cat.channels.insert(insert_at, key);

      ChannelMoveResult {
         changed:     !same_section || prev_pos != Some(insert_at),
         warn_recent: same_section && target.is_some() && !self.custom_order,
      }
   }

   fn resolve_target(&self, target: MenuTarget, id: u64) -> Option<u64> {
      if current_user()?.to_string() != self.user_key {
         return None;
      }
      match target {
         MenuTarget::User => self.user_to_dm.get(&id).copied(),
         MenuTarget::Channel => self.group_dms.contains(&id).then_some(id),
         MenuTarget::Guild => None,
      }
   }

   fn layout(&self) -> DmListLayout {
      let order = self.pin_order();
      DmListLayout {
         sections:               self
            .categories()
            .iter()
            .map(|cat| {
               DmSection {
                  id: cat.id.clone(),
                  name: cat.name.clone(),
                  color: Some(cat.color & 0x00FF_FFFF),
                  channels: cat
                     .channels
                     .iter()
                     .filter_map(|ch| ch.parse().ok())
                     .collect(),
                  collapsed: cat.collapsed,
                  order,
               }
            })
            .collect(),
         dm_section_collapsible: self.can_collapse_dm_section,
         dm_section_collapsed:   self.saved.dm_section_collapsed,
      }
   }

   fn sync_layout(&self) {
      if let Some(handle) = &self.dm_list {
         handle.update(&self.layout());
      }
   }

   fn save_and_sync(&self) -> Result<(), String> {
      let result = if self.storage_corrupt {
         write(
            Level::Warn,
            "pin-dms: refusing to overwrite unparseable saved state on disk",
         );
         ui::toast(
            "Pin DMs saved state is unreadable; changes are not saved until the stored data is \
             repaired or removed",
         );
         Err("corrupt saved state".to_owned())
      } else if let Err(err) = storage::set(STATE_KEY, &self.saved.to_json()) {
         let msg = err.name().to_owned();
         write(Level::Warn, &format!("pin-dms: failed saving state: {msg}"));
         ui::toast("Pin DMs could not save changes; reload the plugin once storage is accessible");
         Err(msg)
      } else {
         Ok(())
      };
      self.sync_layout();
      result
   }

   /// The submenu's rows for a DM that isn't pinned.
   fn unpinned_rows(&self) -> Vec<PinRow> {
      std::iter::once(PinRow::AddCategory)
         .chain(
            self
               .categories()
               .iter()
               .map(|c| PinRow::Category(c.id.clone(), c.name.clone())),
         )
         .collect()
   }

   /// The submenu's rows for DM `channel`.
   fn pin_rows(&self, channel: u64) -> Vec<PinRow> {
      if self.find_channel(channel).is_none() {
         return self.unpinned_rows();
      }
      let mut rows = vec![PinRow::Unpin];
      if self.custom_order && self.can_move_channel(channel, -1) {
         rows.push(PinRow::MoveUp);
      }
      if self.custom_order && self.can_move_channel(channel, 1) {
         rows.push(PinRow::MoveDown);
      }
      rows
   }

   /// The menu row DM `channel` shows. The host keeps the number of rows a
   /// submenu was added with, so each number has a row of its own.
   fn pin_hook(&self, channel: u64) -> Hook {
      if self.find_channel(channel).is_none() {
         return Hook::MenuPin;
      }
      match self.pin_rows(channel).len() {
         1 => Hook::MenuUnpin,
         2 => Hook::MenuUnpinMove,
         _ => Hook::MenuUnpinMoves,
      }
   }

   fn rebuild_pin_menus(&mut self) {
      self.pin_actions.clear();
      for (tag, rows) in [
         (Hook::MenuPin, self.unpinned_rows()),
         (Hook::MenuUnpin, vec![PinRow::Unpin]),
         (Hook::MenuUnpinMove, vec![PinRow::Unpin, PinRow::MoveUp]),
         (Hook::MenuUnpinMoves, vec![
            PinRow::Unpin,
            PinRow::MoveUp,
            PinRow::MoveDown,
         ]),
      ] {
         let menu = MenuAction {
            row:         choice("Pin DMs", false),
            priority:    0,
            conditional: true,
            children:    rows.iter().map(PinRow::choice).collect(),
         };
         for (target, below) in [
            (MenuTarget::User, MenuRow::CloseDm),
            (MenuTarget::Channel, MenuRow::LeaveGroup),
         ] {
            register_menu(&mut self.pin_actions, tag, target, below, &menu);
         }
      }
   }

   fn reset_account(&mut self, new_key: String) {
      self.user_key = new_key;
      self.account_gen = self.account_gen.wrapping_add(1);
      self.user_to_dm.clear();
      self.group_dms.clear();
      self.dialog = None;
      self.rebuild_pin_menus();
   }

   fn allocate_id(&mut self) -> String {
      self.next_seq = self.next_seq.wrapping_add(1);
      format!("{}-{}", now(), self.next_seq)
   }
}

fn account_key(user: Option<u64>) -> String {
   user.map_or_else(|| "default".to_owned(), |id| id.to_string())
}

fn define_settings() {
   settings::define(&[
      SettingSpec {
         key:         PIN_ORDER_KEY.to_owned(),
         title:       "Pin Order".to_owned(),
         description: Some("Which order should pinned DMs be displayed in?".to_owned()),
         kind:        SettingKind::Select(SettingSelect {
            options: vec![
               SettingChoice {
                  value: "recent".to_owned(),
                  label: "Most recent message".to_owned(),
               },
               SettingChoice {
                  value: "custom".to_owned(),
                  label: "Custom (right click channels to reorder)".to_owned(),
               },
            ],
            default: "recent".to_owned(),
         }),
      },
      SettingSpec {
         key:         COLLAPSE_DM_KEY.to_owned(),
         title:       "Can Collapse DM Section".to_owned(),
         description: Some(
            "Allow uncategorised DMs section to be collapsable".to_owned(),
         ),
         kind:        SettingKind::Switch(settings::SwitchSpec {
            default: false,
            holds:   None,
         }),
      },
      SettingSpec {
         key:         ADD_CATEGORY_KEY.to_owned(),
         title:       "New Category".to_owned(),
         description: Some("Create a pinned DM category".to_owned()),
         kind:        SettingKind::Button(None),
      },
   ]);
}

fn is_custom_order(value: &SettingValue) -> bool {
   matches!(value, SettingValue::Text(t) if t == "custom")
}

fn load_saved() -> (SavedState, bool) {
   let Some(raw) = storage::get(STATE_KEY) else {
      return (SavedState::default(), false);
   };
   <SavedState as FromJson>::parse(&raw).map_or_else(
      || {
         write(
            Level::Warn,
            "pin-dms: saved state could not be parsed; using defaults without overwriting disk",
         );
         (SavedState::default(), true)
      },
      |saved| (saved, false),
   )
}

fn parse_cell_u64(cell: &SqlCell) -> Option<u64> {
   match cell {
      SqlCell::Text(s) => s.parse().ok(),
      SqlCell::Integer(n) => u64::try_from(*n).ok(),
      SqlCell::Blob(b) => std::str::from_utf8(b).ok()?.parse().ok(),
      SqlCell::Real(_) | SqlCell::Null => None,
   }
}

fn parse_value_id(val: &Value) -> Option<u64> {
   val.unsigned()
      .or_else(|| val.text().and_then(|s| s.parse().ok()))
}

fn record_dm_recipients(state: &mut State, ch_id: u64, arr: &Value, me: u64) -> bool {
   let mut recorded = false;
   for item in arr.items() {
      let uid = parse_value_id(&item).or_else(|| item.get("id").and_then(|v| parse_value_id(&v)));
      if let Some(uid) = uid
         && uid != me
      {
         state.user_to_dm.insert(uid, ch_id);
         recorded = true;
      }
   }
   recorded
}

async fn load_cached_channels() {
   let Some(me) = current_user() else {
      return;
   };
   let generation = STATE.with_borrow(|s| s.account_gen);
   // Phoenix can fall back to a different account's cache during startup.
   let rows = sql(CHANNELS_SQL.to_owned(), vec![me.to_string()]).await;
   STATE.with_borrow_mut(|state| {
      let rows = match rows {
         Ok(rows) => rows,
         Err(err) => {
            write(
               Level::Warn,
               &format!("pin-dms: sql cache query failed: {err}"),
            );
            return;
         },
      };
      if state.account_gen != generation
         || current_user() != Some(me)
         || state.user_key != me.to_string()
      {
         return;
      }
      for row in &rows.rows {
         let (Some(ch_id), Some(kind)) = (
            row.first().and_then(parse_cell_u64),
            row.get(1).and_then(parse_cell_u64),
         ) else {
            continue;
         };
         if kind == 3 {
            state.group_dms.insert(ch_id);
         } else if kind == 1 {
            for cell in row.iter().skip(2).take(2) {
               let text = match cell {
                  SqlCell::Text(s) => Some(s.as_str()),
                  SqlCell::Blob(b) => std::str::from_utf8(b).ok(),
                  _ => None,
               };
               if let Some(arr) = text.and_then(Value::parse) {
                  record_dm_recipients(state, ch_id, &arr, me);
               }
            }
         }
      }
   });
}

fn ingest_channel_json(state: &mut State, obj: &Value, me: u64) {
   let (Some(ch_id), Some(kind)) = (
      obj.get("id").and_then(|v| parse_value_id(&v)),
      obj.get("type").and_then(|v| v.unsigned()),
   ) else {
      return;
   };
   if kind == 3 {
      state.group_dms.insert(ch_id);
   } else if kind == 1 {
      let recorded = obj
         .get("recipient_ids")
         .is_some_and(|a| record_dm_recipients(state, ch_id, &a, me));
      if !recorded && let Some(recips) = obj.get("recipients") {
         record_dm_recipients(state, ch_id, &recips, me);
      }
   }
}

fn format_hex(rgb: u32) -> String {
   format!("#{:06X}", rgb & 0x00FF_FFFF)
}

fn parse_hex_color(input: &str) -> Option<u32> {
   let hex = input.trim().strip_prefix('#').unwrap_or(input.trim());
   (hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
      .then(|| u32::from_str_radix(hex, 16).ok())
      .flatten()
}

fn swatch_value(rgb: u32) -> String {
   format!("{:06x}", rgb & 0x00FF_FFFF)
}

fn preview_text(name: &str, color: u32) -> String {
   let label = if name.trim().is_empty() {
      "PREVIEW"
   } else {
      name.trim()
   };
   format!("▾  {} ({})", label.to_uppercase(), format_hex(color))
}

fn open_category_dialog(editing_id: Option<String>, initial_channel: Option<u64>) {
   if let Err(err) = try_open_category_dialog(editing_id, initial_channel) {
      write(
         Level::Warn,
         &format!("pin-dms: failed opening category dialog: {}", err.name()),
      );
      ui::toast("Could not open category dialog");
   }
}

fn try_open_category_dialog(
   editing_id: Option<String>,
   initial_channel: Option<u64>,
) -> Result<(), UiError> {
   STATE.with_borrow_mut(|s| s.dialog = None);

   let (initial_name, initial_color, is_edit) = STATE.with_borrow(|s| {
      editing_id
         .as_deref()
         .and_then(|id| s.categories().iter().find(|c| c.id == id))
         .map_or_else(
            || {
               (
                  format!("Pin Category {}", s.categories().len() + 1),
                  DEFAULT_COLOR,
                  false,
               )
            },
            |c| (c.name.clone(), c.color, true),
         )
   });

   let root = Node::create(
      Hook::DialogRoot.into(),
      &Component::Column(Stack {
         gap:   Space::Sm,
         align: Align::Stretch,
         wrap:  false,
      }),
   )?;
   let plain_input = |tag: Hook, initial: String, placeholder: &str| {
      Node::create(
         tag.into(),
         &Component::Input(Input {
            initial,
            placeholder: placeholder.to_owned(),
            style: InputStyle::Plain,
            multiline: false,
         }),
      )
   };
   let label = |value: &str| {
      Node::create(
         Hook::DialogRoot.into(),
         &text_comp(value, TextStyle::Label, None),
      )
   };
   root.insert(&label("Name")?, None);
   root.insert(
      &plain_input(Hook::DialogName, initial_name.clone(), "")?,
      None,
   );
   root.insert(&label("Color")?, None);

   let hex_input = format_hex(initial_color);
   let swatches = Node::create_color_swatches(Hook::DialogSwatches.into(), &ColorSwatches {
      color:   initial_color & 0x00FF_FFFF,
      default: DEFAULT_COLOR,
      presets: SWATCHES[1..].iter().map(|&(rgb, _)| rgb).collect(),
   });
   let typed = if let Ok(swatches) = swatches {
      root.insert(&swatches, None);
      None
   } else {
      let entries: Vec<SelectEntry> = SWATCHES
         .iter()
         .map(|&(rgb, name)| {
            SelectEntry {
               value: swatch_value(rgb),
               label: format!("{name} ({})", format_hex(rgb)),
            }
         })
         .collect();
      let selected = entries
         .iter()
         .find(|e| e.value == swatch_value(initial_color))
         .map(|e| e.value.clone());
      let select_node = Node::create_select(Hook::DialogColorSelect.into(), &Select {
         entries,
         selected,
      })?;
      let hex_node = plain_input(Hook::DialogColorHex, hex_input.clone(), "#99AAB5")?;
      let preview_node = Node::create(
         Hook::DialogRoot.into(),
         &text_comp(
            preview_text(&initial_name, initial_color),
            TextStyle::Heading,
            Some(initial_color & 0x00FF_FFFF),
         ),
      )?;
      for node in [&select_node, &hex_node, &preview_node] {
         root.insert(node, None);
      }
      Some(TypedColor {
         hex_node,
         preview_node,
      })
   };
   let error_node = Node::create(
      Hook::DialogRoot.into(),
      &text_comp("", TextStyle::Muted, Some(0x00FF_7B72)),
   )?;
   root.insert(&error_node, None);

   let footer = Node::create(
      Hook::DialogRoot.into(),
      &Component::Row(Stack {
         gap:   Space::Sm,
         align: Align::Center,
         wrap:  false,
      }),
   )?;
   let cancel = Node::create(
      Hook::DialogCancel.into(),
      &Component::Button(Button {
         label:    "Cancel".to_owned(),
         icon:     None,
         style:    ButtonStyle::Secondary,
         active:   false,
         disabled: false,
      }),
   )?;
   footer.insert(&cancel, None);
   let save_node = Node::create(Hook::DialogSave.into(), &save_button(is_edit, false))?;
   footer.insert(&save_node, None);

   let mounted = ui::open_dialog(
      &Dialog {
         title:    if is_edit {
            "Edit Category"
         } else {
            "New Category"
         }
         .to_owned(),
         subtitle: None,
         size:     DialogSize::Small,
      },
      &root,
      Some(&footer),
   )?;

   STATE.with_borrow_mut(|state| {
      let account_key = state.user_key.clone();
      state.dialog = Some(CategoryDialog {
         _mounted: mounted,
         account_key,
         editing_id,
         initial_channel,
         name: initial_name,
         color: initial_color,
         hex_input,
         typed,
         save_node,
         is_edit,
         error_node,
      });
   });
   Ok(())
}

fn save_dialog_if_valid() {
   STATE.with_borrow_mut(|state| {
      let current_account = state.user_key.clone();
      let Some(dialog) = state.dialog.as_mut() else {
         return;
      };
      if dialog.account_key != current_account {
         state.dialog = None;
         return;
      }
      let name = dialog.name.trim().to_owned();
      if name.is_empty() {
         dialog.set_error("Category name cannot be empty");
         return;
      }
      let Some(color) = parse_hex_color(&dialog.hex_input) else {
         dialog.set_error("Color must be a valid 6-digit hex code (e.g. #3498DB)");
         return;
      };
      let (editing_id, initial_channel) = (dialog.editing_id.clone(), dialog.initial_channel);
      state.dialog = None;

      if let Some(id) = editing_id {
         if let Some(cat) = state.categories_mut().iter_mut().find(|c| c.id == id) {
            cat.name = name;
            cat.color = color;
         }
      } else {
         let id = state.allocate_id();
         state.categories_mut().push(Category {
            id: id.clone(),
            name,
            color,
            channels: Vec::new(),
            collapsed: false,
         });
         if let Some(ch) = initial_channel {
            state.add_channel(ch, &id);
         }
      }
      let _ = state.save_and_sync();
      state.rebuild_pin_menus();
   });
}

/// Adds `menu` right above Discord's row `below`.
fn register_menu(
   actions: &mut Vec<Action>,
   tag: Hook,
   target: MenuTarget,
   below: MenuRow,
   menu: &MenuAction,
) {
   match ui::add_menu_action(tag.into(), target, menu) {
      Ok(action) => {
         if let Err(err) = action.place(MenuSide::Before, below.name()) {
            write(
               Level::Warn,
               &format!("pin-dms: {:?} stays last: {}", menu.row.label, err.name()),
            );
         }
         actions.push(action);
      },
      Err(err) => {
         write(
            Level::Warn,
            &format!(
               "pin-dms: failed registering menu {:?}: {}",
               menu.row.label,
               err.name()
            ),
         )
      },
   }
}

enum CategoryMenuOp {
   Edit,
   Move(isize),
   Delete,
}

struct PinDms;

#[sunbird_sdk::plugin(
   tags: Hook,
   grants: [gateway],
   platform: "desktop",
   description: "Allows you to pin private channels to the top of your DM list. To pin/unpin or re-order pins, right click DMs",
   version: "0.1.4",
   min_sunbird: "2027.01.02.0130",
   author: "Based on Vencord's PinDMs by Ven and Aria",
)]
impl Plugin for PinDms {
   async fn init() -> Result<(), String> {
      define_settings();
      let custom_order = is_custom_order(&settings::get(PIN_ORDER_KEY));
      let can_collapse = matches!(settings::get(COLLAPSE_DM_KEY), SettingValue::Switch(true));
      let (saved, storage_corrupt) = load_saved();
      let user_key = account_key(current_user());

      let mut subs = Vec::new();
      let all = Filter {
         channel: None,
         guild:   None,
         author:  None,
      };
      for (tag, ev) in [
         (Hook::Ready, GatewayEvent::Ready),
         (Hook::ReadySupplemental, GatewayEvent::ReadySupplemental),
         (Hook::ChannelCreate, GatewayEvent::ChannelCreate),
         (Hook::ChannelUpdate, GatewayEvent::ChannelUpdate),
         (Hook::ChannelDelete, GatewayEvent::ChannelDelete),
      ] {
         let name = ev.name();
         match gateway::subscribe(tag.into(), name, all) {
            Ok(sub) => subs.push(sub),
            Err(GatewayError::NotInThisBuild) => {
               write(
                  Level::Warn,
                  &format!("pin-dms: no {name} event in this build"),
               )
            },
            Err(err) => {
               write(
                  Level::Warn,
                  &format!("pin-dms: failed subscribing to {name}: {}", err.name()),
               )
            },
         }
      }

      let layout = STATE.with_borrow_mut(|state| {
         state.saved = saved;
         state.storage_corrupt = storage_corrupt;
         state.user_key = user_key;
         state.account_gen = state.account_gen.wrapping_add(1);
         state.custom_order = custom_order;
         state.can_collapse_dm_section = can_collapse;
         state._subs = subs;
         state.rebuild_pin_menus();
         state.layout()
      });

      match ui::set_dm_list(&layout) {
         Ok(handle) => STATE.with_borrow_mut(|s| s.dm_list = Some(handle)),
         Err(UiError::Refused) => {
            return Err("another plugin already manages the DM list".to_owned());
         },
         Err(err) => return Err(err.name().to_owned()),
      }

      load_cached_channels().await;
      Ok(())
   }

   async fn setting_changed(key: String, value: SettingValue) {
      STATE.with_borrow_mut(|state| {
         match key.as_str() {
            PIN_ORDER_KEY => state.custom_order = is_custom_order(&value),
            COLLAPSE_DM_KEY => {
               if let SettingValue::Switch(on) = value {
                  state.can_collapse_dm_section = on;
               }
            },
            _ => return,
         }
         state.sync_layout();
      });
   }

   async fn setting_pressed(key: String) {
      if key == ADD_CATEGORY_KEY {
         open_category_dialog(None, None);
      }
   }

   async fn account_switched(user: u64) {
      STATE.with_borrow_mut(|state| {
         state.cache_only = true;
         state.reset_account(account_key(Some(user)));
         state.sync_layout();
      });
      load_cached_channels().await;
   }

   async fn gateway_event(tag: Hook, payload: &Payload) {
      let Some(me) = current_user() else {
         return;
      };
      let json = payload.json();
      let reload = STATE.with_borrow_mut(|state| {
         let key = me.to_string();
         if tag == Hook::Ready {
            let account = json.get("user").and_then(|user| user.get("id")?.unsigned());
            let other = account != Some(me);
            if state.user_key != key || (other && !state.cache_only) {
               state.cache_only |= other || state.user_key != "default";
               state.reset_account(key);
            }
            state.sync_layout();
         } else if state.user_key != key {
            return false;
         }
         if state.cache_only && tag != Hook::ChannelDelete {
            return payload.guild().is_none();
         }
         match tag {
            Hook::Ready | Hook::ReadySupplemental => {
               // Discord may send a DM here before caching it.
               for key in ["private_channels", "lazy_private_channels"] {
                  if let Some(list) = json.get(key) {
                     for ch in list.items() {
                        ingest_channel_json(state, &ch, me);
                     }
                  }
               }
            },
            Hook::ChannelCreate | Hook::ChannelUpdate => {
               ingest_channel_json(state, &json, me);
            },
            Hook::ChannelDelete => {
               if let Some(ch_id) = json.get("id").and_then(|v| parse_value_id(&v)) {
                  state.user_to_dm.retain(|_, known| *known != ch_id);
                  state.group_dms.remove(&ch_id);
                  if state.remove_channel(ch_id) {
                     let _ = state.save_and_sync();
                  }
               }
            },
            _ => {},
         }
         tag == Hook::Ready
      });
      if reload {
         load_cached_channels().await;
      }
   }

   fn menu_action_visible(tag: Hook, target: MenuTarget, id: u64) -> bool {
      STATE.with_borrow(|state| {
         state
            .resolve_target(target, id)
            .is_some_and(|channel| state.pin_hook(channel) == tag)
      })
   }

   fn menu_children(tag: Hook, target: MenuTarget, id: u64) -> Vec<Choice> {
      STATE.with_borrow(|state| {
         state
            .resolve_target(target, id)
            .filter(|&channel| state.pin_hook(channel) == tag)
            .map(|channel| state.pin_rows(channel).iter().map(PinRow::choice).collect())
            .unwrap_or_default()
      })
   }

   async fn menu_action(tag: Hook, child: Option<u32>, target: MenuTarget, id: u64) {
      let Some(child) = child.and_then(|child| usize::try_from(child).ok()) else {
         return;
      };
      let picked = STATE.with_borrow(|state| {
         let channel = state
            .resolve_target(target, id)
            .filter(|&channel| state.pin_hook(channel) == tag)?;
         let row = state.pin_rows(channel).get(child)?.clone();
         Some((channel, row))
      });
      let Some((channel, row)) = picked else {
         return;
      };
      if matches!(row, PinRow::AddCategory) {
         open_category_dialog(None, Some(channel));
         return;
      }
      STATE.with_borrow_mut(|state| {
         let changed = match &row {
            PinRow::AddCategory => false,
            PinRow::Category(category, _) => state.add_channel(channel, category),
            PinRow::Unpin => state.remove_channel(channel),
            PinRow::MoveUp => state.move_channel(channel, -1),
            PinRow::MoveDown => state.move_channel(channel, 1),
         };
         if changed {
            let _ = state.save_and_sync();
         }
      });
   }

   async fn dm_section(event: DmSectionEvent) {
      match event {
         DmSectionEvent::Toggle(id) => {
            STATE.with_borrow_mut(|s| {
               if let Some(cat) = s.categories_mut().iter_mut().find(|c| c.id == id) {
                  cat.collapsed = !cat.collapsed;
                  let _ = s.save_and_sync();
               }
            })
         },
         DmSectionEvent::ToggleDmSection => {
            STATE.with_borrow_mut(|s| {
               if s.can_collapse_dm_section {
                  s.saved.dm_section_collapsed = !s.saved.dm_section_collapsed;
                  let _ = s.save_and_sync();
               }
            })
         },
         DmSectionEvent::ContextMenu(id) => {
            let (title, options, ops) = STATE.with_borrow(|state| {
               let Some(cat) = state.categories().iter().find(|c| c.id == id) else {
                  return (String::new(), Vec::new(), Vec::new());
               };
               let mut options = vec![choice("Edit Category", false)];
               let mut ops = vec![CategoryMenuOp::Edit];
               for (delta, label) in [(-1, "Move Up"), (1, "Move Down")] {
                  if state.can_move_category(&id, delta) {
                     options.push(choice(label, false));
                     ops.push(CategoryMenuOp::Move(delta));
                  }
               }
               options.push(choice("Delete Category", true));
               ops.push(CategoryMenuOp::Delete);
               (cat.name.clone(), options, ops)
            });
            if ops.is_empty() {
               return;
            }
            let Some(picked) = ui::choose(Some(title), None, options).await else {
               return;
            };
            let Some(op) = ops.get(picked as usize) else {
               return;
            };
            match op {
               CategoryMenuOp::Edit => open_category_dialog(Some(id), None),
               &CategoryMenuOp::Move(delta) => {
                  STATE.with_borrow_mut(|s| {
                     if s.move_category(&id, delta) {
                        let _ = s.save_and_sync();
                        s.rebuild_pin_menus();
                     }
                  })
               },
               CategoryMenuOp::Delete => {
                  let deleted = STATE.with_borrow_mut(|s| {
                     let before = s.categories().len();
                     s.categories_mut().retain(|c| c.id != id);
                     (s.categories().len() != before).then(|| {
                        let res = s.save_and_sync();
                        s.rebuild_pin_menus();
                        res
                     })
                  });
                  match deleted {
                     Some(Ok(())) => ui::toast("Category deleted"),
                     Some(Err(_)) => ui::toast("Category deleted, but changes could not be saved"),
                     None => {},
                  }
               },
            }
         },
         DmSectionEvent::MoveSection(mv) => {
            STATE.with_borrow_mut(|s| {
               if s.move_section_to(&mv.section, &mv.target, mv.after) {
                  let _ = s.save_and_sync();
                  s.rebuild_pin_menus();
               }
            })
         },
         DmSectionEvent::MoveChannel(mv) => {
            let res = STATE.with_borrow_mut(|s| {
               let res = s.move_channel_to(mv.channel, mv.section.as_deref(), mv.target, mv.after);
               if res.changed {
                  let _ = s.save_and_sync();
               }
               res
            });
            if res.warn_recent {
               ui::toast(
                  "Set Pin Order to Custom in Pin DMs settings to reorder DMs within a category",
               );
            }
         },
      }
   }

   async fn ui_event(tag: Hook, event: UiEvent, _place: Place) {
      match (tag, event) {
         (Hook::DialogName, UiEvent::Input(text)) => {
            STATE.with_borrow_mut(|s| {
               if let Some(d) = s.dialog.as_mut() {
                  d.name = text;
                  d.set_preview();
                  d.set_save();
               }
            })
         },
         (Hook::DialogColorSelect, UiEvent::Input(hex)) => {
            if let Some(color) = parse_hex_color(&hex) {
               let formatted = format_hex(color);
               STATE.with_borrow_mut(|s| {
                  if let Some(d) = s.dialog.as_mut() {
                     d.color = color;
                     d.hex_input = formatted.clone();
                     if let Some(typed) = &d.typed {
                        typed.hex_node.set_input(&formatted);
                     }
                     d.set_preview();
                     d.set_error("");
                  }
               });
            }
         },
         (Hook::DialogSwatches, UiEvent::Input(hex)) => {
            if let Some(color) = parse_hex_color(&hex) {
               STATE.with_borrow_mut(|s| {
                  if let Some(d) = s.dialog.as_mut() {
                     d.color = color;
                     d.hex_input = format_hex(color);
                  }
               });
            }
         },
         (Hook::DialogColorHex, UiEvent::Input(text)) => {
            STATE.with_borrow_mut(|s| {
               if let Some(d) = s.dialog.as_mut() {
                  d.hex_input = text.clone();
                  if let Some(color) = parse_hex_color(&text) {
                     d.color = color;
                     d.set_preview();
                     d.set_error("");
                  }
               }
            })
         },
         (Hook::DialogName | Hook::DialogColorHex, UiEvent::Submit(_))
         | (Hook::DialogSave, UiEvent::Press) => save_dialog_if_valid(),
         (Hook::DialogCancel, UiEvent::Press) | (Hook::DialogRoot, UiEvent::Dismissed) => {
            STATE.with_borrow_mut(|s| s.dialog = None);
         },
         _ => {},
      }
   }
}
