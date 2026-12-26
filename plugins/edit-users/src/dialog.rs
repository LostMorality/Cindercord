//! The Edit User dialog, laid out as the original's.

use crate::{
   Hook,
   NAME_MAX,
   edits::{
      Cosmetic,
      DISABLE_NICKS,
      DISABLE_SERVER_AVATARS,
      DISABLE_SERVER_BANNERS,
      Edit,
      KEEP_SERVER_AVATAR,
      KEEP_SERVER_BANNER,
      OVERRIDE_ROLE_COLOR,
      PREFER_SERVER_NICKS,
      USE_DEFAULT_AVATAR,
      clean,
      hex,
   },
   exports::sunbird::plugin::ui_handler::Event,
   pictures::{
      self,
      Picture,
   },
   shop,
   sunbird::plugin::files::show_picture,
   sunbird::plugin::ui::{
      Align,
      BoxStyle,
      Button,
      ButtonStyle,
      ColorSwatches,
      Component,
      Dialog,
      DialogSize,
      Image,
      Input,
      InputStyle,
      Justify,
      Label,
      Mounted,
      Node,
      Select,
      SelectEntry,
      Space,
      Stack,
      Toggle,
      UiError,
      open_dialog,
   },
};

const TABS: [(Tab, &str, &str); 4] = [
   (Tab::Name, "name", "Display Name"),
   (Tab::Avatar, "avatar", "Avatar"),
   (Tab::Banner, "banner", "Banner"),
   (Tab::Profile, "profile", "Profile"),
];
const DEFAULT_TAG: &str = "default";
/// Offered where the client can take Discord's own tag off a name.
const HIDDEN_TAG: &str = "NONE";
/// The original's tags.
const TAGS: [(&str, &str); 6] = [
   (DEFAULT_TAG, "Default"),
   ("BOT", "App"),
   ("OFFICIAL", "Official"),
   ("SERVER", "Server"),
   ("ORIGINAL_POSTER", "Original Poster"),
   (HIDDEN_TAG, "Hide tag"),
];
const PRONOUNS_MAX: usize = 40;
/// The banner's preview, as wide as the dialog's text.
const BANNER: (u32, u32) = (552, 120);
/// What the color field's first swatch, which clears the color, is drawn in.
const NO_COLOR: u32 = 0x0080_848E;

const COLUMN: BoxStyle = BoxStyle {
   row:          false,
   gap:          0,
   align:        Align::Stretch,
   justify:      Justify::Start,
   wrap:         false,
   fill:         true,
   width:        None,
   min_width:    None,
   max_width:    None,
   height:       None,
   padding:      (0, 0),
   margin:       (0, 0),
   background:   None,
   border:       None,
   border_width: 0,
   radius:       0,
   opacity:      1.0,
   hover:        None,
   pressable:    false,
};

const ROW: BoxStyle = BoxStyle {
   row: true,
   gap: 12,
   align: Align::Center,
   ..COLUMN
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tab {
   Name,
   Avatar,
   Banner,
   Profile,
}

/// What a press asks for beyond the dialog itself.
pub enum Then {
   Close,
   Save { shop: bool },
   Shop(String),
   Copy(String),
   Pick(Tab),
}

/// The person the dialog is about.
pub struct Person {
   pub id:       u64,
   pub username: String,
   /// What they show without an edit.
   pub shown:    String,
   pub avatar:   Option<String>,
   pub banner:   Option<String>,
}

/// The parts of a color field that follow its value.
struct ColorParts {
   value: Node,
   reset: Node,
   /// Where in [`Editor::shown`] the switch only a picked color has a use for
   /// is.
   needs: Option<usize>,
}

/// A picture's field: the box with its preview, the preview's node, and the
/// button that clears it.
struct PictureParts {
   place:   Node,
   preview: Option<Node>,
   reset:   Node,
}

pub struct Editor {
   pub person: Person,
   pub draft:  Edit,
   /// Tells one opened dialog from the next, for an answer that comes late.
   pub serial: u64,
   tab:        Tab,
   busy:       bool,
   error:      Option<(Tab, String)>,
   shop_link:  String,
   copy_from:  String,
   /// The files chosen since the dialog opened, avatar and banner, with what
   /// previews them.
   pub chosen: [Option<(Vec<u8>, Option<String>)>; 2],
   /// The addresses saved before it opened.
   urls:       [String; 2],
   picture:    Option<PictureParts>,
   notice:     Node,
   body:       Node,
   /// What `notice` and `body` hold now.
   shown:      Vec<(bool, Node)>,
   color:      Option<ColorParts>,
   apply:      Option<Node>,
   copy:       Option<Node>,
   reset:      Node,
   save:       Node,
   _root:      Node,
   _footer:    Node,
   _dialog:    Mounted,
}

fn boxed(style: &BoxStyle) -> Result<Node, UiError> {
   Node::create_box(Hook::Dialog.into(), style)
}

fn label(text: &str, size: u32, weight: u32, color: &str) -> Result<Node, UiError> {
   Node::create_label(Hook::Dialog.into(), &words(text, size, weight, color))
}

fn words(text: &str, size: u32, weight: u32, color: &str) -> Label {
   Label {
      text: text.to_owned(),
      size,
      weight,
      color: Some(color.to_owned()),
      opacity: 1.0,
      clip: false,
   }
}

fn heading(text: &str) -> Result<Node, UiError> {
   label(text, 16, 500, "text-strong")
}

fn note(text: &str) -> Result<Node, UiError> {
   label(text, 14, 400, "text-subtle")
}

fn pressed(label: &str, style: ButtonStyle, disabled: bool) -> Component {
   Component::Button(Button {
      label: label.to_owned(),
      icon: None,
      active: matches!(style, ButtonStyle::Danger),
      style,
      disabled,
   })
}

fn button(tag: Hook, label: &str, disabled: bool) -> Result<Node, UiError> {
   Node::create(
      tag.into(),
      &pressed(label, ButtonStyle::Secondary, disabled),
   )
}

fn input(tag: Hook, initial: &str, placeholder: &str) -> Result<Node, UiError> {
   Node::create(
      tag.into(),
      &Component::Input(Input {
         initial:     initial.to_owned(),
         placeholder: placeholder.to_owned(),
         style:       InputStyle::Plain,
         multiline:   false,
      }),
   )
}

fn divider() -> Result<Node, UiError> {
   boxed(&BoxStyle {
      height: Some(1),
      background: Some("border-subtle".to_owned()),
      ..COLUMN
   })
}

fn section(children: impl IntoIterator<Item = Node>) -> Result<Node, UiError> {
   filled(&BoxStyle { gap: 8, ..COLUMN }, children)
}

fn filled(style: &BoxStyle, children: impl IntoIterator<Item = Node>) -> Result<Node, UiError> {
   let parent = boxed(style)?;
   for child in children {
      parent.insert(&child, None);
   }
   Ok(parent)
}

/// The row of [`switch`], faded and dead to presses while `disabled`.
const fn switch_box(disabled: bool) -> BoxStyle {
   BoxStyle {
      gap: 16,
      align: Align::Start,
      justify: Justify::Between,
      opacity: if disabled { 0.5 } else { 1.0 },
      pressable: !disabled,
      ..ROW
   }
}

/// The original's switch row: its words beside it, and a click on either.
fn switch(
   tag: Hook,
   title: &str,
   description: Option<&str>,
   on: bool,
   disabled: bool,
) -> Result<Node, UiError> {
   let texts = boxed(&BoxStyle {
      gap: 4,
      max_width: Some(500),
      ..COLUMN
   })?;
   texts.insert(&heading(title)?, None);
   if let Some(description) = description {
      texts.insert(&note(description)?, None);
   }
   let line = Node::create_box(tag.into(), &switch_box(disabled))?;
   line.insert(&texts, None);
   line.insert(
      &Node::create(
         tag.into(),
         &Component::Toggle(Toggle {
            label: String::new(),
            on,
         }),
      )?,
      None,
   );
   Ok(line)
}

fn color_words(value: &str) -> Label {
   if value.is_empty() {
      words("Default", 14, 400, "text-subtle")
   } else {
      words(
         &format!("#{}", value.to_uppercase()),
         14,
         400,
         "text-default",
      )
   }
}

fn color_field(
   title: &str,
   pick: Hook,
   clear: Hook,
   value: &str,
) -> Result<(Node, ColorParts), UiError> {
   let color = hex(value).unwrap_or(NO_COLOR);
   let swatches = Node::create_color_swatches(pick.into(), &ColorSwatches {
      color,
      default: NO_COLOR,
      presets: Vec::new(),
   })
   .or_else(|_| Node::create_color_picker(pick.into(), color))?;
   let shown = Node::create_label(Hook::Dialog.into(), &color_words(value))?;
   let reset = button(clear, "Reset Colour", value.is_empty())?;
   let row = boxed(&ROW)?;
   row.insert(&swatches, None);
   let wide = boxed(&COLUMN)?;
   wide.insert(&shown, None);
   row.insert(&wide, None);
   row.insert(&reset, None);
   Ok((section([heading(title)?, row])?, ColorParts {
      value: shown,
      reset,
      needs: None,
   }))
}

fn trimmed(picture: &Picture) -> Picture {
   Picture {
      url: picture.url.trim().to_owned(),
      ..picture.clone()
   }
}

/// `color` as the original keeps it, blank for the swatch that clears it.
fn picked(color: &str) -> Option<String> {
   let digits = color.strip_prefix('#')?.to_ascii_lowercase();
   let value = hex(&digits)?;
   Some(if value == NO_COLOR {
      String::new()
   } else {
      digits
   })
}

impl Editor {
   pub fn open(serial: u64, person: Person, draft: Edit) -> Result<Self, UiError> {
      let root = boxed(&BoxStyle { gap: 20, ..COLUMN })?;
      let tabs = Node::create_tabs(Hook::Tabs.into(), &Select {
         entries:  TABS
            .iter()
            .map(|(_, id, label)| {
               SelectEntry {
                  value: (*id).to_owned(),
                  label: (*label).to_owned(),
               }
            })
            .collect(),
         selected: Some(TABS[0].1.to_owned()),
      })?;
      root.insert(&filled(&COLUMN, [tabs, divider()?])?, None);
      let notice = boxed(&COLUMN)?;
      root.insert(&notice, None);
      let body = boxed(&BoxStyle { gap: 20, ..COLUMN })?;
      root.insert(&body, None);

      let footer = Node::create(
         Hook::Dialog.into(),
         &Component::Row(Stack {
            gap:   Space::Sm,
            align: Align::Center,
            wrap:  false,
         }),
      )?;
      let reset = Node::create(
         Hook::ResetAll.into(),
         &pressed("Reset All", ButtonStyle::Danger, false),
      )?;
      let save = Node::create(
         Hook::Save.into(),
         &pressed("Save", ButtonStyle::Primary, false),
      )?;
      footer.insert(&reset, None);
      footer.insert(&save, None);
      let dialog = open_dialog(
         &Dialog {
            title:    format!("Edit User {}", person.username),
            subtitle: None,
            size:     DialogSize::Medium,
         },
         &root,
         Some(&footer),
      )?;
      let urls = [draft.avatar.url.clone(), draft.banner.url.clone()];
      let mut editor = Self {
         person,
         draft,
         serial,
         tab: Tab::Name,
         busy: false,
         error: None,
         shop_link: String::new(),
         chosen: [None, None],
         urls,
         picture: None,
         copy_from: String::new(),
         notice,
         body,
         shown: Vec::new(),
         color: None,
         apply: None,
         copy: None,
         reset,
         save,
         _root: root,
         _footer: footer,
         _dialog: dialog,
      };
      editor.draw()?;
      Ok(editor)
   }

   fn put(&mut self, node: Node) {
      self.body.insert(&node, None);
      self.shown.push((false, node));
   }

   /// Draws the tab shown, what went wrong on it, and the footer.
   pub fn draw(&mut self) -> Result<(), UiError> {
      for (noticed, node) in self.shown.drain(..) {
         if noticed {
            self.notice.remove(&node);
         } else {
            self.body.remove(&node);
         }
      }
      self.color = None;
      self.picture = None;
      self.apply = None;
      self.copy = None;
      if let Some((tab, message)) = &self.error
         && *tab == self.tab
      {
         let line = filled(
            &BoxStyle {
               padding: (12, 8),
               background: Some("background-feedback-critical".to_owned()),
               radius: 8,
               ..COLUMN
            },
            [label(message, 14, 400, "text-feedback-critical")?],
         )?;
         self.notice.insert(&line, None);
         self.shown.push((true, line));
      }
      self
         .reset
         .update(&pressed("Reset All", ButtonStyle::Danger, self.busy))?;
      self
         .save
         .update(&pressed("Save", ButtonStyle::Primary, self.busy))?;
      match self.tab {
         Tab::Name => self.draw_name(),
         Tab::Avatar => self.draw_avatar(),
         Tab::Banner => self.draw_banner(),
         Tab::Profile => self.draw_profile(),
      }
   }

   fn draw_name(&mut self) -> Result<(), UiError> {
      self.put(section([
         heading("Display Name")?,
         input(Hook::Name, &self.draft.name, &self.person.shown)?,
      ])?);
      let (field, mut parts) = color_field(
         "Username Colour",
         Hook::NameColor,
         Hook::ClearNameColor,
         &self.draft.color,
      )?;
      self.put(field);
      if crate::colors_names() {
         let over = switch(
            Hook::OverrideRoles,
            "Override server role colours",
            Some("Use the custom username colour even when the user has a coloured role."),
            self.draft.has(OVERRIDE_ROLE_COLOR),
            self.draft.color.is_empty(),
         )?;
         self.put(over);
         parts.needs = self.shown.len().checked_sub(1);
      }
      self.color = Some(parts);
      self.put(divider()?);
      let hidden = self.draft.has(DISABLE_NICKS);
      self.put(switch(
         Hook::HideNicks,
         "Hide server nicknames",
         None,
         hidden,
         false,
      )?);
      self.put(divider()?);
      self.put(switch(
         Hook::PreferNicks,
         "Prefer server nicknames over the override",
         None,
         self.draft.has(PREFER_SERVER_NICKS),
         hidden,
      )?);
      Ok(())
   }

   fn picture_of(&mut self, tab: Tab) -> &mut Picture {
      if tab == Tab::Banner {
         &mut self.draft.banner
      } else {
         &mut self.draft.avatar
      }
   }

   /// Where the preview of the picture on this tab is read from: the file
   /// chosen, the address typed, or without a saved one what Discord shows.
   fn preview_url(&mut self) -> Option<String> {
      let tab = self.tab;
      let id = self.person.id;
      let at = usize::from(tab == Tab::Banner);
      if let Some((_, shown)) = &self.chosen[at] {
         return shown.clone();
      }
      let discord = |hash: &str| {
         if at == 1 {
            format!("https://cdn.discordapp.com/banners/{id}/{hash}.png?size=480")
         } else {
            format!("https://cdn.discordapp.com/avatars/{id}/{hash}.png?size=128")
         }
      };
      let picture = self.picture_of(tab);
      if let Some(file) = &picture.file {
         return Some(discord(file));
      }
      let url = picture.url.trim();
      if !url.is_empty() {
         return pictures::is_web(url).then(|| url.to_owned());
      }
      if !self.urls[at].is_empty() {
         return None;
      }
      let own = if at == 1 {
         &self.person.banner
      } else {
         &self.person.avatar
      };
      match own {
         Some(hash) => Some(discord(hash)),
         None if at == 1 => None,
         None => {
            Some(format!(
               "https://cdn.discordapp.com/embed/avatars/{}.png",
               (id >> 22) % 6
            ))
         },
      }
   }

   fn preview(&mut self) -> Option<Node> {
      let url = self.preview_url();
      if self.tab == Tab::Avatar {
         return Node::create_avatar(Hook::Dialog.into(), &url?, 80).ok();
      }
      match url {
         Some(url) => {
            Node::create(
               Hook::Dialog.into(),
               &Component::Image(Image {
                  url,
                  width: BANNER.0,
                  height: BANNER.1,
               }),
            )
            .ok()
         },
         None => {
            let color = hex(&self.draft.banner_color)?;
            boxed(&BoxStyle {
               height: Some(BANNER.1),
               background: Some(format!("#{color:06x}")),
               radius: 8,
               ..COLUMN
            })
            .ok()
         },
      }
   }

   /// The original's image field: a preview, a file to choose and an address.
   fn picture_field(&mut self) -> Result<Node, UiError> {
      let tab = self.tab;
      let banner = tab == Tab::Banner;
      let filed = self.chosen[usize::from(banner)].is_some() || self.picture_of(tab).file.is_some();
      let url = self.picture_of(tab).url.clone();
      let place = boxed(&BoxStyle { fill: banner, ..COLUMN })?;
      let preview = self.preview();
      if let Some(preview) = &preview {
         place.insert(preview, None);
      }
      let choose = button(Hook::ChooseImage, "Choose Image", self.busy)?;
      let reset = button(
         Hook::ResetImage,
         "Reset Image",
         self.busy || (!filed && url.is_empty()),
      )?;
      let buttons = filled(&BoxStyle { gap: 8, ..ROW }, [choose])?;
      buttons.insert(&reset, None);
      let (title, optional) = if banner {
         ("Banner Image", "Optional banner URL")
      } else {
         ("Avatar Image", "Optional avatar URL")
      };
      // A chosen file goes over the address, which can't be typed until it is
      // reset.
      let address = if filed {
         note(optional)?
      } else {
         input(Hook::ImageUrl, &url, optional)?
      };
      let field = if banner {
         let field = section([heading(title)?])?;
         field.insert(&place, None);
         field.insert(&buttons, None);
         field
      } else {
         let row = boxed(&ROW)?;
         row.insert(&place, None);
         row.insert(&buttons, None);
         section([heading(title)?, row])?
      };
      field.insert(&address, None);
      self.picture = Some(PictureParts {
         place,
         preview,
         reset,
      });
      Ok(field)
   }

   /// Shows what the address typed so far leads to, leaving the field alone.
   fn show_preview(&mut self) {
      let preview = self.preview();
      let blank = self.busy || self.picture_of(self.tab).url.is_empty();
      if let Some(parts) = &mut self.picture {
         if let Some(old) = parts.preview.take() {
            parts.place.remove(&old);
         }
         if let Some(preview) = &preview {
            parts.place.insert(preview, None);
         }
         parts.preview = preview;
         let _ = parts
            .reset
            .update(&pressed("Reset Image", ButtonStyle::Secondary, blank));
      }
   }

   /// Takes the file the user chose for `tab`, or says what is wrong with it.
   pub fn choose(&mut self, tab: Tab, bytes: Vec<u8>) {
      match pictures::check(&bytes) {
         Ok(()) => {
            let shown = show_picture(&bytes).ok();
            self.chosen[usize::from(tab == Tab::Banner)] = Some((bytes, shown));
            self.error = None;
            self.picture_of(tab).url.clear();
         },
         Err(message) => self.fail(tab, message),
      }
   }

   /// Shows `message` on `tab`.
   pub fn fail(&mut self, tab: Tab, message: String) {
      self.error = Some((tab, message));
   }

   /// Moves to `tab`, whose address can't be used.
   pub fn refuse(&mut self, tab: Tab) {
      self.tab = tab;
      self.fail(tab, pictures::BAD_URL.to_owned());
   }

   fn draw_avatar(&mut self) -> Result<(), UiError> {
      let plain = self.draft.has(USE_DEFAULT_AVATAR);
      let id = self.person.id;
      let url = self.person.avatar.as_ref().filter(|_| !plain).map_or_else(
         || {
            format!(
               "https://cdn.discordapp.com/embed/avatars/{}.png",
               (id >> 22) % 6
            )
         },
         |hash| format!("https://cdn.discordapp.com/avatars/{id}/{hash}.png?size=128"),
      );
      if pictures::drawn() && !plain {
         let field = self.picture_field()?;
         self.put(field);
      } else {
         let picture = Node::create_avatar(Hook::Dialog.into(), &url, 80)?;
         let row = boxed(&ROW)?;
         row.insert(&picture, None);
         if plain {
            row.insert(&note("Using Discord's default avatar.")?, None);
         }
         self.put(section([heading("Avatar Image")?, row])?);
      }
      self.put(switch(
         Hook::DefaultAvatar,
         "Use Discord\u{2019}s default avatar",
         Some("Show the default Discord avatar for this user in every server and DM."),
         plain,
         false,
      )?);
      self.put(divider()?);
      self.put(switch(
         Hook::HideAvatars,
         "Hide server avatars",
         None,
         self.draft.has(DISABLE_SERVER_AVATARS),
         plain,
      )?);
      if pictures::drawn() {
         self.put(divider()?);
         self.put(switch(
            Hook::KeepAvatars,
            "Prefer server avatars over the override",
            None,
            self.draft.has(KEEP_SERVER_AVATAR),
            plain || self.draft.has(DISABLE_SERVER_AVATARS),
         )?);
      }
      Ok(())
   }

   fn draw_banner(&mut self) -> Result<(), UiError> {
      if pictures::drawn() {
         let field = self.picture_field()?;
         self.put(field);
      }
      let (field, parts) = color_field(
         "Banner Colour",
         Hook::BannerColor,
         Hook::ClearBannerColor,
         &self.draft.banner_color,
      )?;
      self.put(field);
      self.color = Some(parts);
      self.put(divider()?);
      self.put(switch(
         Hook::HideBanners,
         "Hide server banners",
         None,
         self.draft.has(DISABLE_SERVER_BANNERS),
         false,
      )?);
      if pictures::drawn() {
         self.put(divider()?);
         self.put(switch(
            Hook::KeepBanners,
            "Prefer server banners over the override",
            None,
            self.draft.has(KEEP_SERVER_BANNER),
            self.draft.has(DISABLE_SERVER_BANNERS),
         )?);
      }
      Ok(())
   }

   /// The person's cosmetics by the names of the original's rows, in Discord's
   /// order of their numbers.
   const fn cosmetics(&mut self) -> [&mut Option<Cosmetic>; shop::KINDS] {
      [
         &mut self.draft.decoration,
         &mut self.draft.effect,
         &mut self.draft.nameplate,
         &mut self.draft.frame,
      ]
   }

   fn cosmetic_list(&self) -> Result<Node, UiError> {
      let list = boxed(&BoxStyle {
         background: Some("card-background-default".to_owned()),
         border: Some("border-subtle".to_owned()),
         border_width: 1,
         radius: 8,
         ..COLUMN
      })?;
      let rows = [
         (
            Hook::ClearDecoration,
            "Avatar Decoration",
            &self.draft.decoration,
         ),
         (Hook::ClearEffect, "Profile Effect", &self.draft.effect),
         (Hook::ClearNameplate, "Nameplate", &self.draft.nameplate),
         (Hook::ClearFrame, "Profile Frame", &self.draft.frame),
      ];
      for (at, (clear, title, item)) in rows.into_iter().enumerate() {
         if at > 0 {
            list.insert(&divider()?, None);
         }
         let row = boxed(&BoxStyle {
            padding: (12, 10),
            ..ROW
         })?;
         let asset = item.as_ref().and_then(|item| item.asset.as_ref());
         if let (0, Some(asset)) = (at, asset) {
            let picture = Component::Image(Image {
               url:    format!(
                  "https://cdn.discordapp.com/avatar-decoration-presets/{asset}.png?size=64&\
                   passthrough=true"
               ),
               width:  40,
               height: 40,
            });
            row.insert(&Node::create(Hook::Dialog.into(), &picture)?, None);
         }
         let texts = boxed(&BoxStyle { gap: 2, ..COLUMN })?;
         texts.insert(&label(title, 14, 500, "text-default")?, None);
         match item {
            Some(Cosmetic {
               name: Some(name),
               sku,
               ..
            }) => {
               texts.insert(&note(name)?, None);
               texts.insert(&label(&format!("SKU {sku}"), 12, 400, "text-subtle")?, None);
            },
            Some(item) => texts.insert(&note(&item.sku)?, None),
            None => texts.insert(&note("Discord default")?, None),
         }
         row.insert(&texts, None);
         if item.is_some() {
            row.insert(&button(clear, "Reset", self.busy)?, None);
         }
         list.insert(&row, None);
      }
      Ok(list)
   }

   fn draw_profile(&mut self) -> Result<(), UiError> {
      self.put(section([
         heading("Pronouns")?,
         input(Hook::Pronouns, &self.draft.pronouns, "Enter pronouns")?,
      ])?);
      self.put(divider()?);
      self.put(section([
         heading("Cosmetic Overrides")?,
         self.cosmetic_list()?,
      ])?);

      let apply = button(
         Hook::ApplyItem,
         "Apply Item",
         self.busy || self.shop_link.trim().is_empty(),
      )?;
      let line = boxed(&ROW)?;
      line.insert(
         &filled(&COLUMN, [input(
            Hook::ShopLink,
            &self.shop_link,
            "Shop link or SKU ID",
         )?])?,
         None,
      );
      line.insert(&apply, None);
      self.apply = Some(apply);
      let open = filled(
         &BoxStyle {
            fill: false,
            ..COLUMN
         },
         [button(Hook::OpenShop, "Save and Open Shop", self.busy)?],
      )?;
      let start = filled(&ROW, [open])?;
      self.put(section([
         heading("Add From the Shop")?,
         note("Use Share on a shop item to copy its link, or enter its SKU ID.")?,
         line,
         start,
      ])?);

      let copy = button(
         Hook::CopyCosmetics,
         "Copy Cosmetics",
         self.busy || self.copy_from.trim().is_empty(),
      )?;
      let line = boxed(&ROW)?;
      line.insert(
         &filled(&COLUMN, [input(
            Hook::CopyFrom,
            &self.copy_from,
            "User ID",
         )?])?,
         None,
      );
      line.insert(&copy, None);
      self.copy = Some(copy);
      self.put(section([
         heading("Copy From a User")?,
         note(
            "Copy someone's cosmetics. Will prefer decorations from the currently selected \
             server's profile if available.",
         )?,
         line,
      ])?);
      self.put(divider()?);

      let tag = if self.draft.tag.is_empty() {
         DEFAULT_TAG
      } else {
         &self.draft.tag
      };
      let tags = Node::create_select(Hook::PickTag.into(), &Select {
         entries:  TAGS
            .iter()
            .filter(|(value, _)| {
               *value != HIDDEN_TAG || crate::hides_tags() || self.draft.tag == HIDDEN_TAG
            })
            .map(|(value, label)| {
               SelectEntry {
                  value: (*value).to_owned(),
                  label: (*label).to_owned(),
               }
            })
            .collect(),
         selected: Some(tag.to_owned()),
      })?;
      self.put(section([heading("Message Tag")?, tags])?);
      Ok(())
   }

   /// Shows the color picked without drawing the field again, which would
   /// close the picker.
   fn show_color(&self, value: &str) {
      if let Some(parts) = &self.color {
         let _ = parts.value.update_label(&color_words(value));
         if let Some((_, needs)) = parts.needs.and_then(|at| self.shown.get(at)) {
            let _ = needs.update_box(&switch_box(value.is_empty()));
         }
         let _ = parts.reset.update(&pressed(
            "Reset Colour",
            ButtonStyle::Secondary,
            value.is_empty(),
         ));
      }
   }

   fn flip(&mut self, flag: u64) {
      self.draft.flags ^= flag;
   }

   /// Ends what [`Then::Shop`] or [`Then::Copy`] started, `found` being what
   /// it brought or why it failed.
   pub fn finish(&mut self, found: Result<shop::Worn, String>, copied: bool) {
      self.busy = false;
      match found {
         Ok(worn) => {
            for (slot, item) in self.cosmetics().into_iter().zip(worn) {
               if item.is_some() {
                  *slot = item;
               }
            }
            if copied {
               self.copy_from.clear();
            } else {
               self.shop_link.clear();
            }
         },
         Err(message) => self.error = Some((Tab::Profile, message)),
      }
   }

   fn start(&mut self, problem: Option<&str>) -> bool {
      self.error = problem.map(|problem| (Tab::Profile, problem.to_owned()));
      self.busy = problem.is_none();
      self.busy
   }

   /// Takes `event` in, and tells what the plugin is to do for it.
   pub fn event(&mut self, tag: Hook, event: Event) -> Option<Then> {
      match event {
         Event::Dismissed if tag == Hook::Dialog => return Some(Then::Close),
         Event::Input(text) => self.typed(tag, text),
         Event::Submit(text) => {
            self.typed(tag, text);
            return (!self.busy && matches!(tag, Hook::Name | Hook::Pronouns))
               .then_some(Then::Save { shop: false });
         },
         Event::Press | Event::Toggled(_) if !self.busy => {
            let then = self.pressed(tag);
            let _ = self.draw();
            return then;
         },
         _ => {},
      }
      None
   }

   fn typed(&mut self, tag: Hook, text: String) {
      match tag {
         Hook::Tabs => {
            if let Some((tab, ..)) = TABS.iter().find(|(_, id, _)| *id == text) {
               self.tab = *tab;
               let _ = self.draw();
            }
         },
         Hook::Name => self.draft.name = text,
         Hook::Pronouns => self.draft.pronouns = text,
         Hook::ImageUrl => {
            self.picture_of(self.tab).url = text;
            self.show_preview();
         },
         Hook::NameColor => {
            if let Some(color) = picked(&text) {
               self.show_color(&color);
               self.draft.color = color;
            }
         },
         Hook::BannerColor => {
            if let Some(color) = picked(&text) {
               self.show_color(&color);
               self.draft.banner_color = color;
            }
         },
         Hook::ShopLink => {
            self.shop_link = text;
            if let Some(apply) = &self.apply {
               let blank = self.busy || self.shop_link.trim().is_empty();
               let _ = apply.update(&pressed("Apply Item", ButtonStyle::Secondary, blank));
            }
         },
         Hook::CopyFrom => {
            self.copy_from = text;
            if let Some(copy) = &self.copy {
               let blank = self.busy || self.copy_from.trim().is_empty();
               let _ = copy.update(&pressed("Copy Cosmetics", ButtonStyle::Secondary, blank));
            }
         },
         Hook::PickTag => {
            self.draft.tag = if text == DEFAULT_TAG {
               String::new()
            } else {
               text
            };
         },
         _ => {},
      }
   }

   fn pressed(&mut self, tag: Hook) -> Option<Then> {
      match tag {
         Hook::HideNicks => self.flip(DISABLE_NICKS),
         Hook::PreferNicks if !self.draft.has(DISABLE_NICKS) => self.flip(PREFER_SERVER_NICKS),
         Hook::OverrideRoles if !self.draft.color.is_empty() => self.flip(OVERRIDE_ROLE_COLOR),
         Hook::DefaultAvatar => self.flip(USE_DEFAULT_AVATAR),
         Hook::HideAvatars if !self.draft.has(USE_DEFAULT_AVATAR) => {
            self.flip(DISABLE_SERVER_AVATARS);
         },
         Hook::KeepAvatars if !self.draft.has(USE_DEFAULT_AVATAR | DISABLE_SERVER_AVATARS) => {
            self.flip(KEEP_SERVER_AVATAR);
         },
         Hook::HideBanners => self.flip(DISABLE_SERVER_BANNERS),
         Hook::KeepBanners if !self.draft.has(DISABLE_SERVER_BANNERS) => {
            self.flip(KEEP_SERVER_BANNER);
         },
         Hook::ChooseImage => return Some(Then::Pick(self.tab)),
         Hook::ResetImage => {
            self.chosen[usize::from(self.tab == Tab::Banner)] = None;
            *self.picture_of(self.tab) = Picture::default();
            self.error = None;
         },
         Hook::ClearNameColor => self.draft.color.clear(),
         Hook::ClearBannerColor => self.draft.banner_color.clear(),
         Hook::ClearDecoration => self.draft.decoration = None,
         Hook::ClearEffect => self.draft.effect = None,
         Hook::ClearNameplate => self.draft.nameplate = None,
         Hook::ClearFrame => self.draft.frame = None,
         Hook::ApplyItem => {
            let sku = shop::sku_in(self.shop_link.trim());
            let problem = sku
               .is_none()
               .then_some("Paste a Discord Shop share link or enter a SKU ID.");
            if self.start(problem) {
               return sku.map(Then::Shop);
            }
         },
         Hook::CopyCosmetics => {
            let id = self.copy_from.trim().to_owned();
            let problem = (!shop::snowflake(&id)).then_some("Enter a Discord user ID.");
            if self.start(problem) {
               return Some(Then::Copy(id));
            }
         },
         Hook::ResetAll => {
            self.draft = Edit::default();
            self.chosen = [None, None];
            self.error = None;
         },
         Hook::Save => return Some(Then::Save { shop: false }),
         Hook::OpenShop => return Some(Then::Save { shop: true }),
         _ => {},
      }
      None
   }

   /// The draft as it is to be kept.
   pub fn result(&self) -> Edit {
      Edit {
         name: clean(&self.draft.name, NAME_MAX).unwrap_or_default(),
         pronouns: clean(&self.draft.pronouns, PRONOUNS_MAX).unwrap_or_default(),
         avatar: trimmed(&self.draft.avatar),
         banner: trimmed(&self.draft.banner),
         ..self.draft.clone()
      }
   }
}
