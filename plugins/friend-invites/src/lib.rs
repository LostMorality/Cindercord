//! Port of Equicord's FriendInvites by afn and Dziurwa.
//! https://github.com/Equicord/Equicord/tree/main/src/plugins/friendInvites

use std::cell::RefCell;

use sunbird::plugin::{
   commands::{
      Branch,
      Command,
      CommandShape,
      Invocation,
      Outcome,
      Subcommand,
      SubcommandGroup,
      declare_command,
   },
   discord::{
      Response,
      get,
   },
   discord_write::{
      Write,
      WriteMethod,
      send,
   },
   json::Value,
   log::{
      Level,
      write,
   },
   types::Place,
};

const INVITES: &str = "/users/@me/invites";

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Create,
   View,
   Revoke,
}

/// The words of each command and what it says it does.
const COMMANDS: [(Hook, [&str; 3], &str); 3] = [
   (
      Hook::Create,
      ["create", "friend", "invite"],
      "Generates a friend invite link.",
   ),
   (
      Hook::View,
      ["view", "friend", "invites"],
      "View a list of all generated friend invites.",
   ),
   (
      Hook::Revoke,
      ["revoke", "friend", "invites"],
      "Revokes all generated friend invites.",
   ),
];

thread_local! {
   static REGISTERED: RefCell<Vec<Command>> = const { RefCell::new(Vec::new()) };
}

fn body(response: Response) -> Result<String, String> {
   if (200..300).contains(&response.status) {
      return Ok(response.body);
   }
   let why = Value::parse(&response.body)
      .and_then(|refusal| refusal.get("message")?.text())
      .unwrap_or_default();
   Err(
      format!("HTTP {} {why}", response.status)
         .trim_end()
         .to_owned(),
   )
}

async fn change(method: WriteMethod, sent: Option<String>) -> Result<String, String> {
   send(Write {
      method,
      path: INVITES.to_owned(),
      body: sent,
   })
   .await
   .map_err(|err| err.name().to_owned())
   .and_then(body)
}

fn parsed(body: &str) -> Result<Value, String> {
   Value::parse(body).ok_or_else(|| "Discord's answer can't be read".to_owned())
}

/// Seconds since the epoch of a time like `2026-01-02T03:04:05.678+00:00`,
/// rounded as the original rounds them.
fn seconds(time: &str) -> Option<i64> {
   let number = |from: usize, to: usize| time.get(from..to)?.parse::<i64>().ok();
   let (year, month, day) = (number(0, 4)?, number(5, 7)?, number(8, 10)?);
   let (hour, minute, second) = (number(11, 13)?, number(14, 16)?, number(17, 19)?);
   let mut rest = time.get(19..)?;
   let mut late = 0;
   if let Some(fraction) = rest.strip_prefix('.') {
      let digits = fraction.bytes().take_while(u8::is_ascii_digit).count();
      late = i64::from(fraction.starts_with(['5', '6', '7', '8', '9']));
      rest = &fraction[digits..];
   }
   let offset = match rest.as_bytes().first() {
      Some(sign @ (b'+' | b'-')) => {
         let hours = rest.get(1..3)?.parse::<i64>().ok()?;
         let minutes = rest.get(rest.len() - 2..)?.parse::<i64>().ok()?;
         let ahead = (hours * 60 + minutes) * 60;
         if *sign == b'+' { ahead } else { -ahead }
      },
      _ => 0,
   };
   // Counted from March, so a leap day ends its year.
   let year = if month > 2 { year } else { year - 1 };
   let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
   let days = year * 365 + year / 4 - year / 100 + year / 400 + of_year - 719_468;
   Some(days * 86_400 + hour * 3600 + minute * 60 + second - offset + late)
}

struct Invite {
   code:     String,
   expires:  i64,
   uses:     u64,
   max_uses: u64,
}

impl Invite {
   fn read(invite: &Value) -> Option<Self> {
      let number = |key: &str| invite.get(key).and_then(|number| number.unsigned());
      Some(Self {
         code:     invite.get("code")?.text()?,
         expires:  invite
            .get("expires_at")
            .and_then(|at| seconds(&at.text()?))
            .unwrap_or_default(),
         uses:     number("uses").unwrap_or_default(),
         max_uses: number("max_uses").unwrap_or_default(),
      })
   }
}

async fn create() -> Result<String, String> {
   let made = change(WriteMethod::Post, Some("{}".to_owned())).await?;
   let invite = Invite::read(&parsed(&made)?).ok_or("Discord gave no invite")?;
   Ok(format!(
      "discord.gg/{} · Expires: <t:{}:R> · Max uses: `{}`",
      invite.code, invite.expires, invite.max_uses
   ))
}

async fn view() -> Result<String, String> {
   let found = get(INVITES.to_owned())
      .await
      .map_err(|err| err.name().to_owned())
      .and_then(body)?;
   let lines = parsed(&found)?
      .items()
      .iter()
      .filter_map(Invite::read)
      .map(|invite| {
         format!(
            "_discord.gg/{}_ · Expires: <t:{}:R> · Times used: `{}/{}`",
            invite.code, invite.expires, invite.uses, invite.max_uses
         )
      })
      .collect::<Vec<_>>();
   Ok(if lines.is_empty() {
      "You have no active friend invites!".to_owned()
   } else {
      lines.join("\n")
   })
}

async fn revoke() -> Result<String, String> {
   change(WriteMethod::Delete, None).await?;
   Ok("All friend invites have been revoked.".to_owned())
}

struct FriendInvites;

#[sunbird_sdk::plugin(
   grants: [discord_write],
   tags: Hook,
   description: "Create and manage friend invite links via slash commands (/create friend invite, \
                 /view friend invites, /revoke friend invites).",
   version: "1.0.0",
   min_sunbird: "2026.12.24.1700",
   author: "afn, Dziurwa",
)]
impl Plugin for FriendInvites {
   async fn init() -> Result<(), String> {
      for (hook, [root, group, name], description) in COMMANDS {
         let command = declare_command(
            hook.into(),
            root,
            description,
            None,
            &CommandShape::Subcommands(vec![Branch::Group(SubcommandGroup {
               name:        group.to_owned(),
               description: description.to_owned(),
               subcommands: vec![Subcommand {
                  name:        name.to_owned(),
                  description: description.to_owned(),
                  options:     Vec::new(),
               }],
            })]),
         );
         match command {
            Ok(command) => REGISTERED.with_borrow_mut(|registered| registered.push(command)),
            Err(err) => write(Level::Warn, &format!("no /{root} {group} {name}: {err:?}")),
         }
      }
      Ok(())
   }

   async fn invoked(tag: Hook, _invocation: Invocation, _place: Place) -> Outcome {
      let done = match tag {
         Hook::Create => create().await,
         Hook::View => view().await,
         Hook::Revoke => revoke().await,
      };
      Outcome::Reply(done.unwrap_or_else(|why| {
         let words = COMMANDS
            .iter()
            .find(|(hook, ..)| *hook == tag)
            .map(|(_, words, _)| words.join(" "))
            .unwrap_or_default();
         format!("An Error occurred while executing command \"{words}\":\n```\n{why}\n```")
      }))
   }
}
