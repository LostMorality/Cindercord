use phoenix_runtime::{
   Holding,
   codecs::{
      self,
      Codec,
      select,
   },
};
use plugin_harness::scenario;

const KEYS: [(&str, &str); 5] = [
   ("AV1", "disableAv1Codec"),
   ("H265", "disableH265Codec"),
   ("H264", "disableH264Codec"),
   ("VP8", "disableVP8Codec"),
   ("VP9", "disableVP9Codec"),
];

const fn codec(name: &'static str, kind: &'static str, priority: u32) -> Codec<'static> {
   Codec {
      name,
      kind,
      encode: None,
      decode: None,
      priority,
   }
}

const OFFER: [Codec<'static>; 7] = [
   codec("opus", "audio", 1),
   codec("AV1", "video", 2),
   codec("H265", "video", 3),
   codec("H264", "video", 4),
   codec("VP8", "video", 5),
   codec("VP9", "video", 6),
   codec("rtx", "video", 7),
];

/// The codecs of `OFFER` Discord may still encode, or `None` for its own list.
fn encodes() -> Option<Vec<&'static str>> {
   let picks = select(&OFFER)?;
   let order: Vec<usize> = picks.iter().map(|pick| pick.index).collect();
   assert_eq!(order, [0, 1, 2, 3, 4, 5, 6], "every decoder stays, in order");
   Some(
      picks
         .iter()
         .filter(|pick| pick.encode != Some(false))
         .map(|pick| OFFER[pick.index].name)
         .collect(),
   )
}

scenario!(leaves_discords_list_alone_by_default, |app| {
   assert_eq!(encodes(), None);
   app.restart();
   assert_eq!(encodes(), None);
});

/// What stays of `OFFER` with the `KEYS` in `mask` switched on.
fn left(mask: usize) -> Option<Vec<&'static str>> {
   (mask != 0).then(|| {
      OFFER
         .iter()
         .map(|codec| codec.name)
         .filter(|name| {
            KEYS
               .iter()
               .position(|(known, _)| known == name)
               .is_none_or(|bit| mask & (1 << bit) == 0)
         })
         .collect()
   })
}

scenario!(disables_any_combination, |app| {
   let mut on = 0;
   for mask in (1..1 << KEYS.len()).chain([0]) {
      for (bit, (_, key)) in KEYS.into_iter().enumerate() {
         if (mask ^ on) & (1 << bit) != 0 {
            app.setting(key).switch(mask & (1 << bit) != 0);
         }
      }
      on = mask;
      assert_eq!(encodes(), left(mask), "{mask:05b}");
   }
});

scenario!(stays_disabled_after_a_restart, |app| {
   app.setting("disableAv1Codec").switch(true);
   app.setting("disableH265Codec").switch(true);
   assert_eq!(encodes(), left(0b00011));
   app.restart();
   assert_eq!(encodes(), left(0b00011));
});

scenario!(combines_with_a_preferred_codec, |app| {
   app.setting("disableAv1Codec").switch(true);
   let Ok(Holding::StreamCodecs(preferred)) =
      codecs::take("H264:VP8:auto:false".parse().unwrap())
   else {
      panic!("the preference is held")
   };
   let picks = select(&OFFER).unwrap();
   let encode = |name| {
      picks
         .iter()
         .find(|pick| OFFER[pick.index].name == name)
         .and_then(|pick| pick.encode)
   };
   assert_eq!(encode("AV1"), Some(false));
   assert_ne!(encode("H264"), Some(false));
   codecs::release(preferred);
   assert_eq!(encodes(), left(0b00001));
});
