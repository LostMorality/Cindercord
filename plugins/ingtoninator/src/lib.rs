//! Port of Equicord's Ingtoninator by zyqunix and BioTomateDE.
//! https://github.com/Equicord/Equicord/tree/main/src/equicordplugins/ingtoninator

use std::cell::{
   Cell,
   RefCell,
};

use exports::sunbird::plugin::{
   messages_handler::Verdict,
   ui_handler::Event,
};
use sunbird::plugin::{
   host::now,
   log::{
      Level,
      write,
   },
   messages::{
      SendHook,
      hook_send,
   },
   regex::{
      Pattern,
      PatternFlags,
   },
   settings,
   types::{
      Icon,
      Place,
   },
   ui::{
      Button,
      ButtonStyle,
      Component,
      Mounted,
      Node,
      UiError,
      mount,
   },
};
use sunbird_sdk::Slot;

macro_rules! leaf {
   ($fill:literal) => {
      concat!(
         r##"<svg width="20" height="20" xmlns="http://www.w3.org/2000/svg" viewBox="0 0 256 256">"##,
         r##"<path transform="translate(351 -153)" "##,
         $fill,
         r##" d=""##,
         r##"M-177.7,334.5c6.3-2.3,12.6-5.2,19.8-8.6c31.9-16.4,51.7-41.7,51.7-41.7s-32.5,0.6-64.4"##,
         r##",17 c-4,1.7-7.5,4-10.9,5.7c5.7-7.5,12.1-16.4,18.7-25c25-37.1,31.3-77.3,31.3-77.3s-34"##,
         r##".8,21-59.2,58.6c-5.2,7.5-9.8,14.9-13.8,22.7 c1.1-10.3,1.1-22.1,1.1-33.6c0-50-19.8-91"##,
         r##".1-19.8-91.1s-19.8,40.5-19.8,91.1c0,12.1,0.6,23.3,1.1,33.6c-4-7.5-8.6-14.9-13.8-22.7"##,
         r##" c-25-37.1-59.2-58.6-59.2-58.6s6.3,40,31.3,77.3c6.3,9.2,12.1,17.5,18.7,25c-3.4-2.3-7"##,
         r##".5-4-10.9-5.7c-31.9-16.4-64.4-17-64.4-17 s19.8,25.6,51.7,41.7c6.9,3.4,13.2,6.3,19.8,"##,
         r##"8.6c-4,0.6-8,1.1-12.1,2.3c-30.5,6.4-53.2,23.9-53.2,23.9s27.3,7.5,58.6,1.1 c9.8-2.3,1"##,
         r##"9.8-4.6,27.3-7.5c-1.1,1.1,15.8-8.6,21.6-14.4v60.4h8.6v-61.8c6.3,6.3,22.7,16.4,22.1,1"##,
         r##"4.9c8,2.9,17.5,5.2,27.3,7.5 c30.8,6.3,58.6-1.1,58.6-1.1s-22.1-17.5-53.4-23.8C-169.6,"##,
         r##"335.7-173.7,335.1-177.7,334.5z"##,
         r##""/></svg>"##,
      )
   };
}

const ENABLED: &str = leaf!(r##"fill="currentColor""##);
const DISABLED: &str = leaf!(r##"class="status-danger" fill="#f23f43""##);

const IS_ENABLED: &str = "isEnabled";

#[derive(sunbird_sdk::Settings)]
struct Options {
   #[setting(
      key = "showIcon",
      title = "Show Icon",
      description = "Show a button to toggle the Ingtoninator plugin",
      default = true
   )]
   show_icon:  bool,
   #[setting(
      key = "isEnabled",
      title = "Is Enabled",
      description = "Enable or disable the Ingtoninator",
      default = true
   )]
   is_enabled: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Send,
   Button,
}

struct Patterns {
   link: Pattern,
   word: Pattern,
}

thread_local! {
   static SEED: Cell<u64> = const { Cell::new(0) };
   static SEND: RefCell<Option<SendHook>> = const { RefCell::new(None) };
   static BUTTON: RefCell<Option<(Mounted, Node)>> = const { RefCell::new(None) };
   static PATTERNS: RefCell<Option<Patterns>> = const { RefCell::new(None) };
}

/// A number below `end`, from SplitMix64.
fn random(end: usize) -> usize {
   let seed = SEED.get().wrapping_add(0x9E37_79B9_7F4A_7C15);
   SEED.set(seed);
   let mut mixed = (seed ^ (seed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
   mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
   mixed ^= mixed >> 31;
   usize::try_from(mixed % u64::try_from(end.max(1)).unwrap_or(1)).unwrap_or(0)
}

fn is_legal(word: &str) -> bool {
   word != "i"
      && word != "I"
      && !word
         .chars()
         .next_back()
         .is_some_and(|last| matches!(last.to_ascii_lowercase(), 'a' | 'e' | 'o' | 'u' | 'y'))
}

/// A random legal word of `text`: where it starts and ends.
fn choose(text: &str) -> Option<(usize, usize)> {
   PATTERNS.with_borrow(|patterns| {
      let patterns = patterns.as_ref()?;
      let spans = |pattern: &Pattern| {
         pattern
            .find(text)
            .into_iter()
            .filter_map(|found| {
               Some((
                  usize::try_from(found.whole.start).ok()?,
                  usize::try_from(found.whole.end).ok()?,
               ))
            })
            .collect::<Vec<_>>()
      };
      let links = spans(&patterns.link);
      let mut words = spans(&patterns.word);
      words.retain(|&(start, end)| {
         !links.iter().any(|&(from, to)| (from..to).contains(&start))
            && text.get(start..end).is_some_and(is_legal)
      });
      words.get(random(words.len())).copied()
   })
}

fn ington(upper: &str) -> &'static str {
   [
      ("INGTON", ""),
      ("INGTO", "N"),
      ("INGT", "ON"),
      ("ING", "TON"),
      ("IN", "GTON"),
      ("I", "NGTON"),
   ]
   .into_iter()
   .find(|(end, _)| upper.ends_with(end))
   .map_or("INGTON", |(_, rest)| rest)
}

/// Whether `text` is an edit like `s/old/new`, which Discord takes before any
/// plugin.
fn is_sed(text: &str) -> bool {
   let mut rest = text.chars();
   rest.next() == Some('s')
      && rest
         .next()
         .is_some_and(|mark| "/|$#@!".contains(mark) && rest.as_str().contains(mark))
}

fn suffixed(text: &str) -> Option<String> {
   if is_sed(text) {
      return None;
   }
   let (start, end) = choose(text)?;
   let word = text.get(start..end)?;
   let upper = word.to_uppercase();
   let ending = ington(&upper);
   if ending.is_empty() {
      return None;
   }
   let ending = if word == upper {
      ending.to_owned()
   } else {
      ending.to_ascii_lowercase()
   };
   Some(format!("{}{ending}{}", &text[..end], &text[end..]))
}

fn button(enabled: bool) -> Component {
   let (label, icon) = if enabled {
      ("Ingtoninator Enabled", ENABLED)
   } else {
      ("Ingtoninator Disabled", DISABLED)
   };
   Component::Button(Button {
      label:    label.to_owned(),
      icon:     Some(Icon::Svg(icon.to_owned())),
      style:    ButtonStyle::Icon,
      active:   false,
      disabled: false,
   })
}

fn show_button(options: &Options) {
   drop(BUTTON.take());
   if !options.show_icon {
      return;
   }
   let made = Node::create(Hook::Button.into(), &button(options.is_enabled))
      .and_then(|node| Ok::<_, UiError>((mount(Slot::ComposerActions.name(), &node)?, node)));
   match made {
      Ok(made) => BUTTON.set(Some(made)),
      Err(err) => write(Level::Warn, &format!("no chat bar button: {}", err.name())),
   }
}

struct Ingtoninator;

#[sunbird_sdk::plugin(
   tags: Hook,
   settings: Options,
   grants: [messages],
   description: "Suffixes 'ington' to a random word in your message",
   version: "1.0.0",
   min_sunbird: "2026.12.24.1700",
   author: "zyqunix, BioTomateDE",
)]
impl Plugin for Ingtoninator {
   async fn init() -> Result<(), String> {
      SEED.set(now());
      PATTERNS.set(Some(Patterns {
         link: Pattern::parse(r"https?:\/\/[^\s]+\.[^\s]+", PatternFlags::GLOBAL)?,
         word: Pattern::parse(r"[\p{L}]+", PatternFlags::GLOBAL | PatternFlags::UNICODE)?,
      }));
      SEND.set(Some(hook_send(Hook::Send.into())));
      show_button(&Options::load());
      Ok(())
   }

   fn send(_tag: Hook, text: String, _place: Place) -> Verdict {
      if !Options::load().is_enabled {
         return Verdict::Keep;
      }
      suffixed(&text).map_or(Verdict::Keep, Verdict::Replace)
   }

   async fn setting_changed(key: OptionsKey, options: Options) {
      match key {
         OptionsKey::ShowIcon => show_button(&options),
         OptionsKey::IsEnabled => {
            BUTTON.with_borrow(|shown| {
               if let Some((_, node)) = shown {
                  let _ = node.update(&button(options.is_enabled));
               }
            });
         },
      }
   }

   async fn ui_event(_tag: Hook, event: Event, _place: Place) {
      if matches!(event, Event::Press) {
         let enabled = Options::load().is_enabled;
         settings::set(IS_ENABLED, &settings::Value::Switch(!enabled));
      }
   }
}
