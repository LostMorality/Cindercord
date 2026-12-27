//! Port of Equicord's GuildPickerDumper by Cortex, Samwich, synthxcx and
//! thororen.
//! https://github.com/Equicord/Equicord/tree/main/src/equicordplugins/guildPickerDumper

mod zip;

use std::{
   cell::RefCell,
   future::{
      Future,
      poll_fn,
   },
   pin::Pin,
   task::Poll,
};

use sunbird::plugin::{
   discord::get,
   files::{
      save,
      save_as,
   },
   host::{
      local_offset,
      now,
   },
   http::{
      Method,
      Request,
      Response,
      fetch,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   stores::{
      Cell,
      sql,
   },
   ui::{
      Action,
      Choice,
      MenuAction,
      MenuSide,
      MenuTarget,
      add_menu_action,
   },
};
use sunbird_sdk::MenuRow;

const MEDIA: &str = "https://media.discordapp.net";
/// Downloads running at once.
const AT_ONCE: usize = 8;
/// What the host saves into Downloads by itself. A larger archive asks where
/// to go.
const MAX_SAVE: usize = 100 << 20;
const CHUNK: usize = 1 << 20;
/// The first day a ZIP can name.
const EARLIEST: u32 = 1 << 21 | 1 << 16;
const APNG: u64 = 2;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Asset {
   Emojis,
   Stickers,
}

impl Asset {
   const fn name(self) -> &'static str {
      match self {
         Self::Emojis => "emojis",
         Self::Stickers => "stickers",
      }
   }

   const fn table(self) -> &'static str {
      match self {
         Self::Emojis => "guild_emojis",
         Self::Stickers => "guild_stickers",
      }
   }

   const fn label(self) -> &'static str {
      match self {
         Self::Emojis => "Download Emojis",
         Self::Stickers => "Download Stickers",
      }
   }
}

thread_local! {
   static ACTIONS: RefCell<Vec<Action>> = const { RefCell::new(Vec::new()) };
}

struct Item {
   id:   u64,
   name: String,
   /// The file's extension, and the one its address has.
   ext:  &'static str,
   from: &'static str,
   apng: bool,
}

impl Item {
   fn read(asset: Asset, value: &Value) -> Option<Self> {
      let id = value.get("id")?.unsigned()?;
      let name = value
         .get("name")
         .and_then(|name| name.text())
         .unwrap_or_default()
         .replace(['<', '>', ':', '"', '/', '\\', '|', '?', '*'], "_");
      let (ext, from, apng) = match asset {
         Asset::Emojis => {
            let animated = value
               .get("animated")
               .and_then(|animated| animated.boolean());
            let ext = if animated == Some(true) { "gif" } else { "png" };
            (ext, ext, false)
         },
         Asset::Stickers => {
            match value.get("format_type")?.unsigned()? {
               1 => ("png", "png", false),
               APNG => ("apng", "png", true),
               3 => ("json", "json", false),
               4 => ("gif", "gif", false),
               _ => return None,
            }
         },
      };
      Some(Self {
         id,
         name,
         ext,
         from,
         apng,
      })
   }

   fn url(&self, asset: Asset, ext: &str) -> String {
      let size = match asset {
         Asset::Emojis => "size=512&quality=lossless",
         Asset::Stickers => "size=4096&lossless=true",
      };
      format!("{MEDIA}/{}/{}.{ext}?{size}", asset.name(), self.id)
   }

   /// The file's name and bytes, none when the site has no such file for it.
   async fn download(self, asset: Asset) -> Result<Option<(String, Vec<u8>)>, String> {
      let mut ext = self.ext;
      let mut response = ask(self.url(asset, self.from)).await?;
      if self.apng && !is_file(&response) {
         let gif = ask(self.url(asset, "gif")).await?;
         if is_file(&gif) {
            response = gif;
            ext = "gif";
         }
      }
      // An error page would sit in the archive as a broken picture.
      if !(200..300).contains(&response.status) {
         write(
            Level::Warn,
            &format!(
               "left out {} of the {}: HTTP {}",
               self.id,
               asset.name(),
               response.status
            ),
         );
         return Ok(None);
      }
      Ok(Some((
         format!("{}_{}.{ext}", self.name, self.id),
         response.body,
      )))
   }
}

fn is_file(response: &Response) -> bool {
   let text = response
      .headers
      .iter()
      .any(|(name, value)| name.eq_ignore_ascii_case("content-type") && value.contains("text"));
   (200..300).contains(&response.status) && !text
}

async fn ask(url: String) -> Result<Response, String> {
   fetch(Request {
      method: Method::Get,
      url,
      headers: Vec::new(),
      body: None,
   })
   .await
   .map_err(Into::into)
}

type Download = Pin<Box<dyn Future<Output = Result<Option<(String, Vec<u8>)>, String>>>>;

/// Every file the site has in order, or the first download that failed.
async fn download_all(asset: Asset, items: Vec<Item>) -> Result<Vec<(String, Vec<u8>)>, String> {
   let mut files = items.iter().map(|_| None).collect::<Vec<_>>();
   let mut waiting = items.into_iter().enumerate();
   let mut running = Vec::<(usize, Download)>::with_capacity(AT_ONCE);
   poll_fn(|cx| {
      loop {
         while running.len() < AT_ONCE
            && let Some((at, item)) = waiting.next()
         {
            running.push((at, Box::pin(item.download(asset))));
         }
         if running.is_empty() {
            return Poll::Ready(Ok(()));
         }
         let before = running.len();
         let mut failed = None;
         running.retain_mut(|(at, download)| {
            match download.as_mut().poll(cx) {
               Poll::Ready(Ok(file)) => {
                  files[*at] = file;
                  false
               },
               Poll::Ready(Err(err)) => {
                  failed = Some(err);
                  false
               },
               Poll::Pending => true,
            }
         });
         if let Some(err) = failed {
            return Poll::Ready(Err(err));
         }
         if running.len() == before {
            return Poll::Pending;
         }
      }
   })
   .await?;
   Ok(files.into_iter().flatten().collect())
}

/// What the client keeps of a server.
async fn kept(guild: u64) -> Option<Value> {
   let found = sql(
      "SELECT CAST(v AS TEXT) FROM guilds WHERE k = ? LIMIT 1".to_owned(),
      vec![format!("{guild:020}")],
   )
   .await
   .ok()?;
   match found.rows.first()?.first()? {
      Cell::Text(text) => Value::parse(text),
      _ => None,
   }
}

/// The server's emojis or stickers as the client keeps them, in a table of
/// their own. Discord is asked only for a list the client doesn't keep.
async fn list(asset: Asset, guild: u64, kept: Option<&Value>) -> Option<Vec<Value>> {
   let found = sql(
      format!(
         "SELECT CAST(v AS TEXT) FROM {} WHERE k = ? LIMIT 1",
         asset.table()
      ),
      vec![format!("{guild:020}")],
   )
   .await;
   if let Ok(found) = found
      && let Some(Cell::Text(text)) = found.rows.first().and_then(|row| row.first())
      && let Some(known) = Value::parse(text)
   {
      return Some(known.items());
   }
   // Older builds keep both in the server's own row, where newer ones leave the
   // list empty.
   if let Some(known) = kept
      .and_then(|kept| kept.get(asset.name()))
      .map(|list| list.items())
      && !known.is_empty()
   {
      return Some(known);
   }
   let response = get(format!("/guilds/{guild}/{}", asset.name()))
      .await
      .ok()?;
   if response.status != 200 {
      return None;
   }
   Some(Value::parse(&response.body)?.items())
}

fn stamp() -> u32 {
   let at = now();
   i64::try_from(at / 1000)
      .ok()
      .and_then(|seconds| zip::stamp(seconds + i64::from(local_offset(at).unwrap_or(0))))
      .unwrap_or(EARLIEST)
}

async fn save_archive(name: String, archive: Vec<u8>) -> Result<(), String> {
   if archive.len() <= MAX_SAVE {
      return save(name, archive).await.map(drop);
   }
   let Some(file) = save_as(name).await.map_err(|err| err.name().to_owned())? else {
      return Ok(());
   };
   for chunk in archive.chunks(CHUNK) {
      file
         .write(chunk.to_vec())
         .await
         .map_err(|err| err.name().to_owned())?;
   }
   Ok(())
}

async fn dump(asset: Asset, guild: u64) -> Result<(), String> {
   let kept = kept(guild).await;
   let Some(found) = list(asset, guild, kept.as_ref()).await else {
      write(Level::Info, "Server not found!");
      return Ok(());
   };
   let name = kept
      .as_ref()
      .and_then(|kept| {
         kept
            .get("properties")
            .and_then(|properties| properties.get("name"))
            .or_else(|| kept.get("name"))
      })
      .and_then(|name| name.text())
      .unwrap_or_else(|| guild.to_string());
   let items = found
      .iter()
      .filter_map(|value| Item::read(asset, value))
      .collect::<Vec<_>>();
   let asked = items.len();
   let files = download_all(asset, items).await?;
   if files.is_empty() && asked > 0 {
      return Err("the site has none of the files".to_owned());
   }
   let archive = zip::pack(files, stamp()).ok_or("the files don't fit an archive")?;
   save_archive(format!("{name}-{}.zip", asset.name()), archive).await
}

struct GuildPickerDumper;

#[sunbird_sdk::plugin(
   platform: "desktop",
   tags: Asset,
   grants: [gateway, discord_read, http, files],
   description: "Context menu to dump and download a server's emojis and stickers.",
   version: "1.0.1",
   author: "Cortex, Samwich, synthxcx, thororen",
   min_sunbird: "2026.12.24.0100",
)]
impl Plugin for GuildPickerDumper {
   async fn init() -> Result<(), String> {
      let mut actions = Vec::new();
      for asset in [Asset::Emojis, Asset::Stickers] {
         let action = add_menu_action(asset.into(), MenuTarget::Guild, &MenuAction {
            row:         Choice {
               label:  asset.label().to_owned(),
               icon:   None,
               danger: false,
            },
            priority:    0,
            conditional: false,
            children:    Vec::new(),
         })
         .map_err(|err| format!("no menu row on servers: {}", err.name()))?;
         let _ = action.place(MenuSide::With, MenuRow::Privacy.name());
         actions.push(action);
      }
      ACTIONS.set(actions);
      Ok(())
   }

   async fn menu_action(asset: Asset, _child: Option<u32>, _target: MenuTarget, guild: u64) {
      if let Err(err) = dump(asset, guild).await {
         write(
            Level::Error,
            &format!("downloading {}: {err}", asset.name()),
         );
      }
   }
}
