//! Disk history is independent of the bounded set of messages currently in
//! memory.

use sunbird::plugin::{
   database::{
      self,
      Statement,
      Value,
   },
   json,
};

use super::*;

const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS history (
   account TEXT NOT NULL, id TEXT NOT NULL, channel TEXT, at INTEGER NOT NULL,
   deleted INTEGER NOT NULL, entry TEXT NOT NULL, PRIMARY KEY(account,id)
) WITHOUT ROWID";

fn number(n: u64) -> Value {
   Value::Integer(i64::try_from(n).unwrap_or(i64::MAX))
}

// Fixed width so ranges sort by unsigned snowflake even above i64::MAX.
fn key(id: u64) -> Value {
   Value::Text(format!("{id:020}"))
}

fn statement(sql: &str, args: Vec<Value>) -> Statement {
   Statement {
      sql: sql.to_owned(),
      args,
   }
}

fn put(account: u64, id: u64, entry: &Entry, migrate: bool) -> Statement {
   let conflict = if migrate { "IGNORE" } else { "REPLACE" };
   statement(
      &format!(
         "INSERT OR {conflict} INTO history(account,id,channel,at,deleted,entry) \
          VALUES(?,?,?,?,?,?)"
      ),
      vec![
         key(account),
         key(id),
         entry.channel.map_or(Value::Null, key),
         number(last_at(entry)),
         Value::Integer(i64::from(entry.deleted_at.is_some())),
         Value::Text(entry.to_json()),
      ],
   )
}

fn legacy_keys() -> impl Iterator<Item = (String, u64)> {
   storage::keys().into_iter().filter_map(|name| {
      let account = name.strip_prefix(SAVED)?.parse().ok()?;
      Some((name, account))
   })
}

async fn migrate(name: &str, account: u64) -> Result<(), String> {
   let text = storage::get(name).ok_or("could not read saved history")?;
   let list = json::Value::parse(&text)
      .filter(|v| v.kind() == json::Kind::Array)
      .ok_or("invalid saved history")?;
   let mut writes = Vec::new();
   for row in list.items() {
      let id = row
         .get("id")
         .and_then(|v| v.unsigned())
         .ok_or("invalid saved message id")?;
      let changes = row
         .get("changes")
         .filter(|v| v.kind() == json::Kind::Array)
         .ok_or("invalid saved edits")?
         .items()
         .len();
      let attachments = row
         .get("attachments")
         .filter(|v| v.kind() == json::Kind::Array)
         .ok_or("invalid saved attachments")?
         .items()
         .len();
      let entry = Entry::from_json(row).ok_or("invalid saved message")?;
      if entry.changes.len() != changes
         || entry.attachments.len() != attachments
         || !has_history(&entry)
      {
         return Err("incomplete saved history".into());
      }
      writes.push(put(account, id, &entry, true));
   }
   // A restart between commit and the JSON writer finishing can repeat this
   // import.
   database::transaction(writes).await?;
   storage::delete(name);
   Ok(())
}

pub(super) async fn init(options: &Options) -> Result<(), String> {
   database::transaction(vec![
      statement(SCHEMA, vec![]),
      statement(
         "CREATE INDEX IF NOT EXISTS history_age ON history(at)",
         vec![],
      ),
      statement(
         "CREATE INDEX IF NOT EXISTS history_chat ON history(account,channel,deleted,id)",
         vec![],
      ),
      statement(pictures::SCHEMA, vec![]),
   ])
   .await?;
   ENABLED.set(options.keep_across_restarts);
   if options.clear_on_restart {
      database::execute("DELETE FROM history".into(), vec![]).await?;
      let old: Vec<(String, u64)> = legacy_keys().collect();
      for (name, _) in old {
         storage::delete(&name);
      }
   }
   if options.keep_across_restarts {
      for (name, account) in legacy_keys() {
         if let Err(err) = migrate(&name, account).await {
            write(
               Level::Warn,
               &format!("History import failed, original retained: {err}"),
            );
            toast("Some saved history could not be imported. The original was kept.");
         }
      }
      database::execute("DELETE FROM history WHERE at < ?".into(), vec![number(
         cutoff(options),
      )])
      .await?;
   } else {
      database::execute("DELETE FROM history".into(), vec![]).await?;
      for (name, _) in legacy_keys() {
         storage::delete(&name);
      }
   }
   if let Some(limited) = limited(options) {
      database::transaction(vec![limited]).await?;
   }
   database::execute(pictures::ORPHANS.into(), vec![]).await?;
   Ok(())
}

/// Deletes what is over the setting's number of saved messages, the oldest
/// first.
fn limited(options: &Options) -> Option<Statement> {
   let limit = options.message_limit;
   // The cast can't truncate a number SQLite's integers hold.
   let limit = (limit.is_finite() && limit >= 1.0).then(|| limit.min(1.0e15) as i64)?;
   Some(statement(
      "DELETE FROM history WHERE (account,id) IN (SELECT account,id FROM (SELECT \
       account,id,row_number() OVER (PARTITION BY account ORDER BY id DESC) AS place FROM \
       history) WHERE place > ?)",
      vec![Value::Integer(limit)],
   ))
}

/// What the cleanup setting takes off the logs: messages servers sent before
/// `before`, except in the channel `open`. Ids sort by when their message was
/// sent.
struct Aged {
   before: u64,
   open:   Option<u64>,
}

impl Aged {
   fn takes(&self, id: u64, entry: &Entry) -> bool {
      id < self.before && entry.guild.is_some() && entry.channel != self.open
   }
}

fn aged(options: &Options) -> Option<Aged> {
   let minutes = options.cleanup_minutes;
   // Discord is younger than that many minutes.
   let minutes = (minutes.is_finite() && minutes > 0.0).then(|| minutes.min(5.0e7))?;
   let since = now()
      .saturating_sub((minutes * 60_000.0) as u64)
      .saturating_sub(DISCORD_EPOCH);
   Some(Aged {
      before: since << 22,
      open:   current_place().channel.filter(|_| options.preserve_current),
   })
}

/// Cleans the logs by age. Never queued, since the channel it spares is the one
/// open right now.
async fn clean(options: &Options) -> Result<(), String> {
   let Some(aged) = aged(options) else {
      return Ok(());
   };
   let gone = STATE.with_borrow(|state| {
      CLEANED.with_borrow_mut(|cleaned| {
         cleaned.retain(|id| state.seen.contains_key(id));
         let known = cleaned.len();
         cleaned.extend(
            state
               .seen
               .iter()
               .filter(|(id, entry)| has_history(entry) && aged.takes(**id, entry))
               .map(|(&id, _)| id),
         );
         cleaned.len() > known
      })
   });
   logs::clean(gone, |id, entry| aged.takes(id, entry));
   if ENABLED.get() {
      let gone = database::execute(
         "DELETE FROM history WHERE id<? AND channel IS NOT ? AND json_extract(entry,'$.guild') \
          IS NOT NULL"
            .into(),
         vec![key(aged.before), aged.open.map_or(Value::Null, key)],
      )
      .await?;
      if gone > 0 {
         database::execute(pictures::ORPHANS.into(), vec![]).await?;
      }
   }
   Ok(())
}

/// Whether the cleanup took message `id` off the logs. Its marks in the chat
/// stay, like the original's.
pub(super) fn cleaned(id: u64) -> bool {
   CLEANED.with_borrow(|cleaned| cleaned.contains(&id))
}

/// Goes up whenever something is cleared, or another account is signed in.
pub(super) fn generation() -> u64 {
   PENDING.with_borrow(|pending| pending.generation)
}

/// Whether message `id` is in anybody's saved history.
pub(super) async fn holds(id: u64) -> Result<bool, String> {
   let query = "SELECT 1 FROM history WHERE id=? LIMIT 1".to_owned();
   let found = database::query(query, vec![key(id)]).await?;
   Ok(!found.rows.is_empty())
}

/// Whether anything is saved at all.
pub(super) fn on() -> bool {
   ENABLED.get()
}

#[derive(Default)]
struct Pending {
   // A read requested by several decorations only needs to run once.
   reads:      HashSet<u64>,
   dirty:      HashSet<u64>,
   commands:   Vec<Statement>,
   running:    bool,
   /// Set after a failure the user was told about, until something saves again.
   failed:     bool,
   generation: u64,
}

thread_local! {
   static ENABLED: Flag<bool> = const { Flag::new(false) };
   static PENDING: RefCell<Pending> = RefCell::new(Pending::default());
   /// Messages in memory the cleanup took off the logs, until they change.
   static CLEANED: RefCell<HashSet<u64>> = RefCell::new(HashSet::new());
}

fn queue(change: impl FnOnce(&mut Pending)) {
   PENDING.with_borrow_mut(|pending| {
      change(pending);
      if !pending.running {
         pending.running = true;
         defer(Hook::Persist.into(), 0);
      }
   });
}

pub(super) fn changed(id: u64) {
   CLEANED.with_borrow_mut(|cleaned| cleaned.remove(&id));
   if ENABLED.get() {
      queue(|pending| {
         pending.dirty.insert(id);
      });
   } else if Options::load().cleanup_minutes > 0.0 {
      queue(|_| {});
   }
}

pub(super) fn request(id: u64) {
   if ENABLED.get() && STATE.with_borrow(|s| s.account.is_some() && !s.checked.contains(&id)) {
      queue(|pending| {
         pending.reads.insert(id);
      });
   }
}

fn collect(pending: &mut Pending) {
   if pending.dirty.is_empty() {
      return;
   }
   let options = Options::load();
   let oldest = cutoff(&options);
   STATE.with_borrow(|state| {
      let Some(account) = state.account else { return };
      for id in pending.dirty.drain() {
         if let Some(entry) = state.seen.get(&id).filter(|entry| {
            has_history(entry)
               && last_at(entry) >= oldest
               && !excluded_entry(&options, entry, state.account)
         }) {
            pending.commands.push(put(account, id, entry, false));
         } else {
            pending.commands.push(statement(
               "DELETE FROM history WHERE account=? AND id=?",
               vec![key(account), key(id)],
            ));
         }
      }
   });
}

pub(super) fn switch_account() {
   PENDING.with_borrow_mut(|pending| {
      collect(pending);
      pending.reads.clear();
      pending.generation += 1;
   });
}

pub(super) fn clear() {
   queue(|pending| {
      pending.generation += 1;
      pending.dirty.clear();
      pending.reads.clear();
      pending.commands.clear();
      pending
         .commands
         .push(statement("DELETE FROM history", vec![]));
      pending.commands.push(statement("DELETE FROM pictures", vec![]));
   });
   for (name, _) in legacy_keys() {
      storage::delete(&name);
   }
}

pub(super) fn clear_chat(channel: u64) {
   if ENABLED.get()
      && let Some(account) = STATE.with_borrow(|s| s.account)
   {
      queue(|pending| {
         pending.generation += 1;
         collect(pending);
         pending.commands.push(statement(
            "DELETE FROM history WHERE account=? AND channel=?",
            vec![key(account), key(channel)],
         ));
         pending.commands.push(statement(pictures::ORPHANS, vec![]));
      });
   }
}

/// Deletes `ids`, whether or not they are in memory.
pub(super) fn clear_rows(ids: &[u64]) {
   STATE.with_borrow_mut(|state| state.checked.extend(ids));
   if ENABLED.get()
      && !ids.is_empty()
      && let Some(account) = STATE.with_borrow(|s| s.account)
   {
      queue(|pending| {
         // A read already under way would bring them back.
         pending.generation += 1;
         for id in ids {
            pending.dirty.remove(id);
            pending.commands.push(statement(
               "DELETE FROM history WHERE account=? AND id=?",
               vec![key(account), key(*id)],
            ));
         }
         pending.commands.push(statement(pictures::ORPHANS, vec![]));
      });
   }
}

/// How many rows [`logged`] asks for at once, within the host's limit on one result.
const PAGE: usize = 200;

/// All of the account's saved history, for the logs, which list more than is in memory.
pub(super) async fn logged() -> Vec<(u64, Entry)> {
   let mut all = Vec::new();
   if let Err(err) = read_all(&mut all).await {
      write(Level::Warn, &format!("reading the logs: {err}"));
      toast("Could not read all of the saved logs");
   }
   all
}

/// The messages the account has saved history of.
async fn known() -> Result<HashSet<u64>, String> {
   let mut all = Vec::new();
   read_all(&mut all).await?;
   Ok(all.into_iter().map(|(id, _)| id).collect())
}

/// Adds the account's saved history to `all`, which keeps what was read before
/// a failure.
async fn read_all(all: &mut Vec<(u64, Entry)>) -> Result<(), String> {
   let Some(account) = STATE.with_borrow(|s| s.account).filter(|_| ENABLED.get()) else {
      return Ok(());
   };
   let mut below = Value::Text("a".to_owned());
   loop {
      let found = database::query(
         format!(
            "SELECT id,entry FROM history WHERE account=? AND id<? ORDER BY id DESC LIMIT {PAGE}"
         ),
         vec![key(account), below],
      )
      .await?
      .rows;
      let count = found.len();
      let Some([Value::Text(last), _]) = found.last().map(Vec::as_slice) else {
         return Ok(());
      };
      below = Value::Text(last.clone());
      all.extend(found.iter().filter_map(|cells| match cells.as_slice() {
         [Value::Text(id), Value::Text(text)] => Some((id.parse().ok()?, Entry::parse(text)?)),
         _ => None,
      }));
      if count < PAGE {
         return Ok(());
      }
   }
}

/// Saves `found` beside what is here already, which stays as it is, and returns
/// how many were new.
pub(super) async fn add(found: Vec<(u64, Entry)>) -> Result<usize, String> {
   let options = Options::load();
   let oldest = cutoff(&options);
   let Some(account) = STATE.with_borrow(|s| s.account).filter(|_| ENABLED.get()) else {
      return Err("history is off".to_owned());
   };
   let started = generation();
   let mut known = known().await?;
   let fresh: Vec<(u64, Entry)> = found
      .into_iter()
      .filter(|(id, entry)| {
         last_at(entry) >= oldest
            && !excluded_entry(&options, entry, Some(account))
            && known.insert(*id)
      })
      .collect();
   for part in fresh.chunks(PAGE) {
      let writes = part
         .iter()
         .map(|(id, entry)| put(account, *id, entry, true))
         .collect();
      // The rest would come back after the user cleared the history, or be
      // saved while another account is signed in.
      if generation() != started || !ENABLED.get() {
         return Err("the history changed meanwhile".to_owned());
      }
      database::transaction(writes).await?;
      // One seen since startup has to be looked up again.
      STATE.with_borrow_mut(|state| {
         for (id, _) in part {
            state.checked.remove(id);
         }
      });
   }
   let mut added = fresh.len();
   if let Some(limited) = limited(&options) {
      database::transaction(vec![limited]).await?;
      let left = self::known().await?;
      added = fresh.iter().filter(|(id, _)| left.contains(id)).count();
   }
   Ok(added)
}

pub(super) fn enabled(on: bool) {
   ENABLED.set(on);
   logs::forget_saved();
   if on {
      queue(|pending| {
         STATE.with_borrow(|s| {
            pending.dirty.extend(
               s.seen
                  .iter()
                  .filter(|(_, e)| has_history(e))
                  .map(|(&id, _)| id),
            )
         });
      });
   } else {
      clear();
   }
}

pub(super) fn prune() {
   let options = Options::load();
   let oldest = cutoff(&options);
   let limited = limited(&options);
   let aged = aged(&options).is_some();
   if ENABLED.get() && (oldest > 0 || limited.is_some() || aged) {
      queue(|pending| {
         pending
            .commands
            .push(statement("DELETE FROM history WHERE at < ?", vec![number(
               oldest,
            )]));
         pending.commands.extend(limited);
         pending.commands.push(statement(pictures::ORPHANS, vec![]));
      });
   } else if aged {
      queue(|_| {});
   }
}

fn restore(id: u64, mut row: Entry, options: &Options) -> bool {
   if last_at(&row) < cutoff(options) || row.changes.iter().any(|c| c.at == 0) {
      return false;
   }
   let snapshot = row.message.as_deref().and_then(json::Value::parse);
   row.bot = row
      .bot
      .or_else(|| snapshot.as_ref()?.get("author")?.get("bot")?.boolean());
   row.message = row.message.filter(|_| {
      snapshot.is_some_and(|value| {
         value.get("id").and_then(|id| id.unsigned()) == Some(id)
            && value
               .get("timestamp")
               .and_then(|value| value.text())
               .is_some()
            && value
               .get("author")
               .and_then(|author| author.get("id"))
               .and_then(|id| id.unsigned())
               == row.author
            && row.author.is_some()
      })
   });
   STATE.with_borrow_mut(|state| {
      if state.checked.contains(&id) || excluded_entry(options, &row, state.account) {
         return false;
      }
      let entry = state.slot(id);
      if entry.message.is_some() {
         if entry.changes.is_empty() && entry.content != row.content && row.deleted_at.is_none() {
            row.changes.push(Change {
               text:    std::mem::take(&mut row.content),
               removed: false,
               at:      now(),
            });
            changed(id);
         }
         row.content = std::mem::take(&mut entry.content);
         row.attachments = std::mem::take(&mut entry.attachments);
         row.gone.append(&mut entry.gone);
         row.gone = still_gone(&row.gone, &row.attachments);
         row.message = entry.message.take();
      }
      row.changes.append(&mut entry.changes);
      if row.changes.len() > CHANGES_LIMIT {
         row.changes.drain(..row.changes.len() - CHANGES_LIMIT);
      }
      row.deleted_at = entry.deleted_at.or(row.deleted_at);
      row.silent_at = entry.silent_at.or(row.silent_at);
      *entry = row;
      state.checked.insert(id);
      true
   })
}

async fn read(account: u64, sql: String, args: Vec<Value>) -> Result<(), String> {
   let generation = PENDING.with_borrow(|p| p.generation);
   let found = database::query(sql, args).await?;
   if !ENABLED.get()
      || PENDING.with_borrow(|p| p.generation != generation)
      || STATE.with_borrow(|s| s.account != Some(account))
   {
      return Ok(());
   }
   let options = Options::load();
   let mut changed = false;
   for cells in found.rows {
      if let [Value::Text(id), Value::Text(text)] = cells.as_slice()
         && let Ok(id) = id.parse()
         && let Some(row) = Entry::parse(text)
      {
         changed |= restore(id, row, &options);
      }
   }
   if changed {
      redraw(None);
   }
   Ok(())
}

pub(super) async fn load_one(id: u64) {
   if ENABLED.get()
      && let Some(account) = STATE.with_borrow(|s| s.account.filter(|_| !s.checked.contains(&id)))
   {
      let sql = "SELECT id,entry FROM history WHERE account=? AND id=?";
      if let Err(err) = read(account, sql.into(), vec![key(account), key(id)]).await {
         write(Level::Warn, &format!("loading edits: {err}"));
      }
   }
}

pub(super) async fn deleted(channel: u64, low: Option<u64>, high: Option<u64>) {
   if ENABLED.get()
      && let Some(account) = STATE.with_borrow(|s| s.account)
   {
      let sql = "SELECT id,entry FROM history WHERE account=? AND channel=? AND deleted=1
                 AND id>? AND id<? ORDER BY id DESC LIMIT 100";
      if let Err(err) = read(account, sql.into(), vec![
         key(account),
         key(channel),
         key(low.unwrap_or(0)),
         key(high.unwrap_or(u64::MAX)),
      ])
      .await
      {
         write(Level::Warn, &format!("loading deleted messages: {err}"));
      }
   }
}

/// Whether the database takes a write at all, tried with one that changes
/// nothing.
async fn writable() -> bool {
   database::execute("DELETE FROM history WHERE account IS NULL".into(), vec![])
      .await
      .is_ok()
}

/// Whether `why` is about the disk, which a change without rows to write gets
/// past, rather than about the statement itself.
fn about_disk(why: &str) -> bool {
   let why = why.to_lowercase();
   [
      "full",
      "disk",
      "i/o",
      "readonly",
      "read-only",
      "locked",
      "busy",
   ]
   .iter()
   .any(|word| why.contains(word))
}

/// Commits `batch`. When that fails, runs its statements one by one, so one the
/// database refuses cannot hold back the others. While nothing can be written,
/// the rest goes back in line, before what came since.
async fn commit(batch: Vec<Statement>) -> Result<(), String> {
   let Err(why) = database::transaction(batch.clone()).await else {
      return Ok(());
   };
   let mut refused = 0;
   let mut left = batch.into_iter();
   while let Some(one) = left.next() {
      let Err(alone) = database::transaction(vec![one.clone()]).await else {
         continue;
      };
      if about_disk(&alone) || !writable().await {
         PENDING.with_borrow_mut(|pending| {
            let newer = std::mem::take(&mut pending.commands);
            pending.commands = std::iter::once(one).chain(left).chain(newer).collect();
         });
         return Err(why);
      }
      // Whatever was in the way may be gone by now.
      if database::transaction(vec![one]).await.is_err() {
         refused += 1;
      }
   }
   if refused == 0 {
      Ok(())
   } else {
      Err(format!("{refused} changes were refused: {why}"))
   }
}

async fn drain() -> Result<(), String> {
   loop {
      let mut batch = PENDING.with_borrow_mut(|p| std::mem::take(&mut p.commands));
      if !batch.is_empty() {
         let options = Options::load();
         batch.extend(limited(&options));
         commit(batch).await?;
         clean(&options).await?;
         continue;
      }
      let Some(account) = STATE.with_borrow(|s| s.account) else {
         break;
      };
      let (generation, ids) = PENDING.with_borrow_mut(|p| {
         let ids = STATE.with_borrow(|s| {
            p.reads.retain(|id| !s.checked.contains(id));
            p.dirty
               .union(&p.reads)
               .filter(|id| !s.checked.contains(id))
               .copied()
               .take(16)
               .collect::<Vec<_>>()
         });
         (p.generation, ids)
      });
      if ids.is_empty() {
         PENDING.with_borrow_mut(collect);
         if PENDING.with_borrow(|p| p.commands.is_empty()) {
            break;
         }
         continue;
      }
      let marks = vec!["?"; ids.len()].join(",");
      let sql = format!("SELECT id,entry FROM history WHERE account=? AND id IN ({marks})");
      let mut args = vec![key(account)];
      args.extend(ids.iter().copied().map(key));
      read(account, sql, args).await?;
      if PENDING.with_borrow(|p| generation == p.generation) {
         STATE.with_borrow_mut(|state| {
            if state.checked.len() >= LIMIT {
               state.checked.retain(|id| state.seen.contains_key(id));
            }
            state.checked.extend(ids);
         });
      }
   }
   Ok(())
}

pub(super) async fn flush() {
   let mut drained = drain().await;
   // Nothing is written with the history off, and the logs in memory age too.
   if !ENABLED.get() && drained.is_ok() {
      drained = clean(&Options::load()).await;
   }
   let told = PENDING.with_borrow_mut(|pending| {
      pending.running = false;
      std::mem::replace(&mut pending.failed, drained.is_err())
   });
   if let Err(err) = drained {
      write(Level::Warn, &format!("message history: {err}"));
      if !told {
         toast("Could not update message history");
      }
   }
}
