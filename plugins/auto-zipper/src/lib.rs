//! Equicord's AutoZipper: folders and files with the listed extensions turn
//! into a zip when they are dropped on or pasted into a chat.

use std::{
   cell::{
      Cell,
      RefCell,
   },
   collections::HashMap,
};

use sunbird::plugin::{
   dropped_files::{
      Batch,
      DropHook,
      OfferedFile,
      Origin,
      StagedFile,
      hook_drops,
   },
   host::{
      defer,
      local_offset,
      now,
   },
   log::{
      Level,
      write,
   },
};

mod zip;

use zip::Zip;

const CHUNK: u32 = 1 << 20;

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "extensions",
      title = "Extensions",
      description = "Comma-separated list of file extensions to auto-zip (e.g., .psd,.blend,.exe,.dmg)",
      default = ".psd,.blend,.exe,.dmg,.app,.apk,.iso"
   )]
   extensions: String,
}

#[derive(Clone, Copy, sunbird_sdk::Tag)]
enum Task {
   Zip,
}

thread_local! {
   static HOOK: RefCell<Option<DropHook>> = const { RefCell::new(None) };
   static BATCHES: RefCell<HashMap<u64, Batch>> = RefCell::default();
   static NEXT: Cell<u64> = const { Cell::new(0) };
}

/// The listed extensions, each with its dot.
fn listed(setting: &str) -> Vec<String> {
   setting
      .split(',')
      .map(|extension| extension.trim().to_lowercase())
      .filter(|extension| !extension.is_empty())
      .map(|extension| {
         if extension.starts_with('.') {
            extension
         } else {
            format!(".{extension}")
         }
      })
      .collect()
}

fn is_listed(name: &str, listed: &[String]) -> bool {
   name
      .rfind('.')
      .is_some_and(|dot| listed.contains(&name[dot..].to_lowercase()))
}

fn base_name(name: &str) -> &str {
   match name.rfind('.') {
      None | Some(0) => name,
      Some(dot) => &name[..dot],
   }
}

fn new_zip() -> Result<Zip, String> {
   let at = now();
   let seconds = i64::try_from(at / 1000).unwrap_or_default()
      + i64::from(local_offset(at).unwrap_or_default());
   zip::stamp(seconds)
      .map(Zip::new)
      .ok_or_else(|| "date not in range 1980-2099".to_owned())
}

/// Copies file `path` of offered file `index` into `zip` as `name`, and what
/// that makes into file `to`.
async fn add(
   batch: &Batch,
   (index, path): (u32, &str),
   name: &str,
   zip: &mut Zip,
   to: u32,
) -> Result<(), String> {
   zip.begin(name)?;
   let mut at = 0;
   loop {
      let chunk = batch.read(index, path.to_owned(), at, CHUNK).await?;
      if chunk.is_empty() {
         break;
      }
      at += chunk.len() as u64;
      zip.push(&chunk)?;
      let made = zip.take();
      if !made.is_empty() {
         batch.write(to, made).await?;
      }
   }
   zip.end()
}

async fn zip_file(batch: &Batch, index: u32, name: &str) -> Result<u32, String> {
   let mut zip = new_zip()?;
   let to = batch.create(format!("{}.zip", base_name(name))).await?;
   add(batch, (index, ""), name, &mut zip, to).await?;
   zip.finish()?;
   batch.write(to, zip.take()).await?;
   Ok(to)
}

async fn zip_folder(batch: &Batch, index: u32, name: &str) -> Result<u32, String> {
   let mut zip = new_zip()?;
   let files = batch.folder_files(index).await?;
   let to = batch.create(format!("{name}.zip")).await?;
   for file in files {
      add(batch, (index, &file.path), &file.path, &mut zip, to).await?;
   }
   zip.finish()?;
   batch.write(to, zip.take()).await?;
   Ok(to)
}

async fn process(batch: Batch) {
   let listed = listed(&Options::load().extensions);
   let dropped = batch.origin() == Origin::Drop;
   let mut staged = Vec::new();
   for (index, file) in (0_u32..).zip(batch.offered()) {
      let OfferedFile { name, folder, .. } = file;
      if folder && dropped {
         write(Level::Info, &format!("Zipping folder: {name}"));
         match zip_folder(&batch, index, &name).await {
            Ok(made) => staged.push(StagedFile::Created(made)),
            Err(err) => write(Level::Error, &format!("Failed to zip folder {name}: {err}")),
         }
         continue;
      }
      if folder || !is_listed(&name, &listed) {
         staged.push(StagedFile::Original(index));
         continue;
      }
      write(Level::Info, &format!("Auto-zipping file: {name}"));
      staged.push(match zip_file(&batch, index, &name).await {
         Ok(made) => StagedFile::Created(made),
         Err(err) => {
            write(Level::Error, &format!("Failed to zip file {name}: {err}"));
            StagedFile::Original(index)
         },
      });
   }
   if let Err(err) = batch.stage(&staged) {
      write(Level::Error, &format!("adding the files to the message: {err}"));
   }
}

struct AutoZipper;

#[sunbird_sdk::plugin(
   platform: "desktop",
   settings: Options,
   grants: [dropped_files],
   tags: Task,
   description: "Automatically zips specified file types and folders before uploading to Discord",
   version: "1.0.0",
   min_sunbird: "2026.12.24.1700",
   author: "SSnowly",
)]
impl Plugin for AutoZipper {
   async fn init() -> Result<(), String> {
      let hook =
         hook_drops().map_err(|err| format!("no dropped files here: {}", err.name()))?;
      HOOK.set(Some(hook));
      Ok(())
   }

   fn files_dropped(files: Batch) -> bool {
      let listed = listed(&Options::load().extensions);
      let dropped = files.origin() == Origin::Drop;
      let ours = files.offered().iter().any(|file| {
         if file.folder {
            dropped
         } else {
            is_listed(&file.name, &listed)
         }
      });
      if ours {
         let id = NEXT.replace(NEXT.get() + 1);
         BATCHES.with_borrow_mut(|batches| batches.insert(id, files));
         defer(Task::Zip.into(), id);
      }
      ours
   }

   async fn deferred(_tag: Task, id: u64) {
      if let Some(batch) = BATCHES.with_borrow_mut(|batches| batches.remove(&id)) {
         process(batch).await;
      }
   }
}
