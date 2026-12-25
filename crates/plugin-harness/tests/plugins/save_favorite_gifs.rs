use phoenix_runtime::CommandOutcome;
use plugin_harness::{
   Api,
   App,
   Host,
   scenario,
};

const CAT: &str = "https://tenor.com/view/cat-1";
const DOG: &str = "https://media.giphy.com/dog.gif";
const FOX: &str = "https://klipy.com/gifs/fox";

/// The host shows no save dialog on phones, where the file goes straight to
/// Downloads.
fn phone(app: &App) -> bool {
   matches!(app.host(), Host::Android | Host::Ios)
}

fn run(app: &App, command: &str) {
   assert!(matches!(app.command(command, ""), CommandOutcome::Nothing));
}

fn bodies(app: &App) -> Vec<String> {
   app.banners()
      .into_iter()
      .map(|banner| {
         assert_eq!(banner.title, "Save Favorite GIFs");
         banner.body
      })
      .collect()
}

scenario!(says_when_there_are_no_favorites, |app| {
   run(app, "savegifs");
   run(app, "saveworkinggifs");
   app.setting("save").press();

   assert_eq!(bodies(app), [
      "No favorite GIFs found..?",
      "No favorite GIFs found?",
      "No favorite GIFs found..?",
   ]);
   assert_eq!(app.fetched(), [""; 0]);
});

scenario!(asks_where_to_save_every_favorite, |app| {
   if phone(app) {
      return;
   }
   app.favorite_gif(CAT);
   app.favorite_gif(DOG);

   run(app, "savegifs");
   app.setting("save").press();

   // The harness cancels the dialog, which Discord's counts as a failure.
   assert_eq!(bodies(app), ["Failed to save GIFs", "Failed to save GIFs"]);
   assert_eq!(app.fetched(), [""; 0]);
});

scenario!(keeps_the_gifs_that_answer, |app| {
   if phone(app) {
      return;
   }
   for url in [CAT, DOG, FOX] {
      app.favorite_gif(url);
   }
   app.web(CAT, 200, &"cat");
   app.web(DOG, 404, &"");

   run(app, "saveworkinggifs");

   assert_eq!(bodies(app), [
      "Testing 3 GIFs.. This may take a moment...",
      "Failed to save GIFs",
      "Filtered 2 possibly broken GIFs. Saved 1 working GIFs.",
   ]);
   // Only a request that fails outright is tried again in full.
   let mut asked = app
      .raw_requests()
      .into_iter()
      .filter(|request| request.url.starts_with("https://"))
      .map(|request| (request.url, request.method))
      .collect::<Vec<_>>();
   asked.sort();
   assert_eq!(
      asked,
      [(FOX, "GET"), (FOX, "HEAD"), (DOG, "HEAD"), (CAT, "HEAD")]
         .map(|(url, method)| (url.to_owned(), method.to_owned()))
   );
});

scenario!(checks_more_gifs_than_run_at_once, |app| {
   if phone(app) {
      return;
   }
   for index in 0..30 {
      app.favorite_gif(&format!("https://tenor.com/view/{index}/"));
   }
   app.web("https://tenor.com/view/", 200, &"gif");
   app.web("https://tenor.com/view/7/", 410, &"");

   run(app, "saveworkinggifs");

   assert_eq!(app.fetched().len(), 30);
   assert_eq!(
      bodies(app).last().map(String::as_str),
      Some("Filtered 1 possibly broken GIFs. Saved 29 working GIFs.")
   );
});

scenario!(says_when_none_answer, |app| {
   app.favorite_gif(CAT);
   app.favorite_gif(DOG);
   app.web(DOG, 500, &"");

   run(app, "saveworkinggifs");

   assert_eq!(bodies(app), [
      "Testing 2 GIFs.. This may take a moment...",
      "None of your saved GIFs appear to be working.",
   ]);
});

scenario!(says_why_the_favorites_cannot_be_read, |app| {
   app.favorite_gif(CAT);
   app.reply(Api::FavoriteGifs, 500);

   run(app, "savegifs");
   app.setting("save").press();

   assert_eq!(bodies(app), [""; 0]);
   assert_eq!(app.toasts(), [
      "An Error occurred while executing command \"savegifs\":\n```\nnetwork\n```"
   ]);
});

scenario!(follows_a_gif_that_moved, |app| {
   if phone(app) {
      return;
   }
   app.favorite_gif(CAT);
   app.favorite_gif(DOG);
   app.redirect(CAT, "https://media.tenor.com/cat.gif");
   app.web("https://media.tenor.com/cat.gif", 200, &"cat");
   app.redirect(DOG, "https://media.giphy.com/gone.gif");
   app.web("https://media.giphy.com/gone.gif", 404, &"");

   run(app, "saveworkinggifs");

   assert_eq!(
      bodies(app).last().map(String::as_str),
      Some("Filtered 1 possibly broken GIFs. Saved 1 working GIFs.")
   );
});

scenario!(reads_the_favorites_anew_each_time, |app| {
   run(app, "saveworkinggifs");
   app.favorite_gif(CAT);
   run(app, "saveworkinggifs");
   app.restart();
   app.favorite_gif(DOG);
   run(app, "saveworkinggifs");

   assert_eq!(bodies(app), [
      "No favorite GIFs found?",
      "Testing 1 GIFs.. This may take a moment...",
      "None of your saved GIFs appear to be working.",
      "Testing 2 GIFs.. This may take a moment...",
      "None of your saved GIFs appear to be working.",
   ]);
});
