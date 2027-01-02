use std::time::Duration;

use phoenix_runtime::{
   Control,
   Gesture,
   Surface,
};
use plugin_harness::{
   Api,
   App,
   Channel,
   Draft,
   HeldKeys,
   Host,
   Message,
   scenario,
};

const MESSAGE: u64 = 900;
const NONE: HeldKeys = HeldKeys {
   backspace: false,
   shift:     false,
   ctrl:      false,
   alt:       false,
};
const BACKSPACE: HeldKeys = HeldKeys {
   backspace: true,
   ..NONE
};
/// Longer than the plugin waits for another click.
const WAITED: Duration = Duration::from_millis(500);

/// Where the host tells keys and releases.
fn tells(app: &App) -> bool {
   matches!(app.host(), Host::Linux | Host::Windows)
}

fn room(app: &App) -> Channel {
   app.dm_with(app.user()).open()
}

fn theirs(channel: Channel) -> Message {
   Message::new(MESSAGE)
      .in_channel(channel.id())
      .saying("one\ntwo")
}

fn click(app: &App, message: &Message, held: HeldKeys) -> bool {
   let taken = app.click(message, held);
   let _heard = app.click_window();
   taken
}

fn double_click(app: &App, message: &Message) -> Option<Gesture> {
   assert!(!click(app, message, NONE));
   let gesture = app.double_tap(message);
   let _heard = app.click_window();
   gesture
}

scenario!(backspace_click_deletes_what_the_account_may_delete, |app| {
   if !tells(app) {
      return;
   }
   let channel = room(app);
   let delete = Api::DeleteMessage {
      channel: channel.id(),
      message: MESSAGE,
   };
   app.reply(delete.clone(), 204);
   click(app, &theirs(channel), BACKSPACE);
   let mine = theirs(channel).by(app.me());
   click(app, &mine, NONE);
   assert!(app.requests().is_empty());
   assert!(
      click(app, &mine, BACKSPACE),
      "the message box would take the focus"
   );
   assert_eq!(app.requests(), [delete]);
});

scenario!(double_click_replies_to_others_and_edits_own, |app| {
   let channel = room(app);
   assert_eq!(double_click(app, &theirs(channel)), Some(Gesture::Reply));
   assert_eq!(
      double_click(app, &theirs(channel).by(app.me())),
      Some(Gesture::Edit)
   );
});

scenario!(holding_the_button_selects_text_instead, |app| {
   if !tells(app) {
      return;
   }
   app.setting("doubleClickOthersAction").pick("COPY_ID");
   let channel = room(app);
   let mine = theirs(channel).by(app.me());
   let _ = app.click(&mine, BACKSPACE);
   app.elapse(WAITED);
   let _heard = app.click_window();
   assert!(app.requests().is_empty(), "a long press deletes nothing");
   // As in the original, only a single click that waits has the hold time
   // count.
   app.setting("singleClickOthersModifier").pick("NONE");
   let message = theirs(channel);
   click(app, &message, NONE);
   let _ = app.double_tap(&message);
   app.elapse(Duration::from_millis(200));
   let _heard = app.click_window();
   assert!(
      app.copied().is_empty(),
      "past the hold time of a double click"
   );
});

scenario!(does_nothing_in_dms_when_told_so, |app| {
   app.setting("disableInDms").switch(true);
   assert_eq!(double_click(app, &theirs(room(app))), None);
});

scenario!(copies_with_a_toast, |app| {
   app.setting("doubleClickOthersAction").pick("COPY_LINK");
   let channel = room(app);
   assert_eq!(double_click(app, &theirs(channel)), None);
   assert_eq!(app.copied(), [format!(
      "https://discord.com/channels/@me/{}/{MESSAGE}",
      channel.id()
   )]);
   assert_eq!(app.toasts(), ["Link copied!"]);
});

scenario!(quotes_with_a_reply_that_does_not_ping, |app| {
   app.setting("doubleClickOthersAction").pick("QUOTE");
   let channel = room(app);
   assert_eq!(double_click(app, &theirs(channel)), Some(Gesture::Reply));
   assert_eq!(app.composed(), ["> one\n> two\n"]);
   let sent = app
      .post(Draft::new("yes").replying_to(MESSAGE))
      .expect("it goes out");
   assert!(!sent.pings_reply());
});

scenario!(a_reply_that_never_opened_leaves_later_ones_alone, |app| {
   app.setting("doubleClickOthersAction").pick("QUOTE");
   let channel = room(app);
   assert_eq!(double_click(app, &theirs(channel)), Some(Gesture::Reply));
   app.setting("doubleClickOthersAction").pick("REPLY");
   assert_eq!(double_click(app, &theirs(channel)), Some(Gesture::Reply));
   let sent = app
      .post(Draft::new("yes").replying_to(MESSAGE))
      .expect("it goes out");
   assert!(sent.pings_reply());
});

scenario!(quotes_without_a_reply, |app| {
   app.setting("doubleClickOthersAction").pick("QUOTE");
   app.setting("quoteWithReply").switch(false);
   assert_eq!(double_click(app, &theirs(room(app))), None);
   assert_eq!(app.composed(), ["> one\n> two\n"]);
});

scenario!(a_third_click_reacts_in_place_of_the_double_click, |app| {
   if !tells(app) {
      return;
   }
   app.setting("deferDoubleClickForTriple").switch(true);
   app.setting("doubleClickOthersAction").pick("COPY_ID");
   app.setting("reactEmoji").text("<:wave:55>");
   app.setting("addAdditionalReacts").switch(true);
   app.setting("additionalReactEmojis").text("ok:66, wave:55");
   let channel = room(app);
   let react = |emoji: &str| {
      Api::React {
         channel: channel.id(),
         message: MESSAGE,
         emoji:   emoji.to_owned(),
         burst:   false,
      }
   };
   app.reply(react("wave:55"), 204);
   app.reply(react("ok:66"), 204);
   assert_eq!(double_click(app, &theirs(channel)), None);
   assert!(app.click_window());
   app.elapse(WAITED);
   assert_eq!(app.requests(), [react("wave:55"), react("ok:66")]);
   assert!(app.copied().is_empty());
});

scenario!(a_single_click_without_a_key_waits_for_a_second, |app| {
   if !tells(app) {
      return;
   }
   app.setting("singleClickOthersAction").pick("COPY_ID");
   app.setting("singleClickOthersModifier").pick("NONE");
   let message = theirs(room(app));
   assert_eq!(double_click(app, &message), Some(Gesture::Reply));
   app.elapse(WAITED);
   assert!(app.copied().is_empty());
   assert!(!click(app, &message, NONE));
   app.wait_until("copying", |app| !app.copied().is_empty());
   assert_eq!(app.toasts(), ["Message ID copied!"]);
});

scenario!(quotes_only_what_is_selected_when_told_so, |app| {
   if !tells(app) {
      return;
   }
   app.setting("doubleClickOthersAction").pick("QUOTE");
   app.setting("quoteWithReply").switch(false);
   app.select_text(" two ");
   let channel = room(app);
   assert_eq!(double_click(app, &theirs(channel)), None);
   assert_eq!(app.composed(), ["> one\n> two\n"]);
   app.setting("useSelectionForQuote").switch(true);
   assert_eq!(double_click(app, &theirs(channel)), None);
   assert_eq!(app.composed().last().map(String::as_str), Some("> two\n"));
});

scenario!(opens_the_thread_window, |app| {
   if !tells(app) {
      return;
   }
   app.setting("singleClickOthersAction").pick("OPEN_THREAD");
   click(app, &theirs(room(app)), BACKSPACE);
   assert_eq!(app.threaded(), [MESSAGE]);
});

scenario!(a_deleted_message_is_only_taken_out_of_the_chat, |app| {
   let channel = room(app);
   assert_eq!(double_click(app, &theirs(channel).kept()), None);
   assert_eq!(double_click(app, &theirs(channel).by(app.me()).kept()), None);
   if tells(app) {
      click(app, &theirs(channel).kept(), BACKSPACE);
      assert!(app.requests().is_empty(), "Discord has it no more");
   }
});

scenario!(the_emoji_is_picked_from_a_window, offers = Surface::SettingsPages, |app| {
   let react = || app.settings_card(Some("reactEmojiBox")).expect("a box");
   assert_eq!(react().texts(), ["Select Emoji For Reactions", "\u{1F480}"]);
   react().press_box(0);
   let window = app.page();
   window.type_text(0, "grinning face");
   assert_eq!(app.page().texts()[1], "\u{1F600}");
   app.page().press_box(0);
   assert_eq!(react().texts()[1], "\u{1F600}");

   app.setting("reactEmoji").text("<a:wave:55>");
   assert_eq!(react().images(), [
      "https://cdn.discordapp.com/emojis/55.webp?size=48&animated=true"
   ]);
   app.setting("reactEmoji").text("");
   assert_eq!(react().texts()[1], "Pick Emoji");

   assert!(app.settings_card(Some("additionalReactEmojisBox")).is_none());
   app.setting("addAdditionalReacts").switch(true);
   let more = || app.settings_card(Some("additionalReactEmojisBox")).expect("a box");
   for name in ["skull", "smiley", "skull"] {
      more().press_box(0);
      app.page().type_text(0, name);
      app.page().press_box(0);
   }
   let list = phoenix_runtime::plugins()
      .into_iter()
      .flat_map(|plugin| plugin.settings)
      .find(|setting| setting.key == "additionalReactEmojis")
      .map(|setting| setting.control);
   assert_eq!(list, Some(Control::Text("\u{1F480}, \u{1F603}".to_owned())));
});
