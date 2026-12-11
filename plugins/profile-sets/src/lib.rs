use std::cell::RefCell;

use exports::sunbird::plugin::ui_handler::Event;
use sunbird::plugin::{
   discord::get,
   discord_write::{
      Write,
      WriteMethod,
      send,
   },
   host::{
      current_user,
      now,
   },
   http::{
      Method as HttpMethod,
      Request as HttpRequest,
      fetch,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   settings::{
      Kind,
      Spec,
      define,
   },
   storage,
   types::Place,
   ui::{
      Align,
      Button,
      ButtonStyle,
      Component,
      Image,
      Input,
      InputStyle,
      Mounted,
      Node,
      Space,
      Stack,
      Text,
      TextStyle,
      open_page,
      toast,
   },
};

const OPEN_KEY: &str = "open";
const TAG_PAGE: u32 = 0;
const TAG_NAME: u32 = 1;
const TAG_SAVE: u32 = 2;
const TAG_LOAD: u32 = 1000;
const TAG_UPDATE: u32 = 2000;
const TAG_DELETE: u32 = 3000;
const MAX_PRESETS: usize = 999;
const MAX_NAME: usize = 64;

/// One saved profile. Images keep their hash, so loading a preset whose picture is
/// already the current one sends no upload.
#[derive(Clone, Default, sunbird_sdk::FromJson, sunbird_sdk::ToJson)]
struct Preset {
   name:         String,
   timestamp:    u64,
   global_name:  Option<String>,
   avatar_hash:  Option<String>,
   avatar_data:  Option<String>,
   banner_hash:  Option<String>,
   banner_data:  Option<String>,
   bio:          Option<String>,
   pronouns:     Option<String>,
   accent_color: Option<u64>,
   theme_colors: Option<Vec<u64>>,
}

#[derive(sunbird_sdk::ToJson)]
struct UserPatch {
   global_name: Option<String>,
   #[json(skip_if_none)]
   avatar:      Option<Option<String>>,
   #[json(skip_if_none)]
   banner:      Option<Option<String>>,
}

#[derive(sunbird_sdk::ToJson)]
struct ProfilePatch {
   bio:          String,
   pronouns:     String,
   accent_color: Option<u64>,
   theme_colors: Option<Vec<u64>>,
}

struct Page {
   _mounted: Mounted,
   _root:    Node,
   name:     Node,
   status:   Node,
   list:     Node,
   rows:     Vec<Node>,
}

#[derive(Default)]
struct State {
   page:    Option<Page>,
   name:    String,
   busy:    bool,
   presets: Vec<Preset>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::default();
}

fn key(me: u64) -> String {
   format!("presets:{me}")
}

fn load(me: u64) -> Vec<Preset> {
   storage::get(&key(me))
      .and_then(|json| Vec::<Preset>::parse(&json))
      .unwrap_or_default()
}

fn save(me: u64, presets: &[Preset]) -> bool {
   match storage::set(&key(me), &presets.to_vec().to_json()) {
      Ok(()) => true,
      Err(err) => {
         write(Level::Error, &format!("saving presets: {err:?}"));
         false
      },
   }
}

fn base64(bytes: &[u8]) -> String {
   const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
   let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
   for chunk in bytes.chunks(3) {
      let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
      let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
      for (i, shift) in [18, 12, 6, 0].into_iter().enumerate() {
         if i <= chunk.len() {
            out.push(char::from(TABLE[((n >> shift) & 63) as usize]));
         } else {
            out.push('=');
         }
      }
   }
   out
}

/// The picture behind `hash` as a data URL, which is what Discord takes to set one.
async fn image(kind: &str, me: u64, hash: &str, size: u32) -> Result<String, String> {
   let animated = hash.starts_with("a_");
   let ext = if animated { "gif" } else { "png" };
   let response = fetch(HttpRequest {
      method:  HttpMethod::Get,
      url:     format!("https://cdn.discordapp.com/{kind}/{me}/{hash}.{ext}?size={size}"),
      headers: vec![],
      body:    None,
   })
   .await
   .map_err(|err| format!("{err:?}"))?;
   if response.status != 200 || response.body.is_empty() {
      return Err(format!("HTTP {}", response.status));
   }
   Ok(format!("data:image/{ext};base64,{}", base64(&response.body)))
}

async fn json(path: String) -> Result<Value, String> {
   let response = get(path).await.map_err(|err| err.name().to_owned())?;
   if response.status != 200 {
      return Err(format!("HTTP {}", response.status));
   }
   Value::parse(&response.body).ok_or_else(|| "bad reply".to_owned())
}

fn text_of(value: &Value, key: &str) -> Option<String> {
   value.get(key)?.text()
}

async fn snapshot(me: u64, name: String) -> Result<Preset, String> {
   let user = json("/users/@me".to_owned()).await?;
   let profile = json(format!("/users/{me}/profile?with_mutual_guilds=false"))
      .await?
      .get("user_profile")
      .ok_or("no profile")?;
   let avatar_hash = text_of(&user, "avatar");
   let banner_hash = text_of(&user, "banner").or_else(|| text_of(&profile, "banner"));
   let avatar_data = match &avatar_hash {
      Some(hash) => Some(image("avatars", me, hash, 512).await.map_err(|err| format!("avatar: {err}"))?),
      None => None,
   };
   let banner_data = match &banner_hash {
      Some(hash) => Some(image("banners", me, hash, 1024).await.map_err(|err| format!("banner: {err}"))?),
      None => None,
   };
   let theme_colors = profile
      .get("theme_colors")
      .map(|colors| colors.items().iter().filter_map(Value::unsigned).collect::<Vec<_>>())
      .filter(|colors| !colors.is_empty());
   Ok(Preset {
      name,
      timestamp: now(),
      global_name: text_of(&user, "global_name"),
      avatar_hash,
      avatar_data,
      banner_hash,
      banner_data,
      bio: text_of(&profile, "bio"),
      pronouns: text_of(&profile, "pronouns"),
      accent_color: profile
         .get("accent_color")
         .and_then(|color| color.unsigned())
         .or_else(|| user.get("accent_color").and_then(|color| color.unsigned())),
      theme_colors,
   })
}

async fn patch(path: &str, body: String) -> Result<(), String> {
   let response = send(Write {
      method: WriteMethod::Patch,
      path:   path.to_owned(),
      body:   Some(body),
   })
   .await
   .map_err(|err| err.name().to_owned())?;
   match response.status {
      200..=299 => Ok(()),
      429 => Err("Discord is rate limiting profile changes, try again later".to_owned()),
      status => {
         let reason = Value::parse(&response.body).and_then(|body| text_of(&body, "message"));
         Err(reason.map_or_else(|| format!("HTTP {status}"), |reason| format!("{reason} ({status})")))
      },
   }
}

async fn apply(preset: &Preset) -> Result<(), String> {
   let user = json("/users/@me".to_owned()).await?;
   let current_avatar = text_of(&user, "avatar");
   let current_banner = text_of(&user, "banner");
   let avatar = (current_avatar != preset.avatar_hash).then(|| preset.avatar_data.clone());
   let banner = (current_banner != preset.banner_hash).then(|| preset.banner_data.clone());
   patch("/users/@me", UserPatch {
      global_name: preset.global_name.clone(),
      avatar,
      banner,
   }
   .to_json())
   .await?;
   patch("/users/@me/profile", ProfilePatch {
      bio:          preset.bio.clone().unwrap_or_default(),
      pronouns:     preset.pronouns.clone().unwrap_or_default(),
      accent_color: preset.accent_color,
      theme_colors: preset.theme_colors.clone(),
   }
   .to_json())
   .await
}

fn stack(gap: Space, align: Align) -> Stack {
   Stack { gap, align, wrap: false }
}

fn label(value: String, style: TextStyle) -> Component {
   Component::Text(Text { value, style, color: None })
}

fn button(tag: u32, label: &str, style: ButtonStyle) -> Result<Node, String> {
   Node::create(tag, &Component::Button(Button {
      label: label.to_owned(),
      icon: None,
      style,
      active: false,
      disabled: false,
   }))
   .map_err(|err| err.name().to_owned())
}

fn row(index: u32, preset: &Preset, me: u64) -> Result<Node, String> {
   let ui = |err: sunbird::plugin::ui::UiError| err.name().to_owned();
   let row = Node::create(TAG_PAGE, &Component::Row(stack(Space::Md, Align::Center))).map_err(ui)?;
   if let Some(hash) = &preset.avatar_hash {
      let picture = Node::create(TAG_PAGE, &Component::Image(Image {
         url:    format!("https://cdn.discordapp.com/avatars/{me}/{hash}.png?size=64"),
         width:  40,
         height: 40,
      }))
      .map_err(ui)?;
      row.insert(&picture, None);
   }
   let info = Node::create(TAG_PAGE, &Component::Column(stack(Space::Xs, Align::Start))).map_err(ui)?;
   info.insert(&Node::create(TAG_PAGE, &label(preset.name.clone(), TextStyle::Label)).map_err(ui)?, None);
   let detail = [preset.global_name.clone(), preset.pronouns.clone()]
      .into_iter()
      .flatten()
      .filter(|part| !part.is_empty())
      .collect::<Vec<_>>()
      .join(" · ");
   if !detail.is_empty() {
      info.insert(&Node::create(TAG_PAGE, &label(detail, TextStyle::Muted)).map_err(ui)?, None);
   }
   row.insert(&info, None);
   row.insert(&button(TAG_LOAD + index, "Load", ButtonStyle::Primary)?, None);
   row.insert(&button(TAG_UPDATE + index, "Update", ButtonStyle::Secondary)?, None);
   row.insert(&button(TAG_DELETE + index, "Delete", ButtonStyle::Danger)?, None);
   Ok(row)
}

fn redraw() {
   let Some(me) = current_user() else { return };
   STATE.with_borrow_mut(|state| {
      let presets = state.presets.clone();
      let Some(page) = state.page.as_mut() else { return };
      for old in page.rows.drain(..) {
         page.list.remove(&old);
      }
      if presets.is_empty() {
         if let Ok(empty) = Node::create(TAG_PAGE, &label("No presets yet.".to_owned(), TextStyle::Muted)) {
            page.list.insert(&empty, None);
            page.rows.push(empty);
         }
         return;
      }
      for (index, preset) in presets.iter().enumerate() {
         let Ok(index) = u32::try_from(index) else { break };
         match row(index, preset, me) {
            Ok(node) => {
               page.list.insert(&node, None);
               page.rows.push(node);
            },
            Err(err) => write(Level::Warn, &format!("preset row: {err}")),
         }
      }
   });
}

fn status(text: &str) {
   STATE.with_borrow(|state| {
      if let Some(page) = &state.page {
         let _ = page.status.update(&label(text.to_owned(), TextStyle::Muted));
      }
   });
}

fn open() -> Result<(), String> {
   let me = current_user().ok_or("not signed in yet")?;
   let ui = |err: sunbird::plugin::ui::UiError| err.name().to_owned();
   let root = Node::create(TAG_PAGE, &Component::Column(stack(Space::Md, Align::Stretch))).map_err(ui)?;
   let top = Node::create(TAG_PAGE, &Component::Row(stack(Space::Sm, Align::Center))).map_err(ui)?;
   let name = Node::create(TAG_NAME, &Component::Input(Input {
      initial:     String::new(),
      placeholder: "Preset name".to_owned(),
      style:       InputStyle::Plain,
      multiline:   false,
   }))
   .map_err(ui)?;
   top.insert(&name, None);
   top.insert(&button(TAG_SAVE, "Save current", ButtonStyle::Primary)?, None);
   root.insert(&top, None);
   let status = Node::create(TAG_PAGE, &label(
      "Saves your avatar, banner, display name, bio, pronouns and colors.".to_owned(),
      TextStyle::Muted,
   ))
   .map_err(ui)?;
   root.insert(&status, None);
   root.insert(&Node::create(TAG_PAGE, &Component::Divider).map_err(ui)?, None);
   let list = Node::create(TAG_PAGE, &Component::Column(stack(Space::Sm, Align::Stretch))).map_err(ui)?;
   root.insert(&list, None);
   let mounted = open_page("Profile Sets", &root).map_err(ui)?;
   STATE.with_borrow_mut(|state| {
      state.presets = load(me);
      state.name.clear();
      state.page = Some(Page {
         _mounted: mounted,
         _root: root,
         name,
         status,
         list,
         rows: Vec::new(),
      });
   });
   redraw();
   Ok(())
}

/// False while another save or load is still going.
fn claim() -> bool {
   STATE.with_borrow_mut(|state| !std::mem::replace(&mut state.busy, true))
}

fn release() {
   STATE.with_borrow_mut(|state| state.busy = false);
}

async fn save_current(index: Option<usize>) {
   let Some(me) = current_user() else { return };
   let name = match index {
      Some(index) => STATE.with_borrow(|state| state.presets.get(index).map(|preset| preset.name.clone())),
      None => {
         let typed = STATE.with_borrow(|state| state.name.trim().to_owned());
         let typed: String = typed.chars().take(MAX_NAME).collect();
         if typed.is_empty() {
            status("Type a name for the preset first.");
            return;
         }
         Some(typed)
      },
   };
   let Some(name) = name else { return };
   if index.is_none() && STATE.with_borrow(|state| state.presets.len()) >= MAX_PRESETS {
      status("Too many presets. Delete one first.");
      return;
   }
   if !claim() {
      return;
   }
   status("Saving your current profile...");
   let result = snapshot(me, name.clone()).await;
   release();
   let preset = match result {
      Ok(preset) => preset,
      Err(err) => {
         status(&format!("Couldn't save: {err}"));
         return;
      },
   };
   let (saved, updated) = STATE.with_borrow_mut(|state| {
      state.presets = load(me);
      let updated = match index.filter(|&index| index < state.presets.len()) {
         Some(index) => {
            state.presets[index] = preset;
            true
         },
         None => {
            state.presets.push(preset);
            false
         },
      };
      (save(me, &state.presets), updated)
   });
   if saved {
      let done = if updated { "Updated" } else { "Saved" };
      status(&format!("{done} \"{name}\"."));
      STATE.with_borrow(|state| {
         if let Some(page) = &state.page
            && index.is_none()
         {
            page.name.set_input("");
         }
      });
   } else {
      status("Couldn't write the preset to storage.");
   }
   redraw();
}

async fn load_preset(index: usize) {
   let Some(preset) = STATE.with_borrow(|state| state.presets.get(index).cloned()) else { return };
   if !claim() {
      return;
   }
   status(&format!("Loading \"{}\"...", preset.name));
   let result = apply(&preset).await;
   release();
   match result {
      Ok(()) => {
         status(&format!("Loaded \"{}\".", preset.name));
         toast(&format!("Profile set to {}", preset.name));
      },
      Err(err) => status(&format!("Couldn't load \"{}\": {err}", preset.name)),
   }
}

fn delete(index: usize) {
   let Some(me) = current_user() else { return };
   let removed = STATE.with_borrow_mut(|state| {
      if index >= state.presets.len() {
         return None;
      }
      let preset = state.presets.remove(index);
      save(me, &state.presets).then_some(preset.name)
   });
   if let Some(name) = removed {
      status(&format!("Deleted \"{name}\"."));
   }
   redraw();
}

struct ProfileSets;

#[sunbird_sdk::plugin(
   grants: [discord_write, http],
   description: "Save your profile as presets and switch between them",
   version: "1.0.1",
   author: "Cindercord",
   warning: "Loading a preset changes your profile; Nitro-only parts fail without Nitro",
)]
impl Plugin for ProfileSets {
   async fn init() -> Result<(), String> {
      define(&[Spec {
         key:         OPEN_KEY.to_owned(),
         title:       "Open Profile Sets".to_owned(),
         description: Some("Save, load and delete profile presets".to_owned()),
         kind:        Kind::Button(None),
      }]);
      Ok(())
   }

   async fn setting_pressed(key: String) {
      if key == OPEN_KEY
         && let Err(err) = open()
      {
         toast(&format!("Profile Sets: {err}"));
      }
   }

   async fn ui_event(tag: u32, event: Event, _place: Place) {
      match (tag, event) {
         (TAG_NAME, Event::Input(text)) => STATE.with_borrow_mut(|state| state.name = text),
         (TAG_NAME, Event::Submit(text)) => {
            STATE.with_borrow_mut(|state| state.name = text);
            save_current(None).await;
         },
         (TAG_SAVE, Event::Press) => save_current(None).await,
         (TAG_PAGE, Event::Dismissed) => STATE.with_borrow_mut(|state| state.page = None),
         (tag, Event::Press) if (TAG_LOAD..TAG_UPDATE).contains(&tag) => {
            load_preset((tag - TAG_LOAD) as usize).await;
         },
         (tag, Event::Press) if (TAG_UPDATE..TAG_DELETE).contains(&tag) => {
            save_current(Some((tag - TAG_UPDATE) as usize)).await;
         },
         (tag, Event::Press) if (TAG_DELETE..TAG_DELETE + 1000).contains(&tag) => {
            delete((tag - TAG_DELETE) as usize);
         },
         _ => {},
      }
   }
}
