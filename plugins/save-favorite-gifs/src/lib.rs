//! Port of Equicord's SaveFavoriteGIFs by thororen.
//! https://github.com/Equicord/Equicord/tree/main/src/equicordplugins/saveFavoriteGIFs

use std::{
   cell::{
      Cell,
      RefCell,
   },
   future::{
      Future,
      poll_fn,
   },
   task::Poll,
};

use exports::sunbird::plugin::commands_handler::Outcome;
use sunbird::plugin::{
   commands::{
      Command,
      register,
   },
   discord::favorite_gifs,
   files::{
      FileError,
      save,
      save_as,
   },
   host::{
      defer,
      now,
   },
   http::{
      FetchError,
      Method,
      Request,
      fetch,
   },
   log::{
      Level,
      write,
   },
   settings::{
      Kind,
      Spec,
      SwitchSpec,
      define,
   },
   types::Place,
   ui::notify,
};

const TITLE: &str = "Save Favorite GIFs";
/// The settings button that stands in for the toolbox's menu item.
const SAVE_KEY: &str = "save";
/// The host runs this many of a plugin's requests at once.
const CHECKS: usize = 8;

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   All,
   Working,
}

impl Hook {
   const fn command(self) -> &'static str {
      match self {
         Self::All => "savegifs",
         Self::Working => "saveworkinggifs",
      }
   }

   const fn description(self) -> &'static str {
      match self {
         Self::All => "Save all favorite GIF urls to a text file",
         Self::Working => {
            "Test all favorite GIFs and only save the ones that are still working"
         },
      }
   }
}

thread_local! {
   static COMMANDS: RefCell<Vec<Command>> = const { RefCell::new(Vec::new()) };
   /// The favorites each deferred run saves, by the id it was deferred with.
   static WAITING: RefCell<Vec<(u64, Vec<String>)>> = const { RefCell::new(Vec::new()) };
   static NEXT: Cell<u64> = const { Cell::new(1) };
}

fn say(body: &str) {
   notify(TITLE, Some(body), false);
}

/// The UTC date at `at` milliseconds since the Unix epoch, like `2026-01-31`.
fn date(at: u64) -> String {
   let days = at / 86_400_000 + 719_468;
   let era = days / 146_097;
   let day_of_era = days % 146_097;
   let year_of_era =
      (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
   let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
   let shifted = (5 * day_of_year + 2) / 153;
   let day = day_of_year - (153 * shifted + 2) / 5 + 1;
   let month = if shifted < 10 { shifted + 3 } else { shifted - 9 };
   let year = year_of_era + era * 400 + u64::from(month <= 2);
   format!("{year:04}-{month:02}-{day:02}")
}

async fn write_file(content: Vec<u8>, filename: &str) -> Result<(), String> {
   match save_as(filename.to_owned()).await {
      Ok(Some(file)) => {
         file
            .write(content)
            .await
            .map_err(|err| err.name().to_owned())
      },
      // Discord's own save dialog fails the save when it is cancelled.
      Ok(None) => Err("Save dialog was canceled by user".to_owned()),
      Err(FileError::NotOnThisPlatform) => save(filename.to_owned(), content).await.map(|_| ()),
      Err(err) => Err(err.name().to_owned()),
   }
}

async fn save_urls(urls: &[String], filename: &str) {
   match write_file(urls.join("\n").into_bytes(), filename).await {
      Ok(()) => say(&format!("Saved GIFs successfully as {filename}")),
      Err(err) => {
         write(Level::Error, &format!("saving {filename}: {err}"));
         say("Failed to save GIFs");
      },
   }
}

async fn save_all(urls: Vec<String>) {
   let filename = format!("favorite-gifs-{}.txt", date(now()));
   if urls.is_empty() {
      say("No favorite GIFs found..?");
      return;
   }
   save_urls(&urls, &filename).await;
}

async fn answers(url: &str) -> bool {
   for method in [Method::Head, Method::Get] {
      let response = fetch(Request {
         method,
         url: url.to_owned(),
         headers: Vec::new(),
         body: None,
      })
      .await;
      match response {
         Ok(response) => return (200..300).contains(&response.status),
         // Only a real picture is over the host's 64 MiB, never an error page.
         Err(FetchError::TooLarge) => return true,
         Err(_) => {},
      }
   }
   false
}

/// Whether each of `urls` still answers, in their order.
async fn check(urls: &[String]) -> Vec<bool> {
   let next = Cell::new(0);
   let working = RefCell::new(vec![false; urls.len()]);
   let worker = || {
      async {
         while let Some(url) = urls.get(next.get()) {
            let index = next.replace(next.get() + 1);
            if answers(url).await {
               working.borrow_mut()[index] = true;
            }
         }
      }
   };
   let mut workers = (0..CHECKS.min(urls.len()))
      .map(|_| Some(Box::pin(worker())))
      .collect::<Vec<_>>();
   poll_fn(|context| {
      for slot in &mut workers {
         if slot
            .as_mut()
            .is_some_and(|worker| worker.as_mut().poll(context).is_ready())
         {
            *slot = None;
         }
      }
      if workers.iter().all(Option::is_none) {
         Poll::Ready(())
      } else {
         Poll::Pending
      }
   })
   .await;
   drop(workers);
   working.into_inner()
}

async fn save_working(urls: Vec<String>) {
   if urls.is_empty() {
      say("No favorite GIFs found?");
      return;
   }
   let total = urls.len();
   say(&format!(
      "Testing {total} GIFs.. This may take a moment..."
   ));

   let working = check(&urls).await;
   let working = urls
      .into_iter()
      .zip(working)
      .filter_map(|(url, works)| works.then_some(url))
      .collect::<Vec<_>>();
   if working.is_empty() {
      say("None of your saved GIFs appear to be working.");
      return;
   }

   save_urls(&working, &format!("working-gifs-{}.txt", date(now()))).await;
   say(&format!(
      "Filtered {} possibly broken GIFs. Saved {} working GIFs.",
      total - working.len(),
      working.len()
   ));
}

async fn urls() -> Result<Vec<String>, String> {
   favorite_gifs()
      .await
      .map(|gifs| gifs.into_iter().map(|gif| gif.url).collect())
      .map_err(|err| err.name().to_owned())
}

struct SaveFavoriteGifs;

#[sunbird_sdk::plugin(
   grants: [discord_read, http, files],
   tags: Hook,
   description: "Export favorited GIF urls",
   version: "1.0.1",
   author: "thororen",
   min_sunbird: "2026.12.21.2048",
)]
impl Plugin for SaveFavoriteGifs {
   async fn init() -> Result<(), String> {
      define(&[
         Spec {
            key:         SAVE_KEY.to_owned(),
            title:       TITLE.to_owned(),
            description: None,
            kind:        Kind::Button(None),
         },
         Spec {
            // equicord-toolbox reads it.
            key:         "showToolboxButton".to_owned(),
            title:       "Show Toolbox Button".to_owned(),
            description: Some(
               "Show 'Save Favorite GIFs' button in Equicord Toolbox".to_owned(),
            ),
            kind:        Kind::Switch(SwitchSpec {
               default: true,
               holds:   None,
            }),
         },
      ]);
      let commands = [Hook::All, Hook::Working]
         .into_iter()
         .filter_map(|hook| {
            register(hook.into(), hook.command(), hook.description(), None)
               .inspect_err(|err| {
                  write(
                     Level::Warn,
                     &format!("/{} is unavailable ({})", hook.command(), err.name()),
                  );
               })
               .ok()
         })
         .collect();
      COMMANDS.set(commands);
      Ok(())
   }

   /// Reads the favorites and leaves the rest to [`Self::deferred`]: the
   /// client waits on a command, and a save dialog can stay open for minutes.
   async fn command(tag: Hook, _args: String, _place: Place) -> Outcome {
      match urls().await {
         Ok(urls) => {
            let id = NEXT.replace(NEXT.get() + 1);
            WAITING.with_borrow_mut(|waiting| waiting.push((id, urls)));
            defer(tag.into(), id);
            Outcome::None
         },
         Err(err) => {
            Outcome::Reply(format!(
               "An Error occurred while executing command \"{}\":\n```\n{err}\n```",
               tag.command()
            ))
         },
      }
   }

   async fn deferred(tag: Hook, id: u64) {
      let urls = WAITING.with_borrow_mut(|waiting| {
         let index = waiting.iter().position(|(waiting, _)| *waiting == id)?;
         Some(waiting.swap_remove(index).1)
      });
      match (tag, urls) {
         (Hook::All, Some(urls)) => save_all(urls).await,
         (Hook::Working, Some(urls)) => save_working(urls).await,
         (_, None) => {},
      }
   }

   async fn setting_pressed(key: String) {
      if key != SAVE_KEY {
         return;
      }
      match urls().await {
         Ok(urls) => save_all(urls).await,
         Err(err) => write(Level::Error, &format!("reading the favorite GIFs: {err}")),
      }
   }
}
