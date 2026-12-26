use phoenix_runtime::MountSlot;
use plugin_harness::{
   Host,
   scenario,
};

scenario!(picks_several_providers, |app| {
   let select = || app.button(MountSlot::GifPicker);
   assert_eq!(select().label(), "Tenor");
   assert_eq!(select().rows(), [("Tenor", true), ("Giphy", false), ("Klipy", false)]);

   select().pick("Giphy");
   assert_eq!(select().label(), "2 providers");
   assert_eq!(select().rows(), [("Tenor", true), ("Giphy", true), ("Klipy", false)]);

   select().pick("Tenor");
   assert_eq!(select().label(), "Giphy");
});

scenario!(keeps_the_last_provider, |app| {
   app.button(MountSlot::GifPicker).pick("Tenor");

   let select = app.button(MountSlot::GifPicker);
   assert_eq!(select.label(), "Tenor");
   assert_eq!(select.rows(), [("Tenor", true), ("Giphy", false), ("Klipy", false)]);
});

scenario!(labels_each_gif_by_its_host, |app| {
   // Boxes take pins on desktop only.
   if matches!(app.host(), Host::Android | Host::Ios) {
      return;
   }
   let labels = app
      .pins("gif-result", 0)
      .into_iter()
      .map(|pin| (pin["hosts"][0].clone(), pin["text"].clone(), pin["inset"].clone()))
      .collect::<Vec<_>>();
   assert_eq!(labels.len(), 3);
   assert_eq!((labels[0].0.clone(), labels[0].1.clone()), ("tenor.com".into(), "TENOR".into()));
});
