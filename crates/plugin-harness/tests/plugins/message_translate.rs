use phoenix_runtime::Decoration;
use plugin_harness::{
   App,
   Event,
   Message,
   scenario,
};
use serde_json::json;

const SITE: &str = "https://translate.googleapis.com/translate_a/single";

fn answers(app: &App, source: &str, confidence: f64, sentences: &[&str]) {
   let sentences: Vec<_> = sentences
      .iter()
      .map(|text| json!({ "trans": text }))
      .collect();
   app.web(
      SITE,
      200,
      &json!({ "src": source, "confidence": confidence, "sentences": sentences }),
   );
}

/// What shows under `message` once it is on screen.
fn under(app: &App, message: &Message, id: u64) -> Option<String> {
   app.draw_message(message);
   app.decorations(Decoration::MessageContentMarkup, id)
      .first()
      .map(|drawn| drawn.text())
}

scenario!(translates_a_message_once, |app| {
   answers(app, "fr", 0.95, &["Good morning. ", "How are you?"]);
   let message = Message::new(900).saying("Bonjour & salut");

   for _ in 0..2 {
      assert_eq!(
         under(app, &message, 900).as_deref(),
         Some("-# Good morning. How are you?\n-# *translated from fr*")
      );
   }
   assert_eq!(app.fetched(), [format!(
      "{SITE}?client=gtx&sl=auto&tl=en&dt=t&dj=1&q=Bonjour%20%26%20salut"
   )]);

   app.setting("showIndicator").switch(false);
   assert_eq!(
      under(app, &message, 900).as_deref(),
      Some("-# Good morning. How are you?")
   );
   app.setting("autoTranslate").switch(false);
   assert_eq!(under(app, &message, 900), None);
   assert_eq!(app.fetched().len(), 1);
});

scenario!(leaves_out_what_it_should_not_show, |app| {
   answers(app, "fr", 0.5, &["unsure"]);
   assert_eq!(under(app, &Message::new(1).saying("Bonjour"), 1), None);
   answers(app, "en", 1.0, &["same language"]);
   assert_eq!(under(app, &Message::new(2).saying("Hello"), 2), None);
   answers(app, "fr", 1.0, &["Bonjour"]);
   assert_eq!(under(app, &Message::new(3).saying("Bonjour"), 3), None);
   app.setting("excludedLanguages").text("en, FR");
   answers(app, "fr", 1.0, &["excluded"]);
   assert_eq!(under(app, &Message::new(4).saying("Bonjour"), 4), None);
   assert_eq!(app.fetched().len(), 4);
   assert_eq!(under(app, &Message::new(4).saying("Bonjour"), 4), None);
   assert_eq!(app.fetched().len(), 4);
});

scenario!(skips_who_and_where_it_is_told_to, |app| {
   answers(app, "fr", 1.0, &["Hello"]);
   let mine = Message::new(1).by(app.me()).saying("Bonjour");
   let server = app.server();
   let channel = server.channel().id();
   let theirs = |id| {
      Message::new(id)
         .in_channel(channel)
         .by(77)
         .saying("Bonjour")
   };
   assert_eq!(under(app, &mine, 1), None);

   for (setting, value) in [
      ("ignoredUsers", "5, 77".to_owned()),
      ("ignoredChannels", channel.to_string()),
      ("ignoredGuilds", server.id().to_string()),
   ] {
      app.setting(setting).text(&value);
      assert_eq!(under(app, &theirs(2), 2), None, "{setting}");
      app.setting(setting).text("");
   }
   assert!(app.fetched().is_empty());

   assert!(under(app, &theirs(2), 2).is_some());
   app.setting("skipOwnMessages").switch(false);
   assert!(under(app, &mine, 1).is_some());
});

scenario!(translates_an_edited_message_again, |app| {
   answers(app, "fr", 1.0, &["Hello"]);
   assert!(under(app, &Message::new(900).saying("Bonjour"), 900).is_some());

   answers(app, "fr", 1.0, &["Good evening"]);
   let edited = Message::new(900).saying("Bonsoir");
   app.draw_message(&edited);
   app.gateway(Event::MessageUpdate, &edited);
   assert_eq!(
      under(app, &edited, 900).as_deref(),
      Some("-# Good evening\n-# *translated from fr*")
   );
});

scenario!(the_original_can_stay, |app| {
   answers(app, "fr", 1.0, &["Hello"]);
   app.setting("showOriginal").pick("trans-in-subtext");
   app.setting("targetLanguage").text(" DE ");
   assert_eq!(
      under(app, &Message::new(900).saying("Bonjour"), 900).as_deref(),
      Some("-# Hello\n-# *translated from fr*")
   );
   assert_eq!(app.fetched(), [format!(
      "{SITE}?client=gtx&sl=auto&tl=de&dt=t&dj=1&q=Bonjour"
   )]);
});

scenario!(asks_once_when_the_site_fails, |app| {
   app.web(SITE, 429, &json!({}));
   let message = Message::new(900).saying("Bonjour");
   for _ in 0..2 {
      assert_eq!(under(app, &message, 900), None);
   }
   assert_eq!(app.fetched().len(), 1);
});
