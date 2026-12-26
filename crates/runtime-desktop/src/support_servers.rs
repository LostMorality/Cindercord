//! Asks not to report Cindercord's bugs in the servers of the clients it grew
//! out of, the first time one of them opens in a run. Equicord does the same
//! in Vencord's support channel.

use std::{
   collections::BTreeSet,
   io::ErrorKind,
   path::Path,
   sync::{
      OnceLock,
      atomic::{
         AtomicBool,
         Ordering,
      },
      mpsc,
   },
   time::Duration,
};

use crate::modal::{
   self,
   ChoiceOption,
   ModalSection,
};

struct Server {
   id:       u64,
   /// Its support channels, for one only previewed: Discord doesn't cache
   /// which server those belong to.
   channels: &'static [u64],
   name:     &'static str,
   body:     &'static str,
}

const SERVERS: [Server; 3] = [
   Server {
      id:   1_015_060_230_222_131_221,
      channels: &[
         1_026_515_880_080_842_772,
         1_257_025_907_625_951_423,
         1_345_457_031_426_871_417,
      ],
      name: "Vencord",
      body: "You are using Cindercord, not Vencord. Please don't report Cindercord bugs or ask \
             for Cindercord help here, Vencord's team can't fix them. Message nolifepops on \
             Discord instead.",
   },
   Server {
      id:   1_173_279_886_065_029_291,
      channels: &[1_297_590_739_911_573_585, 1_466_558_228_379_992_266],
      name: "Equicord",
      body: "You are using Cindercord, not Equicord. Please don't report Cindercord bugs or ask \
             for Cindercord help here, even about a plugin that came from Equicord. Message \
             nolifepops on Discord instead.",
   },
   Server {
      id:   1_576_765_011_760_648_242,
      channels: &[],
      name: "Sunbird",
      body: "Cindercord is built on Sunbird, but it isn't Sunbird. Please don't report Cindercord \
             bugs or ask for Cindercord help here, unless plain Sunbird has the same problem. \
             Message nolifepops on Discord instead.",
   },
];

/// In Cindercord's home, the servers whose warning was turned off, one id a
/// line.
const DISMISSED: &str = "support-servers.dismissed";

/// How long a look waits after a draw. Discord writes down which channel is
/// open a moment after it shows it, and a busy window needs no more looks.
const SETTLE: Duration = Duration::from_millis(1_200);

/// How long the warning waits for an answer.
const PATIENCE: Duration = Duration::from_secs(600);

/// Every server was warned about, or never will be.
static DONE: AtomicBool = AtomicBool::new(false);

/// The main window drew, as it does whenever another server opens.
pub fn drawn() {
   static WORKER: OnceLock<mpsc::SyncSender<()>> = OnceLock::new();
   if DONE.load(Ordering::Acquire) {
      return;
   }
   let worker = WORKER.get_or_init(|| {
      let (tx, rx) = mpsc::sync_channel::<()>(1);
      if let Err(err) = std::thread::Builder::new()
         .name("cindercord-support".to_owned())
         .spawn(move || follow(&rx))
      {
         log::warn!("support servers: {err}");
         DONE.store(true, Ordering::Release);
      }
      tx
   });
   let _ = worker.try_send(());
}

fn follow(draws: &mpsc::Receiver<()>) {
   let Some(state) = phoenix_runtime::state() else {
      log::warn!("support servers: no home to keep them in, so nothing warns");
      DONE.store(true, Ordering::Release);
      return;
   };
   let file = state.home.join(DISMISSED);
   let mut told = dismissed(&file).unwrap_or_default();
   while SERVERS.iter().any(|server| !told.contains(&server.id)) && draws.recv().is_ok() {
      std::thread::sleep(SETTLE);
      let Some(server) = due(&open(), &told) else {
         continue;
      };
      // Another dialog keeps its place; closing it draws again.
      let Some(never_again) = warn(server) else {
         continue;
      };
      told.insert(server.id);
      if never_again && !keep(&file, server.id) {
         phoenix_ui_desktop::toast("Couldn't save that. The warning is back after a restart.");
      }
   }
   DONE.store(true, Ordering::Release);
}

/// The open channel and its server.
#[derive(Default)]
struct Open {
   channel: Option<u64>,
   guild:   Option<u64>,
}

fn open() -> Open {
   phoenix_runtime::platform().map_or_else(Open::default, |platform| {
      let here = platform.here();
      Open {
         channel: here.channel.and_then(|id| id.parse().ok()),
         guild:   here.guild.and_then(|id| id.parse().ok()),
      }
   })
}

/// The server `open` is in when its warning still has to be shown.
fn due(open: &Open, told: &BTreeSet<u64>) -> Option<&'static Server> {
   SERVERS.iter().find(|server| {
      let here = open.guild == Some(server.id)
         || open
            .channel
            .is_some_and(|channel| server.channels.contains(&channel));
      here && !told.contains(&server.id)
   })
}

/// Shows `server`'s warning until it is answered: `true` when it should never
/// come back, `None` when another dialog was open.
fn warn(server: &Server) -> Option<bool> {
   let option = |label: &str| {
      ChoiceOption {
         label:  label.to_owned(),
         danger: false,
      }
   };
   let picked = modal::ask_when_idle(
      format!("{} Support Server Warning", server.name),
      Some(ModalSection::Text {
         title: None,
         text:  server.body.to_owned(),
      }),
      vec![option("Okay, continue"), option("Don't show again")],
      PATIENCE,
   );
   picked.map(|index| index == 1)
}

/// The servers in `file`, none when there is no such file, and `None` when it
/// can't be read.
fn dismissed(file: &Path) -> Option<BTreeSet<u64>> {
   match std::fs::read(file) {
      Ok(bytes) => {
         Some(
            String::from_utf8_lossy(&bytes)
               .lines()
               .filter_map(|line| line.trim().parse().ok())
               .collect(),
         )
      },
      Err(err) if err.kind() == ErrorKind::NotFound => Some(BTreeSet::new()),
      Err(err) => {
         log::warn!("support servers: {DISMISSED}: {err}");
         None
      },
   }
}

/// Turns the warning of server `id` off for good. `false` when that can't be
/// saved.
fn keep(file: &Path, id: u64) -> bool {
   let Some(mut ids) = dismissed(file) else {
      return false;
   };
   ids.insert(id);
   let text = ids
      .iter()
      .fold(String::new(), |text, id| text + &id.to_string() + "\n");
   match std::fs::write(file, text) {
      Ok(()) => true,
      Err(err) => {
         log::warn!("support servers: {DISMISSED}: {err}");
         false
      },
   }
}

#[cfg(test)]
mod tests {
   use std::collections::BTreeSet;

   use super::{
      Open,
      SERVERS,
      dismissed,
      due,
      keep,
   };

   #[test]
   fn only_the_other_clients_servers_are_warned_about_and_once() {
      let guild = |id| {
         Open {
            channel: Some(1),
            guild:   Some(id),
         }
      };
      let mut told = BTreeSet::new();
      assert!(due(&Open::default(), &told).is_none());
      assert!(due(&guild(1), &told).is_none());
      for server in &SERVERS {
         assert_eq!(
            due(&guild(server.id), &told).map(|found| found.name),
            Some(server.name)
         );
         told.insert(server.id);
         assert!(due(&guild(server.id), &told).is_none());
      }
   }

   #[test]
   fn a_previewed_server_is_known_by_its_support_channel() {
      let open = Open {
         channel: Some(1_026_515_880_080_842_772),
         guild:   None,
      };
      let mut told = BTreeSet::new();
      assert_eq!(due(&open, &told).map(|found| found.name), Some("Vencord"));
      told.insert(1_015_060_230_222_131_221);
      assert!(due(&open, &told).is_none());
   }

   #[test]
   fn a_warning_turned_off_stays_off_beside_the_others() {
      let file = std::env::temp_dir().join(format!("support-servers-{}", std::process::id()));
      assert_eq!(dismissed(&file), Some(BTreeSet::new()));
      assert!(keep(&file, 7));
      assert!(keep(&file, 5));
      assert!(keep(&file, 7));
      assert!(!keep(&std::env::temp_dir(), 7));
      let text = std::fs::read_to_string(&file).unwrap();
      assert_eq!(dismissed(&file), Some(BTreeSet::from([5, 7])));
      std::fs::write(&file, b"junk\n\xff\n9\n").unwrap();
      assert_eq!(dismissed(&file), Some(BTreeSet::from([9])));
      std::fs::remove_file(&file).unwrap();
      assert_eq!(text, "5\n7\n");
   }
}
