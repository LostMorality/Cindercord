use phoenix_runtime::{
   Decoration,
   HeldKeys,
   MenuSide,
   MountSlot,
   Surface,
};
use plugin_harness::{
   App,
   Draft,
   Event,
   Host,
   Message,
   Placement,
   scenario,
};
use serde::Serialize;
use serde_json::json;

const TRANSLATE: &str = "https://translate-pa.googleapis.com/v1/translate";
const DEEPL: &str = "https://api-free.deepl.com/v2/translate";
const KAGI: &str = "https://translate.kagi.com/api/translate";
const FAILED: &str = "Something went wrong. If this issue persists, please check the console or \
                      ask for help in the support server.";

/// Google's answer to a translation.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Translated {
   translation:     &'static str,
   source_language: &'static str,
}

fn google(app: &App, translation: &'static str, source_language: &'static str) {
   app.web(TRANSLATE, 200, &Translated {
      translation,
      source_language,
   });
}

/// Kagi's answer to a translation.
#[derive(Serialize)]
struct KagiTranslated {
   translation:       &'static str,
   detected_language: Detected,
}

#[derive(Serialize)]
struct Detected {
   iso:   &'static str,
   label: &'static str,
}

fn kagi(app: &App, status: u16) {
   app.setting("service").pick("kagi");
   app.setting("kagiToken").text("synthetic-token");
   app.web(KAGI, status, &KagiTranslated {
      translation:       "hi there",
      detected_language: Detected {
         iso:   "es",
         label: "Español",
      },
   });
}

/// DeepL's answer to a translation.
#[derive(Serialize)]
struct DeeplTranslated {
   translations: [DeeplText; 1],
}

#[derive(Serialize)]
struct DeeplText {
   detected_source_language: &'static str,
   text:                     &'static str,
}

fn deepl(app: &App, status: u16) {
   app.setting("service").pick("deepl");
   app.setting("deeplApiKey").text("synthetic-key");
   app.web(DEEPL, status, &DeeplTranslated {
      translations: [DeeplText {
         detected_source_language: "es",
         text:                     "hey",
      }],
   });
}

fn under(app: &App, message: u64) -> Vec<String> {
   app.decorations(Decoration::MessageContentMarkup, message)
      .iter()
      .map(|drawn| drawn.text())
      .collect()
}

/// Whether the client draws a translation in pieces.
fn pieces(app: &App) -> bool {
   !matches!(app.host(), Host::Android | Host::Ios)
}

fn note(translation: &str, from: &str) -> String {
   format!("{translation}\n(translated from {from} - Dismiss)")
}

/// What `text` goes out as when the user sends it.
fn sent(app: &App, text: &str) -> String {
   app.post(Draft::new(text))
      .expect("the message goes out")
      .content()
      .to_owned()
}

/// The body of the plugin's last request.
fn asked(app: &App) -> serde_json::Value {
   let requests = app.raw_requests();
   serde_json::from_slice(&requests.last().expect("a request").body).expect("JSON")
}

scenario!(shows_only_on_a_message_with_text, |app| {
   let row = app.action();
   assert_eq!(row.label(), "Translate");
   assert!(row.shown_on(&Message::new(900).saying("hola")));
   assert!(row.shown_on(&Message::new(902).forwarding(Message::new(903).saying("hola"))));
   assert!(!row.shown_on(&Message::new(901)));
});

scenario!(puts_its_row_below_copy_text_or_first_on_phones, |app| {
   let (side, row) = if app.host().desktop() {
      (MenuSide::After, "copy-text")
   } else {
      (MenuSide::Before, "first")
   };
   assert_eq!(
      app.action().place(),
      Some(Placement {
         side,
         row: row.to_owned(),
      })
   );
});

scenario!(draws_the_translation_under_the_message, |app| {
   google(app, "hello", "es");

   app.action().press(&Message::new(900).saying("hola"));

   assert_eq!(under(app, 900), [note("hello", "Spanish")]);
   let [url] = &app.fetched()[..] else {
      panic!("one request, not {:?}", app.fetched());
   };
   assert!(url.contains("query.sourceLanguage=auto&query.targetLanguage=en&query.text=hola"));
});

scenario!(dismisses_the_translation_when_it_is_clicked, |app| {
   google(app, "hello", "es");
   let message = Message::new(900).saying("hola");
   app.action().press(&message);
   let drawn = app.decorations(Decoration::MessageContentMarkup, 900);

   assert!(!app.click(&message, HeldKeys::default()), "the message itself stays Discord's");
   assert_eq!(under(app, 900), [note("hello", "Spanish")]);

   if pieces(app) {
      // Only its Dismiss takes a click, as in the original.
      assert!(!app.click_on(&message, HeldKeys::default(), Some(drawn[0].decorator)));
      assert_eq!(under(app, 900), [note("hello", "Spanish")]);
      assert!(app.click_named(&message, drawn[0].decorator, "dismiss"));
   } else {
      assert!(app.click_on(&message, HeldKeys::default(), Some(drawn[0].decorator)));
   }
   assert_eq!(under(app, 900), Vec::<String>::new());
});

scenario!(draws_the_icon_and_a_link_to_dismiss_in_italics, |app| {
   google(app, "hello", "es");
   app.action().press(&Message::new(900).saying("hola"));
   if !pieces(app) {
      return;
   }
   let drawn = app.decorations(Decoration::MessageContentMarkup, 900);
   let [text, from, dismiss, end] = &drawn[0].pieces[..] else {
      panic!("{} pieces", drawn[0].pieces.len());
   };
   assert_eq!(text.icons.len(), 1);
   assert!([text, from, dismiss, end].iter().all(|piece| piece.detail.italic));
   assert_eq!(text.detail.color.as_deref(), Some("text-muted"));
   assert_eq!(dismiss.text, "Dismiss");
   assert_eq!(dismiss.detail.color.as_deref(), Some("text-link"));
   assert_eq!(dismiss.detail.press.as_deref(), Some("dismiss"));
});

scenario!(translates_from_the_toolbar, |app| {
   google(app, "hello", "es");

   let message = Message::new(900).saying("hola");
   if matches!(app.host(), Host::Android | Host::Ios) {
      assert!(app.message_buttons().is_empty());
      app.action().press(&message);
   } else {
      let buttons = app.message_buttons();
      let [button] = &buttons[..] else {
         panic!("{} toolbar buttons", buttons.len());
      };
      assert!(!button.shown_on(&Message::new(901)));
      assert!(button.shown_on(&message));
      button.press(&message);
   }
   assert_eq!(under(app, 900), [note("hello", "Spanish")]);
});

scenario!(translates_a_message_in_the_target_language_too, |app| {
   google(app, "hello", "en");

   app.action().press(&Message::new(900).saying("hello"));

   assert_eq!(under(app, 900), [note("hello", "English")]);
});

scenario!(says_when_google_fails, |app| {
   app.web(TRANSLATE, 500, &());

   app.action().press(&Message::new(900).saying("hola"));

   assert_eq!(app.toasts(), [FAILED]);
   assert_eq!(under(app, 900), Vec::<String>::new());
});

scenario!(names_a_language_it_does_not_know_by_its_code, |app| {
   google(app, "hello", "es-419");

   app.action().press(&Message::new(900).saying("hola"));

   assert_eq!(under(app, 900), [note("hello", "es-419")]);
});

// Only the user's own messages are translated unasked, in every channel.
scenario!(leaves_new_messages_alone, |app| {
   google(app, "hello", "es");
   app.setting("autoTranslate").switch(true);
   let server = app.server();
   let channel = server.channel();
   assert!(app.server_actions().is_empty());
   assert!(app.channel_actions().is_empty());

   app.gateway(
      Event::MessageCreate,
      &Message::new(900)
         .in_server(server)
         .in_channel(channel.id())
         .saying("hola"),
   );

   assert_eq!(under(app, 900), Vec::<String>::new());
   assert!(app.fetched().is_empty());
});

scenario!(translates_sent_messages_while_auto_translate_is_on, |app| {
   google(app, "hello", "es");
   assert_eq!(sent(app, "hola"), "hola");
   assert!(app.fetched().is_empty());

   app.setting("autoTranslate").switch(true);

   assert_eq!(sent(app, "hola"), "hello");
   assert_eq!(app.toasts(), ["Auto Translate Enabled"]);
   let captioned = app
      .post(Draft::new("hola").attachment("cat.png"))
      .expect("it goes out");
   assert_eq!(captioned.content(), "hello");
   assert_eq!(captioned.attachments(), ["cat.png"]);
});

scenario!(stops_translating_sent_messages_once_switched_off, |app| {
   google(app, "hello", "es");
   app.setting("autoTranslate").switch(true);
   app.setting("showAutoTranslateTooltip").switch(false);
   assert_eq!(sent(app, "hola"), "hello");
   assert!(app.toasts().is_empty());

   app.setting("autoTranslate").switch(false);

   assert_eq!(sent(app, "hola"), "hola");
});

scenario!(sends_a_message_as_it_was_when_google_fails, |app| {
   app.web(TRANSLATE, 500, &());
   app.setting("autoTranslate").switch(true);

   assert_eq!(sent(app, "hola"), "hola");
   assert_eq!(app.toasts(), ["Auto Translate Enabled", FAILED]);
});

scenario!(translates_through_kagi_with_a_token, |app| {
   kagi(app, 200);

   app.action().press(&Message::new(900).saying("hola"));

   assert_eq!(under(app, 900), [note("hi there", "Español")]);
   let requests = app.raw_requests();
   assert!(
      requests[0]
         .headers
         .contains(&("Cookie".to_owned(), "kagi_session=synthetic-token".to_owned()))
   );
   assert_eq!(
      asked(app),
      serde_json::json!({ "text": "hola", "from": "auto", "to": "en", "model": "standard" })
   );
});

scenario!(says_when_kagi_rejects_the_token, |app| {
   kagi(app, 401);

   app.action().press(&Message::new(900).saying("hola"));

   assert_eq!(app.toasts(), ["Invalid or expired Kagi session token"]);
   assert_eq!(under(app, 900), Vec::<String>::new());
});

scenario!(says_when_kagi_runs_out_of_quota, |app| {
   kagi(app, 429);
   google(app, "hello", "es");

   app.action().press(&Message::new(900).saying("hola"));

   assert_eq!(app.toasts(), [FAILED]);
   assert_eq!(under(app, 900), Vec::<String>::new());
});

scenario!(sends_a_message_as_it_was_when_kagi_has_no_token, |app| {
   app.setting("service").pick("kagi");
   app.web(KAGI, 401, &());
   app.setting("autoTranslate").switch(true);

   assert_eq!(sent(app, "hola"), "hola");
   assert_eq!(app.toasts(), [
      "Auto Translate Enabled",
      "Invalid or expired Kagi session token"
   ]);
});

scenario!(translates_through_deepl_with_a_key, |app| {
   deepl(app, 200);

   app.action().press(&Message::new(900).saying("hola"));

   assert_eq!(under(app, 900), [note("hey", "Spanish")]);
   assert_eq!(
      asked(app),
      serde_json::json!({ "text": ["hola"], "target_lang": "en-us" })
   );
});

scenario!(uses_google_once_deepl_runs_out_of_quota, |app| {
   deepl(app, 456);
   google(app, "hello", "es");

   app.action().press(&Message::new(900).saying("hola"));

   assert_eq!(under(app, 900), [note("hello", "Spanish")]);
   assert_eq!(app.toasts(), [
      "Deepl API quota exceeded. Falling back to Google Translate"
   ]);
});

scenario!(goes_back_to_google_for_deepl_without_a_key, |app| {
   app.setting("service").pick("deepl");
   google(app, "hello", "es");

   app.action().press(&Message::new(900).saying("hola"));
   app.action().press(&Message::new(901).saying("hola"));

   assert_eq!(under(app, 900), [note("hello", "Spanish")]);
   assert_eq!(under(app, 901), [note("hello", "Spanish")]);
   assert_eq!(app.toasts(), [
      "DeepL API key is not set. Resetting to Google"
   ]);
});

// The chat bar button and the setting open one dialog, whose languages count
// from the next translation until another service is picked.
scenario!(the_button_and_the_setting_edit_the_same_languages, |app| {
   deepl(app, 200);
   if matches!(app.host(), Host::Android | Host::Ios) {
      app.setting("manageTranslateSettings").press();
   } else {
      app.button(MountSlot::ComposerActions).press();
      assert_eq!(app.page().title(), "Translate");
      app.page().pick(1, "fr");
      app.setting("manageTranslateSettings").press();
   }
   // An English input goes out without its region, which DeepL takes only as
   // a target.
   app.page().pick(0, "en-gb");
   app.page().pick(1, "de");

   app.action().press(&Message::new(900).saying("hello"));

   let body = asked(app);
   assert_eq!(
      (&body["source_lang"], &body["target_lang"]),
      (&"en".into(), &"de".into())
   );

   app.setting("service").pick("google");
   google(app, "hello", "es");
   app.action().press(&Message::new(901).saying("hola"));
   assert!(
      app.fetched()
         .last()
         .is_some_and(|url| url.contains("sourceLanguage=auto&query.targetLanguage=en&"))
   );
});

scenario!(holds_the_buttons_tooltip_as_it_translates_a_message, |app| {
   google(app, "hello", "es");
   if !matches!(app.host(), Host::Android | Host::Ios) {
      app.offers(Surface::Composer);
   }
   app.setting("autoTranslate").switch(true);

   drop(app.post(Draft::new("hola")));

   let calls = app.composer_calls();
   let held = calls.iter().find(|(op, _)| op == "hold-tooltip");
   if matches!(app.host(), Host::Android | Host::Ios) {
      assert!(held.is_none());
   } else {
      let (_, args) = held.expect("the tooltip is held");
      assert_eq!(args["text"], json!("Auto Translate Enabled"));
      assert_eq!(args["ms"], 2000);
      assert!(!app.toasts().contains(&"Auto Translate Enabled".to_owned()));
   }
});

scenario!(its_language_lists_can_be_searched, |app| {
   app.setting("manageTranslateSettings").press();
   if !matches!(app.host(), Host::Android | Host::Ios) {
      assert_eq!(app.page().searches(), vec!["Select a language"; app.page().searches().len()]);
      assert!(app.page().searches().len() >= 2);
   }
});

scenario!(translates_only_what_is_selected, |app| {
   if !matches!(app.host(), Host::Linux | Host::Windows) {
      return;
   }
   google(app, "hello", "es");
   app.select_text("hola");
   app.action().press(&Message::new(900).saying("hola amigo"));
   let fetched = app.fetched();
   assert!(
      fetched
         .iter()
         .any(|url| url.contains("hola") && !url.contains("amigo")),
      "{fetched:?}"
   );
});
