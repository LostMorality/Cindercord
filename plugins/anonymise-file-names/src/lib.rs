use std::{
   cell::{
      Cell,
      RefCell,
   },
   collections::VecDeque,
};

use exports::sunbird::plugin::discord_write_handler;
use sunbird::plugin::{
   commands::{
      Argument,
      Command,
      Outcome,
      Parameter,
      ParameterKind,
      Value as Given,
      declare,
   },
   discord::{
      Interceptor,
      Method,
      Request,
      Route,
   },
   discord_write::intercept_requests,
   entities::Body,
   host::{
      local_offset,
      now,
   },
   log::{
      Level,
      write,
   },
   settings::{
      self,
      Value as Setting,
   },
   json::Value as Json,
   surfaces::{
      Listener,
      call,
      listen,
   },
   types::Place,
};
use sunbird_sdk::{
   Api,
   ComposerKind,
   ComposerOp,
   Surface,
};

const ALPHABET: &[u8; 27] = b"0123456789bdfhjkmnpqrstvwxz";
const MAX_PART_LEN: usize = 64;
const SPOILER: &str = "SPOILER_";
const SPOILER_MESSAGES: &str = "spoilerMessages";
/// How many files' switches are remembered.
const SWITCHED_MAX: usize = 128;
/// How many names given to uploads are remembered until their message goes out.
const GIVEN_MAX: usize = 128;

#[derive(Clone, Copy, sunbird_sdk::Tag)]
enum Hook {
   Upload,
   Message,
   Edit,
   /// A press of the button on a file waiting to be sent.
   Card,
}

#[derive(Clone, Copy, sunbird_sdk::Choice)]
enum MethodKind {
   #[choice(value = "random", label = "Random Characters")]
   Random,
   #[choice(value = "consistent", label = "Consistent")]
   Consistent,
   #[choice(value = "timestamp", label = "Timestamp")]
   Timestamp,
   #[choice(value = "date", label = "Date")]
   Date,
}

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "anonymiseByDefault",
      title = "Anonymise By Default",
      description = "Whether to anonymise file names by default",
      default = true
   )]
   by_default:        bool,
   #[setting(
      key = "spoilerMessages",
      title = "Spoiler Messages",
      description = "Spoiler messages",
      default = false
   )]
   spoiler:           bool,
   #[setting(
      key = "method",
      title = "Method",
      description = "Anonymising method",
      default = MethodKind::Random
   )]
   method:            MethodKind,
   #[setting(
      key = "randomisedLength",
      title = "Randomised Length",
      description = "Random characters length",
      default = 7.0
   )]
   randomised_length: f64,
   #[setting(
      key = "consistent",
      title = "Consistent",
      description = "Consistent filename",
      default = "image"
   )]
   consistent:        String,
   #[setting(
      key = "dateFormat",
      title = "Date Format",
      description = "Date format (YYYY, MM, DD, HH, mm, ss, SSS are supported)",
      default = "YYYY-MM-DD_HH-mm-ss-SSS"
   )]
   date_format:       String,
}

thread_local! {
   static SEED: Cell<u64> = const { Cell::new(0) };
   static LAST_TIMESTAMP: Cell<u64> = const { Cell::new(0) };
   static HOOKS: RefCell<Vec<Interceptor>> = const { RefCell::new(Vec::new()) };
   static COMMAND: RefCell<Option<Command>> = const { RefCell::new(None) };
   static CARDS: RefCell<Option<Listener>> = const { RefCell::new(None) };
   /// Files switched by hand, by upload, and whether they are anonymised.
   static SWITCHED: RefCell<VecDeque<(u64, bool)>> = const { RefCell::new(VecDeque::new()) };
   static GIVEN: RefCell<VecDeque<String>> = const { RefCell::new(VecDeque::new()) };
}

struct Rng {
   state: u64,
}

impl Rng {
   fn new() -> Self {
      let state = SEED.with(|seed| {
         let existing = seed.get();
         if existing != 0 {
            return existing;
         }
         // Mix the initial clock value with SplitMix64 so the first output is
         // well-distributed.
         let mut z = now().wrapping_add(0x9E37_79B9_7F4A_7C15);
         z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
         z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
         let mixed = (z ^ (z >> 31)) | 1;
         seed.set(mixed);
         mixed
      });
      Self { state }
   }

   fn next(&mut self) -> u64 {
      let mut x = self.state;
      x ^= x << 13;
      x ^= x >> 7;
      x ^= x << 17;
      self.state = x;
      SEED.with(|seed| seed.set(x));
      x
   }
}

fn next_timestamp() -> u64 {
   LAST_TIMESTAMP.with(|last| {
      let next = now().max(last.get().saturating_add(1));
      last.set(next);
      next
   })
}

const fn random_length(raw: f64) -> usize {
   if !raw.is_finite() {
      return 7;
   }
   #[expect(
      clippy::cast_possible_truncation,
      clippy::cast_sign_loss,
      reason = "clamped to 1..=32 first"
   )]
   let len = raw.round().clamp(1.0, 32.0) as usize;
   len
}

fn random_chars(len: usize, rng: &mut Rng) -> String {
   let mut out = String::with_capacity(len);
   for _ in 0..len {
      let idx = usize::try_from(rng.next() % 27).unwrap_or(0);
      out.push(ALPHABET[idx] as char);
   }
   out
}

// Discord keeps ASCII alphanumerics, `-` and `_` verbatim in cloud upload keys.
fn sanitize_part(raw: &str) -> String {
   raw.chars()
      .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_'))
      .take(MAX_PART_LEN)
      .collect()
}

/// The `.ext` or `.tar.ext` ending of `filename`, at most 16 alphanumerics.
fn extension(filename: &str) -> Option<&str> {
   let dot = filename.rfind('.')?;
   let tail = &filename[dot + 1..];
   if tail.is_empty() || tail.len() > 16 || !tail.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
      return None;
   }
   let start = if dot >= 4 && filename.as_bytes()[dot - 4..dot].eq_ignore_ascii_case(b".tar") {
      dot - 4
   } else {
      dot
   };
   Some(&filename[start..])
}

/// The local time `at` milliseconds since 1970 in `format`.
fn date(format: &str, at: u64) -> String {
   let local = i64::try_from(at)
      .unwrap_or_default()
      .saturating_add(i64::from(local_offset(at).unwrap_or_default()) * 1000);
   let (days, of_day) = (local.div_euclid(86_400_000), local.rem_euclid(86_400_000));
   // Days to a civil date, after Howard Hinnant's `civil_from_days`.
   let days = days + 719_468;
   let (era, day_of_era) = (days.div_euclid(146_097), days.rem_euclid(146_097));
   let year_of_era =
      (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
   let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
   let shifted = (5 * day_of_year + 2) / 153;
   let day = day_of_year - (153 * shifted + 2) / 5 + 1;
   let month = if shifted < 10 {
      shifted + 3
   } else {
      shifted - 9
   };
   let year = year_of_era + era * 400 + i64::from(month <= 2);
   format
      .replace("YYYY", &year.to_string())
      .replace("MM", &format!("{month:02}"))
      .replace("DD", &format!("{day:02}"))
      .replace("HH", &format!("{:02}", of_day / 3_600_000))
      .replace("mm", &format!("{:02}", of_day / 60_000 % 60))
      .replace("ss", &format!("{:02}", of_day / 1000 % 60))
      .replace("SSS", &format!("{:03}", of_day % 1000))
}

fn anonymise(filename: &str, options: &Options, rng: &mut Rng) -> String {
   let suffix = extension(filename)
      .filter(|suffix| !filename.starts_with(suffix))
      .unwrap_or("");
   // A file marked as a spoiler by hand keeps its mark.
   let prefix = if options.spoiler || filename.starts_with(SPOILER) {
      SPOILER
   } else {
      ""
   };
   match options.method {
      MethodKind::Random => {
         let len = random_length(options.randomised_length);
         let random = random_chars(len, rng);
         format!("{prefix}{random}{suffix}")
      },
      MethodKind::Consistent => {
         let consistent = sanitize_part(&options.consistent);
         let base = if consistent.is_empty() {
            "image"
         } else {
            consistent.as_str()
         };
         format!("{prefix}{base}{suffix}")
      },
      MethodKind::Timestamp => format!("{prefix}{}{suffix}", next_timestamp()),
      MethodKind::Date => {
         let date = sanitize_part(&date(&options.date_format, now()));
         if date.is_empty() {
            format!("{prefix}{}{suffix}", next_timestamp())
         } else {
            format!("{prefix}{date}{suffix}")
         }
      },
   }
}

fn switched(upload: u64) -> Option<bool> {
   SWITCHED.with_borrow(|switched| {
      switched
         .iter()
         .find(|(held, _)| *held == upload)
         .map(|(_, on)| *on)
   })
}

/// Shows the button of each file as it stands.
fn draw_cards(by_default: bool) {
   if CARDS.with_borrow(Option::is_none) {
      return;
   }
   let look = |on: bool| {
      if on {
         r#""label":"Using anonymous file name","icon":"EyeSlash""#
      } else {
         r#""label":"Using normal file name","icon":"Eye""#
      }
   };
   let files = SWITCHED.with_borrow(|switched| {
      switched
         .iter()
         .map(|(upload, on)| format!(r#""{upload}":{{{}}}"#, look(*on)))
         .collect::<Vec<_>>()
         .join(",")
   });
   let button = format!(r#"{{"id":"anonymise",{},"uploads":{{{files}}}}}"#, look(by_default));
   if let Err(err) = call(
      Surface::Composer.name(),
      ComposerOp::SetUploadButton.name(),
      &button,
   ) {
      write(Level::Warn, &format!("no button on files: {}", err.name()));
   }
}

/// What the buttons say of the files a request names, by the uploads' ids where
/// it has them, else by their place among those waiting. `None` for one whose
/// button was left alone.
fn wanted(ids: &[Option<u64>]) -> Vec<Option<bool>> {
   let cards = call(Surface::Composer.name(), ComposerOp::Uploads.name(), "{}")
      .ok()
      .and_then(|cards| Json::parse(&cards))
      .map(|cards| {
         cards
            .items()
            .iter()
            .filter_map(|card| card.get("upload")?.unsigned())
            .collect::<Vec<_>>()
      })
      .unwrap_or_default();
   if ids
      .iter()
      .all(|id| id.is_some_and(|id| cards.contains(&id)))
   {
      return ids.iter().map(|id| switched((*id)?)).collect();
   }
   if ids.len() == cards.len() {
      return cards.into_iter().map(switched).collect();
   }
   vec![None; ids.len()]
}

fn anonymise_attachments(body: &Body, options: &Options, rng: &mut Rng) {
   let uploads = body.uploads();
   let ids = uploads.iter().map(|upload| upload.id()).collect::<Vec<_>>();
   for (attachment, on) in uploads.into_iter().zip(wanted(&ids)) {
      if !on.unwrap_or(options.by_default) {
         continue;
      }
      let Some(filename) = attachment.filename() else {
         continue;
      };
      if filename.is_empty() {
         continue;
      }
      let new = anonymise(&filename, options, rng);
      if attachment.set_filename(&new).is_ok() {
         GIVEN.with_borrow_mut(|given| {
            if given.len() >= GIVEN_MAX {
               given.pop_front();
            }
            given.push_back(new);
         });
      }
   }
}

/// Whether `name` was given to an upload, whose message must not tell the old
/// one even when the default was switched off since.
fn given(name: &str) -> bool {
   GIVEN.with_borrow(|given| given.iter().any(|known| known == name))
}

fn rename_message_attachments(body: &Body, options: &Options) {
   for message in body.messages() {
      let attachments = message.attachments();
      let ids = attachments.iter().map(|file| file.id()).collect::<Vec<_>>();
      for (attachment, on) in attachments.into_iter().zip(wanted(&ids)) {
         let Some(uploaded) = attachment.uploaded_filename() else {
            continue;
         };
         let Some(filename) = attachment.filename() else {
            continue;
         };
         let Some(name) = uploaded
            .rsplit('/')
            .next()
            .filter(|name| !name.is_empty())
         else {
            continue;
         };
         let given = given(name);
         if on == Some(false) || !on.unwrap_or(options.by_default || given) {
            continue;
         }
         // Switched on once the file was up under its own name.
         let own;
         let name = if on == Some(true) && !given {
            own = anonymise(&filename, options, &mut Rng::new());
            own.as_str()
         } else {
            name
         };
         let name = if filename.starts_with(SPOILER) && !name.starts_with(SPOILER) {
            format!("{SPOILER}{name}")
         } else {
            name.to_owned()
         };
         if filename == name && attachment.title().is_none() {
            continue;
         }
         if attachment.set_filename(&name).is_ok() {
            let _ = attachment.clear_title();
         }
      }
   }
}

fn add_command() {
   let value = Parameter {
      name:        "value".to_owned(),
      description: "Toggle your Spoiler (default is toggle)".to_owned(),
      kind:        ParameterKind::Boolean,
      required:    false,
   };
   match declare(0, "spoiler", "Toggle your spoiler", None, &[value]) {
      Ok(command) => COMMAND.set(Some(command)),
      Err(err) => write(Level::Warn, &format!("no /spoiler: {err:?}")),
   }
}

struct AnonymiseFileNames;

#[sunbird_sdk::plugin(
   tags: Hook,
   settings: Options,
   grants: [discord_write, surfaces],
   description: "Anonymise uploaded file names",
   version: "1.3.0",
   author: "sh-ayu, amaanq, RedBoardDev",
)]
impl Plugin for AnonymiseFileNames {
   async fn init() -> Result<(), String> {
      let upload = intercept_requests(Hook::Upload.into(), &Route {
         method:   Some(Method::Post),
         endpoint: Api::Attachments.into(),
      });
      let message = intercept_requests(Hook::Message.into(), &Route {
         method:   Some(Method::Post),
         endpoint: Api::Messages.into(),
      });
      let edit = intercept_requests(Hook::Edit.into(), &Route {
         method:   Some(Method::Patch),
         endpoint: Api::Message.into(),
      });
      HOOKS.set(vec![upload, message, edit]);
      add_command();
      // Clients before loader 2026.12.25.1200 have no buttons on files.
      CARDS.set(
         listen(
            Hook::Card.into(),
            Surface::Composer.name(),
            ComposerKind::UploadButton.name(),
            "null",
         )
         .ok(),
      );
      draw_cards(Options::load().by_default);
      Ok(())
   }

   async fn setting_changed(key: OptionsKey, options: Options) {
      if matches!(key, OptionsKey::ByDefault) {
         draw_cards(options.by_default);
      }
   }

   async fn surface_event(_tag: Hook, _area: String, _kind: String, payload: String) {
      let upload = Json::parse(&payload).and_then(|pressed| pressed.get("upload")?.unsigned());
      let Some(upload) = upload else {
         return;
      };
      let by_default = Options::load().by_default;
      let on = !switched(upload).unwrap_or(by_default);
      SWITCHED.with_borrow_mut(|switched| {
         switched.retain(|(held, _)| *held != upload);
         if switched.len() >= SWITCHED_MAX {
            switched.pop_front();
         }
         switched.push_back((upload, on));
      });
      draw_cards(by_default);
   }

   async fn command_with(_tag: Hook, arguments: Vec<Argument>, _place: Place) -> Outcome {
      let picked = arguments.into_iter().find_map(|argument| {
         match argument.value {
            Given::Boolean(on) => Some(on),
            _ => None,
         }
      });
      let on = picked.unwrap_or_else(|| !Options::load().spoiler);
      settings::set(SPOILER_MESSAGES, &Setting::Switch(on));
      Outcome::Reply(
         if on {
            "Spoiler enabled!"
         } else {
            "Spoiler disabled!"
         }
         .to_owned(),
      )
   }

   fn discord_request(
      tag: Hook,
      _request: Request,
      body: &Body,
   ) -> discord_write_handler::RequestVerdict {
      match tag {
         Hook::Upload => {
            let options = Options::load();
            let mut rng = Rng::new();
            anonymise_attachments(body, &options, &mut rng);
         },
         Hook::Message | Hook::Edit => {
            rename_message_attachments(body, &Options::load());
         },
         Hook::Card => {},
      }
      discord_write_handler::RequestVerdict::Keep
   }
}
