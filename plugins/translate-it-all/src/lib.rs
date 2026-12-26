use std::{
   cell::{
      Cell,
      RefCell,
   },
   collections::{
      BTreeMap,
      HashMap,
      VecDeque,
   },
   rc::Rc,
};

use sunbird::plugin::{
   entities::{
      Message,
      MessageFlags,
   },
   gateway::{
      Filter,
      Payload,
      Subscription,
      subscribe,
   },
   host::{
      defer,
      now,
      running_on,
   },
   http::{
      Method,
      Request,
      fetch,
   },
   json::Value as Json,
   log::{
      Level,
      write,
   },
   regex::{
      Pattern,
      PatternFlags,
   },
   settings::{
      self,
      Field,
      FieldKind,
      Kind,
      Select,
      SwitchSpec,
      Value,
      define_page,
      get,
   },
   surfaces::{
      Listener,
      call,
      listen,
   },
   types::{
      Icon,
      Platform,
   },
   ui::{
      Action,
      Choice,
      ClickSpot,
      Decorator,
      Glyph,
      GlyphArt,
      HoverAction,
      HoverButton,
      MenuSide,
      MessageAction,
      Mounted,
      Piece,
      Rendered,
      add_hover_button,
      add_message_action,
      add_message_click,
      clicked_on,
      decorate,
   },
};
use sunbird_sdk::{
   Decoration,
   DecorationPart,
   DecorationParts,
   DecorationsOp,
   Detail,
   Event,
   MenuRow,
   MenusKind,
   PieceDetail,
   SettingsPagesOp,
   Surface,
   ToJson as _,
};

#[derive(Clone, Copy, PartialEq, Eq, sunbird_sdk::Tag)]
enum Hook {
   Translate,
   Hide,
   Notes,
   Updates,
   /// The hover bar's Translate button.
   Hover,
   /// Rows on the search result menu.
   SearchRows,
   /// Presses on those rows.
   SearchPressed,
   /// Rows on the message menu, placed after Copy Text.
   MessageRows,
   /// Presses on those rows.
   MessagePressed,
   /// A click on a translation.
   Dismiss,
}

/// The original's icon, for the hover bar and in front of a translation.
const ICON: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 96 960 960" fill="currentColor"><path d="m475 976 181-480h82l186 480h-87l-41-126H604l-47 126h-82Zm151-196h142l-70-194h-2l-70 194Zm-466 76-55-55 204-204q-38-44-67.5-88.5T190 416h87q17 33 37.5 62.5T361 539q45-47 75-97.5T487 336H40v-80h280v-80h80v80h280v80H567q-22 69-58.5 135.5T419 598l98 99-30 81-127-122-200 200Z"/><path d="M830.17 136.44c-11.55 0-20.84 8.71-20.84 19.53v66.22h-66.22c-10.82 0-19.53 9.29-19.53 20.84s8.71 20.84 19.53 20.84h66.22v66.22c0 10.82 9.3 19.53 20.84 19.53s20.84-8.71 20.84-19.53v-66.22h66.22c10.82 0 19.53-9.3 19.53-20.84s-8.71-20.84-19.53-20.84h-66.22v-66.22c0-10.82-9.29-19.53-20.84-19.53Z"/></svg>"#;

/// The Translate row's id, on the message and search result menus.
const SEARCH_ROW: &str = "translate";
/// Ahead of other plugins' rows, for a host that cannot place the row after
/// Copy Text.
const TRANSLATE_PRIORITY: i32 = -100;
/// The id Discord gives its Copy Text row, which the original's row follows.
const COPY_TEXT: &str = "copy-text";
/// The row's icon on phones, whose menus only draw Discord's own.
const ROW_ICON: &str = "Language";

const LANGUAGES: &[(&str, &str)] = &[
   ("auto", "Detect language"),
   ("af", "Afrikaans"),
   ("sq", "Albanian"),
   ("am", "Amharic"),
   ("ar", "Arabic"),
   ("hy", "Armenian"),
   ("as", "Assamese"),
   ("ay", "Aymara"),
   ("az", "Azerbaijani"),
   ("bm", "Bambara"),
   ("eu", "Basque"),
   ("be", "Belarusian"),
   ("bn", "Bengali"),
   ("bho", "Bhojpuri"),
   ("bs", "Bosnian"),
   ("bg", "Bulgarian"),
   ("ca", "Catalan"),
   ("ceb", "Cebuano"),
   ("ny", "Chichewa"),
   ("zh-CN", "Chinese (Simplified)"),
   ("zh-TW", "Chinese (Traditional)"),
   ("co", "Corsican"),
   ("hr", "Croatian"),
   ("cs", "Czech"),
   ("da", "Danish"),
   ("dv", "Dhivehi"),
   ("doi", "Dogri"),
   ("nl", "Dutch"),
   ("en", "English"),
   ("eo", "Esperanto"),
   ("et", "Estonian"),
   ("ee", "Ewe"),
   ("tl", "Filipino"),
   ("tp", "Toki Pona"),
   ("sh", "Shavian"),
   ("fi", "Finnish"),
   ("fr", "French"),
   ("fy", "Frisian"),
   ("gl", "Galician"),
   ("ka", "Georgian"),
   ("de", "German"),
   ("el", "Greek"),
   ("gn", "Guarani"),
   ("gu", "Gujarati"),
   ("ht", "Haitian Creole"),
   ("ha", "Hausa"),
   ("haw", "Hawaiian"),
   ("iw", "Hebrew"),
   ("hi", "Hindi"),
   ("hmn", "Hmong"),
   ("hu", "Hungarian"),
   ("is", "Icelandic"),
   ("ig", "Igbo"),
   ("ilo", "Ilocano"),
   ("id", "Indonesian"),
   ("ga", "Irish"),
   ("it", "Italian"),
   ("ja", "Japanese"),
   ("jw", "Javanese"),
   ("kn", "Kannada"),
   ("kk", "Kazakh"),
   ("km", "Khmer"),
   ("rw", "Kinyarwanda"),
   ("gom", "Konkani"),
   ("ko", "Korean"),
   ("kri", "Krio"),
   ("ku", "Kurdish (Kurmanji)"),
   ("ckb", "Kurdish (Sorani)"),
   ("ky", "Kyrgyz"),
   ("lo", "Lao"),
   ("la", "Latin"),
   ("lv", "Latvian"),
   ("ln", "Lingala"),
   ("lt", "Lithuanian"),
   ("lg", "Luganda"),
   ("lb", "Luxembourgish"),
   ("mk", "Macedonian"),
   ("mai", "Maithili"),
   ("mg", "Malagasy"),
   ("ms", "Malay"),
   ("ml", "Malayalam"),
   ("mt", "Maltese"),
   ("mi", "Maori"),
   ("mr", "Marathi"),
   ("mni-Mtei", "Meiteilon (Manipuri)"),
   ("lus", "Mizo"),
   ("mn", "Mongolian"),
   ("my", "Myanmar (Burmese)"),
   ("ne", "Nepali"),
   ("no", "Norwegian"),
   ("or", "Odia (Oriya)"),
   ("om", "Oromo"),
   ("ps", "Pashto"),
   ("fa", "Persian"),
   ("pl", "Polish"),
   ("pt", "Portuguese"),
   ("pa", "Punjabi"),
   ("qu", "Quechua"),
   ("ro", "Romanian"),
   ("ru", "Russian"),
   ("sm", "Samoan"),
   ("sa", "Sanskrit"),
   ("gd", "Scots Gaelic"),
   ("nso", "Sepedi"),
   ("sr", "Serbian"),
   ("st", "Sesotho"),
   ("sn", "Shona"),
   ("sd", "Sindhi"),
   ("si", "Sinhala"),
   ("sk", "Slovak"),
   ("sl", "Slovenian"),
   ("so", "Somali"),
   ("es", "Spanish"),
   ("su", "Sundanese"),
   ("sw", "Swahili"),
   ("sv", "Swedish"),
   ("tg", "Tajik"),
   ("ta", "Tamil"),
   ("tt", "Tatar"),
   ("te", "Telugu"),
   ("th", "Thai"),
   ("ti", "Tigrinya"),
   ("ts", "Tsonga"),
   ("tr", "Turkish"),
   ("tk", "Turkmen"),
   ("ak", "Twi"),
   ("uk", "Ukrainian"),
   ("ur", "Urdu"),
   ("ug", "Uyghur"),
   ("uz", "Uzbek"),
   ("vi", "Vietnamese"),
   ("cy", "Welsh"),
   ("xh", "Xhosa"),
   ("yi", "Yiddish"),
   ("yo", "Yoruba"),
   ("zu", "Zulu"),
];

/// The English names of languages a translator can detect that aren't listed
/// above.
const DETECTED: &[(&str, &str)] = &[
   ("aa", "Afar"),
   ("ab", "Abkhazian"),
   ("ace", "Acehnese"),
   ("av", "Avaric"),
   ("awa", "Awadhi"),
   ("ba", "Bashkir"),
   ("bal", "Baluchi"),
   ("ban", "Balinese"),
   ("bbc", "Batak Toba"),
   ("bem", "Bemba"),
   ("bew", "Betawi"),
   ("bik", "Bikol"),
   ("bo", "Tibetan"),
   ("br", "Breton"),
   ("bua", "Buriat"),
   ("ce", "Chechen"),
   ("cgg", "Chiga"),
   ("ch", "Chamorro"),
   ("chk", "Chuukese"),
   ("chm", "Mari"),
   ("crh", "Crimean Tatar"),
   ("cv", "Chuvash"),
   ("din", "Dinka"),
   ("dyu", "Dyula"),
   ("dz", "Dzongkha"),
   ("ff", "Fula"),
   ("fj", "Fijian"),
   ("fo", "Faroese"),
   ("fon", "Fon"),
   ("fur", "Friulian"),
   ("gaa", "Ga"),
   ("he", "Hebrew"),
   ("hil", "Hiligaynon"),
   ("iba", "Iban"),
   ("iu", "Inuktitut"),
   ("jam", "Jamaican Creole English"),
   ("jv", "Javanese"),
   ("kac", "Kachin"),
   ("kg", "Kongo"),
   ("kha", "Khasi"),
   ("kl", "Kalaallisut"),
   ("kr", "Kanuri"),
   ("kv", "Komi"),
   ("li", "Limburgish"),
   ("lij", "Ligurian"),
   ("lmo", "Lombard"),
   ("ltg", "Latgalian"),
   ("luo", "Luo"),
   ("mad", "Madurese"),
   ("mak", "Makasar"),
   ("mfe", "Morisyen"),
   ("mh", "Marshallese"),
   ("mhr", "Mari"),
   ("mrj", "Western Mari"),
   ("new", "Newari"),
   ("nqo", "N’Ko"),
   ("nr", "South Ndebele"),
   ("nus", "Nuer"),
   ("oc", "Occitan"),
   ("os", "Ossetic"),
   ("pag", "Pangasinan"),
   ("pam", "Pampanga"),
   ("pap", "Papiamento"),
   ("rn", "Rundi"),
   ("rom", "Romany"),
   ("sah", "Yakut"),
   ("scn", "Sicilian"),
   ("se", "Northern Sami"),
   ("sg", "Sango"),
   ("shn", "Shan"),
   ("ss", "Swati"),
   ("sus", "Susu"),
   ("szl", "Silesian"),
   ("tcy", "Tulu"),
   ("tet", "Tetum"),
   ("tiv", "Tiv"),
   ("tn", "Tswana"),
   ("to", "Tongan"),
   ("tok", "Toki Pona"),
   ("tum", "Tumbuka"),
   ("ty", "Tahitian"),
   ("tyv", "Tuvinian"),
   ("udm", "Udmurt"),
   ("ve", "Venda"),
   ("vec", "Venetian"),
   ("war", "Waray"),
   ("wo", "Wolof"),
   ("yue", "Cantonese"),
   ("zap", "Zapotec"),
   ("zh", "Chinese"),
];

const YANDEX_API: &str = "https://translate.yandex.net/api/v1/tr.json/translate";
const TOKI_API: &str = "https://aiapi.serversmp.xyz/toki";
const SHAVIAN_DICT: &str = "https://raw.githubusercontent.com/ForkPrince/TranslatePlus/322199d5fdb1a9506591c9f4a2826338b5d67e38/shavian.json";
const SITELEN_DICT: &str = "https://raw.githubusercontent.com/ForkPrince/TranslatePlus/5ca152b134ea11433971f21b2ef8d556d4306717/sitelen-pona.json";

/// Yandex codes in Google's form where they differ. Yandex `zh` is Simplified
/// only.
const TO_YANDEX: [(&str, &str); 3] = [("zh-CN", "zh"), ("iw", "he"), ("jw", "jv")];

/// Target codes Yandex accepts, in Yandex form.
const YANDEX_TARGETS: &[&str] = &[
   "af", "am", "ar", "az", "be", "bg", "bn", "bs", "ca", "ceb", "cs", "cy", "da", "de", "el", "en",
   "eo", "es", "et", "eu", "fa", "fi", "fr", "ga", "gd", "gl", "gu", "he", "hi", "hr", "ht", "hu",
   "hy", "id", "is", "it", "ja", "jv", "ka", "kk", "km", "kn", "ko", "ky", "la", "lb", "lo", "lt",
   "lv", "mg", "mi", "mk", "ml", "mn", "mr", "ms", "mt", "my", "ne", "nl", "no", "pa", "pl", "pt",
   "ro", "ru", "si", "sk", "sl", "sq", "sr", "su", "sv", "sw", "ta", "te", "tg", "th", "tl", "tr",
   "tt", "uk", "ur", "uz", "vi", "xh", "yi", "zh", "zu",
];

const TOKI_WORDS: &[&str] = &[
   "leko",
   "weka",
   "pan",
   "lete",
   "linja",
   "lipu",
   "suli",
   "nimi",
   "akesi",
   "misikeke",
   "selo",
   "ike",
   "sijelo",
   "sona",
   "lili",
   "pimeja",
   "ante",
   "jo",
   "loje",
   "telo",
   "walo",
   "kijetesantakalu",
   "kasi",
   "waso",
   "wile",
   "utala",
   "lukin",
   "sina",
   "lape",
   "ma",
   "pilin",
   "jasima",
   "la",
   "olin",
   "pipi",
   "meso",
   "lawa",
   "pi",
   "pakala",
   "oko",
   "tan",
   "ken",
   "jaki",
   "unpa",
   "esun",
   "seme",
   "sitelen",
   "len",
   "kule",
   "soko",
   "open",
   "ala",
   "tenpo",
   "lon",
   "sinpin",
   "pini",
   "kokosila",
   "mama",
   "musi",
   "monsi",
   "mewika",
   "taso",
   "ona",
   "mun",
   "kiwen",
   "tomo",
   "mute",
   "mi",
   "nena",
   "palisa",
   "meli",
   "laso",
   "wawa",
   "ale",
   "kipisi",
   "kulupu",
   "ilo",
   "lupa",
   "nanpa",
   "en",
   "mu",
   "jelo",
   "kili",
   "tonsi",
   "moku",
   "ni",
   "kama",
   "pu",
   "poki",
   "monsuta",
   "sin",
   "lasina",
   "poka",
   "soweli",
   "sewi",
   "elena",
   "epiku",
   "moli",
   "pona",
   "lanpan",
   "alasa",
   "anu",
   "kute",
   "uta",
   "luka",
   "suno",
   "sama",
   "awen",
   "namako",
   "suwi",
   "noka",
   "seli",
   "mije",
   "sike",
   "jan",
   "pali",
   "tawa",
   "inli",
   "nasa",
   "mani",
   "wan",
   "insa",
   "nijon",
   "nasin",
   "kalama",
   "ijo",
   "toki",
   "anpa",
   "kala",
   "kepeken",
   "ko",
   "kon",
   "pana",
   "tu",
   "supa",
   "kin",
   "usawi",
   "yupekosi",
   "li",
   "e",
   "a",
   "o",
];

/// Words other languages use too ("mi casa en la playa", "open it"), so they
/// prove nothing alone.
const SHARED_WORDS: &[&str] = &[
   "la", "en", "mi", "ma", "ni", "pan", "open", "ken", "mama", "sin", "tan", "jan", "len", "e",
   "a", "o",
];

const PUNCTUATION: [(char, &str); 12] = [
   ('"', "\""),
   ('«', "\""),
   ('»', "\""),
   (',', ","),
   ('!', "!"),
   ('?', "?"),
   ('.', "."),
   ('(', "("),
   (')', ")"),
   ('/', "/"),
   (';', ";"),
   (':', ":"),
];

/// Google takes the text in the URL and rejects long URLs, so long messages go
/// in parts.
const GOOGLE_MAX_ENCODED: usize = 6000;
const MAX_ENTRIES: usize = 200;
/// The original's word that takes a translation away. Markup draws a link's
/// label in the link color and opens nothing.
const DISMISS: &str = "[Dismiss](https://discord.com)";
/// What Dismiss reports a press as, where it is a piece of its own.
const DISMISSED: &str = "dismiss";
const FAILED: &str = "Translation failed due to an error.";

#[derive(Clone)]
struct Translation {
   src:   String,
   text:  String,
   error: bool,
}

impl Translation {
   fn failed(text: &str) -> Self {
      Self {
         src:   String::new(),
         text:  text.to_owned(),
         error: true,
      }
   }
}

struct Entry {
   source:      String,
   /// Tells a running request whether it was dismissed or started again.
   generation:  u64,
   translation: Option<Translation>,
}

#[derive(Default)]
struct Entries {
   map:   HashMap<u64, Entry>,
   order: VecDeque<u64>,
}

impl Entries {
   fn insert(&mut self, id: u64, entry: Entry) -> Option<u64> {
      self.order.retain(|key| *key != id);
      self.order.push_back(id);
      self.map.insert(id, entry);
      if self.order.len() > MAX_ENTRIES {
         let oldest = self.order.pop_front()?;
         self.map.remove(&oldest);
         return Some(oldest);
      }
      None
   }

   fn remove(&mut self, id: u64) -> bool {
      self.order.retain(|key| *key != id);
      self.map.remove(&id).is_some()
   }
}

type Dictionary = Rc<BTreeMap<String, String>>;

#[derive(sunbird_sdk::FromJson)]
struct GoogleSentence {
   trans: Option<String>,
}

#[derive(sunbird_sdk::FromJson)]
struct GoogleReply {
   src:       Option<String>,
   sentences: Option<Vec<GoogleSentence>>,
}

#[derive(sunbird_sdk::FromJson)]
struct YandexReply {
   code:    Option<f64>,
   lang:    Option<String>,
   text:    Option<Vec<String>>,
   message: Option<String>,
}

#[derive(sunbird_sdk::FromJson)]
struct TokiReply {
   translation: Option<Vec<String>>,
}

#[derive(sunbird_sdk::ToJson)]
struct TokiBody {
   text:   String,
   src:    String,
   target: String,
}

thread_local! {
   static ENTRIES: RefCell<Entries> = RefCell::new(Entries::default());
   static GENERATION: Cell<u64> = const { Cell::new(0) };
   static DICTIONARIES: RefCell<HashMap<&'static str, Dictionary>> = RefCell::new(HashMap::new());
   static UCID: RefCell<String> = const { RefCell::new(String::new()) };
   static DECORATOR: RefCell<Option<Decorator>> = const { RefCell::new(None) };
   static ACTIONS: RefCell<Vec<Action>> = const { RefCell::new(Vec::new()) };
   static HOOKS: RefCell<Option<Subscription>> = const { RefCell::new(None) };
   /// Whether a click on a translation dismisses it. Without it the message
   /// menu has a row for that.
   static CLICKS: RefCell<Option<Mounted>> = const { RefCell::new(None) };
   /// Whether translations draw as Discord markup.
   static MARKUP: Cell<bool> = const { Cell::new(false) };
   /// Whether they draw in pieces, with Dismiss pressable on its own.
   static PIECES: Cell<bool> = const { Cell::new(false) };
   static HOVER: RefCell<Option<HoverAction>> = const { RefCell::new(None) };
   static LISTENERS: RefCell<Vec<Listener>> = const { RefCell::new(Vec::new()) };
}

fn switch(key: &str, default: bool) -> bool {
   match get(key) {
      Value::Switch(on) => on,
      _ => default,
   }
}

fn target() -> String {
   match get("target") {
      Value::Text(code) if LANGUAGES.iter().any(|(known, _)| *known == code) => code,
      _ => "en".to_owned(),
   }
}

/// The settings page, with a note under a target Yandex lacks while Yandex is
/// on.
fn define_settings() {
   let field = |key: &str, title: &str, description: &str, kind: FieldKind| {
      Field {
         key: key.to_owned(),
         title: title.to_owned(),
         description: Some(description.to_owned()),
         kind,
      }
   };
   let switch_field = |key: &str, title: &str, description: &str, default: bool| {
      field(
         key,
         title,
         description,
         FieldKind::Basic(Kind::Switch(SwitchSpec {
            default,
            holds: None,
         })),
      )
   };
   let options = LANGUAGES
      .iter()
      .filter(|(code, _)| !matches!(*code, "auto" | "tp" | "sh"))
      .map(|(code, name)| {
         settings::Choice {
            value: (*code).to_owned(),
            label: (*name).to_owned(),
         }
      })
      .collect();
   let searched = call(
      Surface::SettingsPages.name(),
      SettingsPagesOp::StyleFields.name(),
      r#"{"fields":{"target":{"search":true,"placeholder":"Select a language"}}}"#,
   )
   .is_ok();
   let mut fields = vec![
      field(
         "target",
         "Target Language",
         if searched {
            "The language messages get translated into. Clear the box, then type to search."
         } else {
            "The language messages get translated into."
         },
         FieldKind::Basic(Kind::Select(Select {
            options,
            default: "en".to_owned(),
         })),
      ),
      switch_field(
         "yandex",
         "Use Yandex Translate",
         "Use Yandex Translate instead of Google Translate. Free, no account or API key needed.",
         false,
      ),
      switch_field(
         "toki",
         "Toki Pona",
         "Detect Toki Pona and translate it with a Toki Pona translator.",
         true,
      ),
      switch_field(
         "sitelen",
         "Sitelen Pona",
         "Read Sitelen Pona glyphs as Toki Pona and translate them.",
         true,
      ),
      switch_field(
         "shavian",
         "Shavian",
         "Turn Shavian script into English, then translate it if needed.",
         true,
      ),
   ];
   // Saved values read only once the page has their settings.
   define_page(&fields);
   let target = target();
   if switch("yandex", false) && !yandex_supports(&target) {
      let note = format!(
         "Yandex Translate has no {}, so Google Translate is used for this language.",
         language_name(&target)
      );
      fields.insert(1, field("googleNote", "", &note, FieldKind::Notice(false)));
      define_page(&fields);
   }
}

fn language_name(code: &str) -> String {
   LANGUAGES
      .iter()
      .chain(DETECTED)
      .find(|(known, _)| *known == code)
      .map_or_else(|| code.to_owned(), |(_, name)| (*name).to_owned())
}

fn url_encode(value: &str) -> String {
   let mut out = String::with_capacity(value.len());
   for byte in value.bytes() {
      match byte {
         b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
            out.push(char::from(byte));
         },
         _ => {
            const HEX: &[u8; 16] = b"0123456789ABCDEF";
            out.push('%');
            out.push(char::from(HEX[usize::from(byte >> 4)]));
            out.push(char::from(HEX[usize::from(byte & 15)]));
         },
      }
   }
   out
}

fn query(pairs: &[(&str, &str)]) -> String {
   pairs
      .iter()
      .map(|(name, value)| format!("{name}={}", url_encode(value)))
      .collect::<Vec<_>>()
      .join("&")
}

fn pattern(source: &str, flags: PatternFlags) -> Option<Pattern> {
   match Pattern::parse(source, flags) {
      Ok(pattern) => Some(pattern),
      Err(err) => {
         write(Level::Error, &format!("bad pattern {source}: {err}"));
         None
      },
   }
}

fn replace_all(text: &str, source: &str, flags: PatternFlags, with: &str) -> String {
   pattern(source, flags | PatternFlags::GLOBAL)
      .map_or_else(|| text.to_owned(), |pattern| pattern.replace(text, with))
}

/// Rebuilds `text` with each match of `source` swapped for what `with` makes of
/// it and its first group.
fn replace_with(
   text: &str,
   source: &str,
   flags: PatternFlags,
   mut with: impl FnMut(&str, Option<&str>) -> String,
) -> String {
   let Some(pattern) = pattern(source, flags | PatternFlags::GLOBAL) else {
      return text.to_owned();
   };
   let mut out = String::with_capacity(text.len());
   let mut at = 0;
   for found in pattern.find(text) {
      let (start, end) = (found.whole.start as usize, found.whole.end as usize);
      let (Some(whole), Some(before)) = (text.get(start..end), text.get(at..start)) else {
         continue;
      };
      let group = found
         .groups
         .first()
         .copied()
         .flatten()
         .and_then(|span| text.get(span.start as usize..span.end as usize));
      out.push_str(before);
      out.push_str(&with(whole, group));
      at = end;
   }
   out.push_str(text.get(at..).unwrap_or_default());
   out
}

async fn fetch_json(request: Request) -> Result<Json, String> {
   let host = request
      .url
      .split("//")
      .nth(1)
      .and_then(|rest| rest.split('/').next())
      .unwrap_or_default()
      .to_owned();
   let response = fetch(request).await.map_err(String::from)?;
   if !(200..300).contains(&response.status) {
      return Err(format!("{host} answered {}", response.status));
   }
   Json::parse(&String::from_utf8_lossy(&response.body))
      .ok_or_else(|| format!("{host} answered something that is not JSON"))
}

fn get_request(url: String) -> Request {
   Request {
      method: Method::Get,
      url,
      headers: Vec::new(),
      body: None,
   }
}

/// The dictionaries are large (Shavian is about 3.7 MB), so each is fetched
/// once per session.
async fn dictionary(url: &'static str) -> Result<Dictionary, String> {
   if let Some(found) = DICTIONARIES.with_borrow(|map| map.get(url).cloned()) {
      return Ok(found);
   }
   let json = fetch_json(get_request(url.to_owned())).await?;
   let map = Rc::new(
      json
         .entries()
         .into_iter()
         .filter_map(|(key, value)| Some((key, value.text()?)))
         .collect::<BTreeMap<_, _>>(),
   );
   DICTIONARIES.with_borrow_mut(|cache| cache.insert(url, Rc::clone(&map)));
   Ok(map)
}

fn is_toki_pona(text: &str) -> bool {
   let (mut hits, mut distinctive, mut misses, mut after_toki) = (0usize, 0usize, 0usize, false);
   let words = text
      .split(|c: char| !c.is_alphabetic())
      .filter(|word| !word.is_empty());
   for word in words {
      let lower = word.to_lowercase();
      if TOKI_WORDS.contains(&lower.as_str()) {
         hits += 1;
         if !SHARED_WORDS.contains(&lower.as_str()) {
            distinctive += 1;
         }
         after_toki = true;
         continue;
      }
      let mut chars = word.chars();
      let named = chars.next().is_some_and(char::is_uppercase)
         && chars.next().is_some_and(char::is_lowercase);
      // Names are capitalised and follow a head word (jan Sonja, ma Kanata),
      // and count as neither. The head word keeps English like "Learning Toki
      // Pona" out.
      if after_toki && named {
         continue;
      }
      misses += 1;
      after_toki = false;
   }
   hits >= 2 && hits * 5 >= (hits + misses) * 4 && distinctive * 3 >= hits
}

fn is_sitelen(text: &str) -> bool {
   text
      .chars()
      .any(|c| matches!(u32::from(c), 0xF1900..=0xF1988 | 0xF1990..=0xF199D | 0xF19A0..=0xF19A3))
}

fn is_shavian(text: &str) -> bool {
   text
      .chars()
      .any(|c| (0x10450..=0x1047F).contains(&u32::from(c)))
}

fn punctuation(c: char) -> Option<&'static str> {
   PUNCTUATION
      .iter()
      .find(|(mark, _)| *mark == c)
      .map(|(_, out)| *out)
}

async fn translate_shavian(message: &str) -> Result<String, String> {
   let dictionary = dictionary(SHAVIAN_DICT).await?;
   let mut out = String::with_capacity(message.len());
   let mut word = String::new();
   let flush = |word: &mut String, out: &mut String| {
      if word.is_empty() {
         return;
      }
      let mut core = word.as_str();
      let mut before = "";
      let mut after = "";
      if let Some(first) = core.chars().next()
         && let Some(mark) = punctuation(first)
      {
         before = mark;
         core = &core[first.len_utf8()..];
      }
      if let Some(last) = core.chars().next_back()
         && let Some(mark) = punctuation(last)
      {
         after = mark;
         core = &core[..core.len() - last.len_utf8()];
      }
      out.push_str(before);
      out.push_str(dictionary.get(core).map_or(core, String::as_str));
      out.push_str(after);
      word.clear();
   };
   for c in message.chars() {
      if c.is_whitespace() {
         flush(&mut word, &mut out);
         out.push(c);
      } else {
         word.push(c);
      }
   }
   flush(&mut word, &mut out);
   Ok(out.trim().to_owned())
}

async fn translate_sitelen(message: &str) -> Result<String, String> {
   let dictionary = dictionary(SITELEN_DICT).await?;
   let longest = dictionary
      .keys()
      .map(|key| key.chars().count())
      .max()
      .unwrap_or(0);
   if longest == 0 {
      return Ok(message.to_owned());
   }
   let starts = message
      .char_indices()
      .map(|(at, _)| at)
      .chain(std::iter::once(message.len()))
      .collect::<Vec<_>>();
   let mut out = String::with_capacity(message.len() * 2);
   let mut index = 0;
   'scan: while index + 1 < starts.len() {
      for len in (1..=longest.min(starts.len() - 1 - index)).rev() {
         let piece = &message[starts[index]..starts[index + len]];
         if let Some(word) = dictionary.get(piece) {
            out.push(' ');
            out.push_str(word);
            out.push(' ');
            index += len;
            continue 'scan;
         }
      }
      out.push_str(&message[starts[index]..starts[index + 1]]);
      index += 1;
   }
   let spaced = replace_all(&out, r"[^\S\n]+", PatternFlags::empty(), " ");
   Ok(replace_all(&spaced, r" ?\n ?", PatternFlags::empty(), "\n")
      .trim()
      .to_owned())
}

fn split_for_google(text: &str) -> Vec<String> {
   let fits = |piece: &str| url_encode(piece).len() <= GOOGLE_MAX_ENCODED;
   let mut parts = Vec::new();
   let mut current = String::new();
   let mut push = |piece: &str, current: &mut String| {
      if !current.is_empty() && !fits(&format!("{current}{piece}")) {
         parts.push(std::mem::take(current));
      }
      if fits(piece) {
         current.push_str(piece);
         return;
      }
      for c in piece.chars() {
         let mut next = current.clone();
         next.push(c);
         if !current.is_empty() && !fits(&next) {
            parts.push(std::mem::take(current));
         }
         current.push(c);
      }
   };
   for line in text.split_inclusive('\n') {
      if fits(line) {
         push(line, &mut current);
         continue;
      }
      let mut sentence = String::new();
      let mut ended = false;
      for c in line.chars() {
         if ended && !c.is_whitespace() {
            push(&sentence, &mut current);
            sentence.clear();
            ended = false;
         }
         sentence.push(c);
         ended |= matches!(c, '.' | '!' | '?' | '。' | '！' | '？');
      }
      if !sentence.is_empty() {
         push(&sentence, &mut current);
      }
   }
   if !current.is_empty() {
      parts.push(current);
   }
   parts
}

async fn google(target: &str, text: &str) -> Translation {
   if text.is_empty() {
      return Translation {
         src:   String::new(),
         text:  String::new(),
         error: false,
      };
   }
   let mut src = String::new();
   let mut out = String::new();
   for part in split_for_google(text) {
      // Google drops whitespace at the edges, so each part's own spaces and
      // line breaks go back.
      let body = part.trim();
      if body.is_empty() {
         out.push_str(&part);
         continue;
      }
      let lead = &part[..part.len() - part.trim_start().len()];
      let trail = &part[part.trim_end().len()..];
      let url = format!(
         "https://translate.googleapis.com/translate_a/single?{}",
         query(&[
            ("client", "gtx"),
            ("sl", "auto"),
            ("tl", target),
            ("dt", "t"),
            ("dj", "1"),
            ("source", "input"),
            ("q", body),
         ])
      );
      let reply = match fetch_json(get_request(url)).await {
         Ok(json) => GoogleReply::from_json(json),
         Err(err) => {
            write(
               Level::Warn,
               &format!("Google Translate request failed: {err}"),
            );
            return Translation::failed(FAILED);
         },
      };
      let Some(reply) = reply else {
         write(
            Level::Warn,
            "Google Translate answered JSON in an unknown shape",
         );
         return Translation::failed(FAILED);
      };
      if src.is_empty() {
         src = reply.src.unwrap_or_default();
      }
      let piece = reply
         .sentences
         .unwrap_or_default()
         .into_iter()
         .filter_map(|sentence| sentence.trans)
         .collect::<String>();
      out.push_str(lead);
      out.push_str(piece.trim());
      out.push_str(trail);
   }
   Translation {
      src,
      text: out,
      error: false,
   }
}

fn to_yandex(code: &str) -> &str {
   TO_YANDEX
      .iter()
      .find(|(google, _)| *google == code)
      .map_or(code, |(_, yandex)| yandex)
}

fn from_yandex(code: &str) -> &str {
   TO_YANDEX
      .iter()
      .find(|(_, yandex)| *yandex == code)
      .map_or(code, |(google, _)| google)
}

fn yandex_supports(target: &str) -> bool {
   YANDEX_TARGETS.contains(&to_yandex(target))
}

fn to_html(text: &str) -> (String, Vec<String>) {
   let escaped = text
      .replace('&', "&amp;")
      .replace('<', "&lt;")
      .replace('>', "&gt;");
   let mut kept = Vec::new();
   let mut html = replace_with(
      &escaped,
      r"```[\s\S]*?```|`[^`\n]+`|&lt;a?:\w+:\d+&gt;|&lt;(?:@!?|@&amp;|#)\d+&gt;|&lt;t:-?\d+(?::\w)?&gt;|&lt;\/[\w -]+:\d+&gt;|https?:\/\/\S+",
      PatternFlags::empty(),
      |whole, _| {
         kept.push(whole.to_owned());
         format!("<var>{}</var>", kept.len() - 1)
      },
   );
   for (source, tag) in [
      (r"\*\*(.+?)\*\*", "b"),
      (r"__(.+?)__", "u"),
      (r"\*(.+?)\*", "i"),
      (r"\b_(.+?)_\b", "i"),
      (r"~~(.+?)~~", "s"),
      (r"\|\|(.+?)\|\|", "mark"),
   ] {
      html = replace_all(
         &html,
         source,
         PatternFlags::DOT_ALL,
         &format!("<{tag}>$1</{tag}>"),
      );
   }
   (html, kept)
}

fn from_html(html: &str, kept: &[String]) -> String {
   let restored = replace_with(
      html,
      r"<var>\s*(\d+)\s*<\/var>",
      PatternFlags::IGNORE_CASE,
      |_, index| {
         index
            .and_then(|index| index.parse::<usize>().ok())
            .and_then(|index| kept.get(index))
            .cloned()
            .unwrap_or_default()
      },
   );
   let marked = replace_with(
      &restored,
      r"<\/?(b|u|i|s|mark)>",
      PatternFlags::IGNORE_CASE,
      |_, tag| {
         match tag.map(str::to_ascii_lowercase).as_deref() {
            Some("b") => "**",
            Some("u") => "__",
            Some("i") => "*",
            Some("s") => "~~",
            _ => "||",
         }
         .to_owned()
      },
   );
   marked
      .replace("&lt;", "<")
      .replace("&gt;", ">")
      .replace("&quot;", "\"")
      .replace("&#39;", "'")
      .replace("&amp;", "&")
}

fn ucid() -> String {
   UCID.with_borrow_mut(|ucid| {
      if ucid.is_empty() {
         let mut seed = now() ^ 0x9E37_79B9_7F4A_7C15;
         for _ in 0..2 {
            seed = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut mixed = seed;
            mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            mixed ^= mixed >> 31;
            ucid.push_str(&format!("{mixed:016x}"));
         }
      }
      ucid.clone()
   })
}

async fn yandex(target: &str, text: &str) -> Translation {
   if text.is_empty() {
      return Translation {
         src:   String::new(),
         text:  String::new(),
         error: false,
      };
   }
   // Yandex has no Traditional Chinese, Hawaiian and a few more, so Google
   // covers those.
   if !yandex_supports(target) {
      return google(target, text).await;
   }
   let (html, kept) = to_html(text);
   let request = Request {
      method:  Method::Post,
      url:     format!(
         "{YANDEX_API}?{}",
         query(&[("ucid", &ucid()), ("srv", "android"), ("format", "html")])
      ),
      headers: vec![(
         "Content-Type".to_owned(),
         "application/x-www-form-urlencoded".to_owned(),
      )],
      body:    Some(query(&[("text", &html), ("lang", to_yandex(target))]).into_bytes()),
   };
   let response = match fetch(request).await {
      Ok(response) => response,
      Err(err) => {
         write(
            Level::Warn,
            &format!("Yandex Translate request failed: {}", String::from(err)),
         );
         return Translation::failed("Couldn't reach Yandex Translate. Try again later.");
      },
   };
   let Some(reply) = YandexReply::parse(&String::from_utf8_lossy(&response.body)) else {
      write(
         Level::Warn,
         &format!("Yandex Translate answered {} without JSON", response.status),
      );
      return Translation::failed("Yandex Translate failed. Try again later or switch to Google.");
   };
   match reply.code.map(|code| code as i64) {
      Some(200) => {},
      Some(501) => {
         return Translation::failed(&format!(
            "Yandex Translate can't translate into \"{target}\". Change the target language in \
             the plugin settings."
         ));
      },
      code => {
         write(
            Level::Warn,
            &format!(
               "Yandex Translate failed with code {code:?}: {}",
               reply.message.unwrap_or_default()
            ),
         );
         return Translation::failed(
            "Yandex Translate failed. Try again later or switch to Google.",
         );
      },
   }
   let lang = reply.lang.unwrap_or_default();
   let src = lang.split('-').next().unwrap_or_default();
   Translation {
      src:   from_yandex(src).to_owned(),
      text:  from_html(&reply.text.unwrap_or_default().join("\n"), &kept),
      error: false,
   }
}

async fn machine(target: &str, text: &str) -> Translation {
   if switch("yandex", false) {
      yandex(target, text).await
   } else {
      google(target, text).await
   }
}

async fn from_english(target: &str, english: String, src: &str) -> Translation {
   if target == "en" {
      return Translation {
         src:   src.to_owned(),
         text:  english,
         error: false,
      };
   }
   let result = machine(target, &english).await;
   if result.error {
      return result;
   }
   Translation {
      src: src.to_owned(),
      ..result
   }
}

async fn toki(text: &str) -> Result<String, String> {
   let body = TokiBody {
      text:   text.to_owned(),
      src:    "tl".to_owned(),
      target: "en".to_owned(),
   }
   .to_json();
   let json = fetch_json(Request {
      method:  Method::Post,
      url:     TOKI_API.to_owned(),
      headers: vec![
         ("Accept".to_owned(), "application/json".to_owned()),
         ("Content-Type".to_owned(), "application/json".to_owned()),
      ],
      body:    Some(body.into_bytes()),
   })
   .await?;
   TokiReply::from_json(json)
      .and_then(|reply| reply.translation)
      .and_then(|lines| lines.into_iter().next())
      .ok_or_else(|| "the Toki Pona translator returned no translation".to_owned())
}

async fn translate(text: &str) -> Result<Translation, String> {
   let target = target();
   let sitelen = switch("sitelen", true) && is_sitelen(text);
   if sitelen || (switch("toki", true) && is_toki_pona(text)) {
      let latin = if sitelen {
         translate_sitelen(text).await?
      } else {
         text.to_owned()
      };
      let english = toki(&latin).await?;
      return Ok(from_english(&target, english, "tp").await);
   }
   if switch("shavian", true) && is_shavian(text) {
      let english = translate_shavian(text).await?;
      return Ok(from_english(&target, english, "sh").await);
   }
   Ok(machine(&target, text).await)
}

fn component_text(components: Option<Json>, out: &mut Vec<String>) {
   let Some(components) = components else {
      return;
   };
   for component in components.items() {
      match component.get("type").and_then(|kind| kind.unsigned()) {
         Some(10) => {
            if let Some(content) = component
               .get("content")
               .and_then(|content| content.text())
               .filter(|content| !content.is_empty())
            {
               out.push(content);
            }
         },
         Some(1 | 17) => component_text(component.get("components"), out),
         Some(9) => {
            component_text(component.get("components"), out);
            if let Some(accessory) = component.get("accessory") {
               component_text(Json::parse(&format!("[{}]", accessory.to_text())), out);
            }
         },
         _ => {},
      }
   }
}

/// The text Discord's own Copy Text uses: the forward's for forwards, the text
/// displays for components v2.
fn message_text(message: &Message) -> String {
   let snapshot = message.snapshots().into_iter().next();
   let shown = snapshot.as_ref().unwrap_or(message);
   if shown.flags().contains(MessageFlags::IS_COMPONENTS_V2) {
      let mut out = Vec::new();
      component_text(shown.json().get("components"), &mut out);
      return out.join("\n");
   }
   shown
      .content()
      .filter(|content| !content.is_empty())
      .or_else(|| message.content())
      .unwrap_or_default()
}

/// [`message_text`] for a message as JSON, as menu contexts carry it.
fn json_text(message: &Json) -> String {
   let snapshot = message
      .get("message_snapshots")
      .and_then(|snapshots| snapshots.items().into_iter().next())
      .and_then(|snapshot| snapshot.get("message"));
   let shown = snapshot.as_ref().unwrap_or(message);
   let flags = shown
      .get("flags")
      .and_then(|flags| flags.unsigned())
      .unwrap_or_default();
   if flags & u64::from(MessageFlags::IS_COMPONENTS_V2.bits()) != 0 {
      let mut out = Vec::new();
      component_text(shown.get("components"), &mut out);
      return out.join("\n");
   }
   let content = |value: &Json| value.get("content").and_then(|content| content.text());
   content(shown)
      .filter(|content| !content.is_empty())
      .or_else(|| content(message))
      .unwrap_or_default()
}

/// The message a message or search result menu was opened on, with its text.
fn search_message(payload: &str) -> Option<(u64, String)> {
   let context = Json::parse(payload)?.get("context")?;
   let message = context.get("message")?;
   let id = message
      .get("id")
      .or_else(|| context.get("message_id"))
      .and_then(|id| id.unsigned())?;
   let text = json_text(&message);
   (!text.trim().is_empty()).then_some((id, text))
}

fn invalidate(id: u64) {
   DECORATOR.with_borrow(|decorator| {
      if let Some(decorator) = decorator {
         decorator.invalidate(Some(id));
      }
   });
}

async fn handle_translate(id: u64, source: String) {
   if source.trim().is_empty() {
      return;
   }
   let running = ENTRIES.with_borrow(|entries| {
      entries
         .map
         .get(&id)
         .is_some_and(|entry| entry.translation.is_none() && entry.source == source)
   });
   if running {
      return;
   }
   let generation = GENERATION.get().wrapping_add(1);
   GENERATION.set(generation);
   let evicted = ENTRIES.with_borrow_mut(|entries| {
      entries.insert(id, Entry {
         source: source.clone(),
         generation,
         translation: None,
      })
   });
   if let Some(evicted) = evicted {
      invalidate(evicted);
   }
   invalidate(id);

   let mut translation = translate(&source).await.unwrap_or_else(|err| {
      write(Level::Warn, &format!("translation failed: {err}"));
      Translation::failed(FAILED)
   });
   if translation.text.is_empty() {
      translation = Translation::failed("Nothing to translate.");
   }
   let current = ENTRIES.with_borrow_mut(|entries| {
      match entries.map.get_mut(&id) {
         Some(entry) if entry.generation == generation => {
            entry.translation = Some(translation);
            true
         },
         _ => false,
      }
   });
   if current {
      invalidate(id);
   }
}

fn dismiss(id: u64) {
   if ENTRIES.with_borrow_mut(|entries| entries.remove(id)) {
      invalidate(id);
   }
}

/// `text` in italics like the original's, line by line. Lines with markdown an
/// asterisk could break stay as they are.
fn italic(text: &str) -> String {
   if !MARKUP.get() || text.contains("```") {
      return text.to_owned();
   }
   text
      .split('\n')
      .map(|line| {
         let inner = line.trim();
         if inner.is_empty()
            || inner.starts_with(['#', '>', '-'])
            || inner.contains(['*', '`', '\\'])
            || ["__", "~~", "||"].iter().any(|mark| inner.contains(mark))
         {
            line.to_owned()
         } else {
            line.replacen(inner, &format!("*{inner}*"), 1)
         }
      })
      .collect::<Vec<_>>()
      .join("\n")
}

/// What stands under a message while `translation` is shown, or is on its way.
fn note(translation: Option<&Translation>) -> String {
   let Some(translation) = translation else {
      return italic("Translating...");
   };
   let dismiss = CLICKS
      .with_borrow(Option::is_some)
      .then_some(if MARKUP.get() { DISMISS } else { "Dismiss" });
   let end = match (translation.error, dismiss) {
      (true, None) => return italic(&translation.text),
      (true, Some(dismiss)) => format!("({dismiss})"),
      (false, None) => format!("(translated from {})", language_name(&translation.src)),
      (false, Some(dismiss)) => {
         format!(
            "(translated from {} - {dismiss})",
            language_name(&translation.src)
         )
      },
   };
   format!("{} {}", italic(&translation.text), italic(&end))
}

/// [`note`] in pieces, having told the client how to draw them.
fn pieces(translation: Option<&Translation>) -> Option<Vec<Piece>> {
   let muted = PieceDetail {
      italic: true,
      color: Some("text-muted"),
      ..PieceDetail::default()
   };
   let detail = Detail {
      pieces: &[
         muted,
         muted,
         PieceDetail {
            color: Some("text-link"),
            press: Some(DISMISSED),
            ..muted
         },
         muted,
      ],
      ..Detail::default()
   };
   call(
      Surface::Decorations.name(),
      DecorationsOp::Detail.name(),
      &detail.json(),
   )
   .ok()?;
   let piece = |text: &str, icons| {
      Piece {
         text: text.to_owned(),
         color: None,
         icons,
      }
   };
   let icon = vec![Glyph {
      art:   GlyphArt::Svg(ICON.to_owned()),
      color: None,
      uri:   None,
   }];
   let Some(translation) = translation else {
      return Some(vec![piece("Translating...", icon)]);
   };
   let from = if translation.error {
      " (".to_owned()
   } else {
      format!(" (translated from {} - ", language_name(&translation.src))
   };
   Some(vec![
      piece(&translation.text, icon),
      piece(&from, Vec::new()),
      piece("Dismiss", Vec::new()),
      piece(")", Vec::new()),
   ])
}

/// Whether the click `message_clicked` is asked about landed on Dismiss.
fn dismiss_pressed() -> bool {
   call(
      Surface::Decorations.name(),
      DecorationsOp::Pressed.name(),
      "null",
   )
   .is_ok_and(|pressed| pressed == format!("\"{DISMISSED}\""))
}

fn row(label: &str, icon: Option<&str>) -> Choice {
   Choice {
      label:  label.to_owned(),
      icon:   icon.map(|icon| Icon::Mana(icon.to_owned())),
      danger: false,
   }
}

struct TranslateItAll;

#[sunbird_sdk::plugin(
   grants: [gateway, http, surfaces],
   description: "Translate messages with Google or Yandex Translate, plus artistic languages like Toki Pona and Shavian.",
   version: "1.2.0",
   min_sunbird: "2026.12.25.1200",
   author: "Cindercord",
   tags: Hook,
)]
impl Plugin for TranslateItAll {
   async fn init() -> Result<(), String> {
      define_settings();
      let decorator = match decorate(
         Hook::Notes.into(),
         Decoration::MessageContentMarkup.name(),
         0,
      ) {
         Ok(decorator) => {
            MARKUP.set(true);
            let parts = call(
               Surface::Decorations.name(),
               DecorationsOp::Supports.name(),
               "null",
            )
            .map(DecorationParts::new)
            .unwrap_or_default();
            PIECES.set(parts.has(DecorationPart::ContentPieces));
            decorator
         },
         Err(_) => decorate(Hook::Notes.into(), Decoration::MessageContent.name(), 0)?,
      };
      DECORATOR.set(Some(decorator));
      let action = |label: &str, icon, priority| {
         MessageAction {
            row:         row(label, icon),
            priority,
            conditional: true,
            children:    Vec::new(),
         }
      };
      let menus = Surface::Menus.name();
      // The message menu's Translate row goes right after Copy Text where the
      // host can place a `menus` row there; elsewhere it is a message action.
      let message_options = r#"{"target":"message"}"#;
      let message_rows = listen(
         Hook::MessageRows.into(),
         menus,
         MenusKind::Rows.name(),
         message_options,
      )
      .and_then(|rows| {
         listen(
            Hook::MessagePressed.into(),
            menus,
            MenusKind::Pressed.name(),
            message_options,
         )
         .map(|pressed| vec![rows, pressed])
      });
      let mut actions = Vec::new();
      let mut listeners = match message_rows {
         Ok(listeners) => listeners,
         Err(err) => {
            write(
               Level::Info,
               &format!("Translate stays a message action: {}", err.name()),
            );
            let translate = add_message_action(
               Hook::Translate.into(),
               &action("Translate", Some(ROW_ICON), TRANSLATE_PRIORITY),
            )?;
            let _ = translate.place(MenuSide::After, MenuRow::CopyText.name());
            actions.push(translate);
            Vec::new()
         },
      };
      // Phones don't tell a click on the translation from one on its message.
      if !matches!(running_on(), Platform::Android | Platform::Ios) {
         match add_message_click(Hook::Dismiss.into()) {
            Ok(clicks) => CLICKS.set(Some(clicks)),
            Err(err) => {
               write(
                  Level::Info,
                  &format!("clicks dismiss no translation: {}", err.name()),
               )
            },
         }
      }
      if CLICKS.with_borrow(Option::is_none) {
         actions.push(add_message_action(
            Hook::Hide.into(),
            &action("Hide translation", None, TRANSLATE_PRIORITY + 1),
         )?);
      }
      ACTIONS.set(actions);
      match add_hover_button(Hook::Hover.into(), &HoverButton {
         row:         Choice {
            label:  "Translate".to_owned(),
            icon:   Some(Icon::Svg(ICON.to_owned())),
            danger: false,
         },
         priority:    0,
         conditional: true,
      }) {
         Ok(button) => HOVER.set(Some(button)),
         Err(err) => write(Level::Info, &format!("no hover bar button: {}", err.name())),
      }
      let options = r#"{"target":"search-result"}"#;
      let search = listen(
         Hook::SearchRows.into(),
         menus,
         MenusKind::Rows.name(),
         options,
      )
      .and_then(|rows| {
         listen(
            Hook::SearchPressed.into(),
            menus,
            MenusKind::Pressed.name(),
            options,
         )
         .map(|pressed| vec![rows, pressed])
      });
      match search {
         Ok(search) => listeners.extend(search),
         Err(err) => {
            write(
               Level::Info,
               &format!("no row on search results: {}", err.name()),
            )
         },
      }
      LISTENERS.set(listeners);
      HOOKS.set(Some(subscribe(
         Hook::Updates.into(),
         Event::MessageUpdate.name(),
         Filter {
            channel: None,
            guild:   None,
            author:  None,
         },
      )?));
      Ok(())
   }

   fn action_visible(tag: Hook, message: &Message) -> bool {
      match tag {
         Hook::Translate | Hook::Hover => !message_text(message).trim().is_empty(),
         Hook::Hide => {
            message
               .id()
               .is_some_and(|id| ENTRIES.with_borrow(|entries| entries.map.contains_key(&id)))
         },
         _ => false,
      }
   }

   async fn message_action(tag: Hook, _child: Option<u32>, message: &Message) {
      let Some(id) = message.id() else {
         return;
      };
      match tag {
         Hook::Translate | Hook::Hover => handle_translate(id, message_text(message)).await,
         Hook::Hide => dismiss(id),
         _ => {},
      }
   }

   fn message_clicked(_tag: Hook, message: &Message) -> bool {
      if clicked_on() != ClickSpot::Decoration {
         return false;
      }
      let Some(id) = message.id() else {
         return false;
      };
      if PIECES.get() && !dismiss_pressed() {
         return false;
      }
      let done = ENTRIES.with_borrow(|entries| {
         entries
            .map
            .get(&id)
            .is_some_and(|entry| entry.translation.is_some())
      });
      if done {
         defer(Hook::Dismiss.into(), id);
      }
      done
   }

   async fn deferred(_tag: Hook, id: u64) {
      dismiss(id);
   }

   async fn setting_changed(key: String, _value: Value) {
      if matches!(key.as_str(), "target" | "yandex") {
         define_settings();
      }
   }

   fn surface_filter(_tag: Hook, _area: String, _kind: String, payload: String) -> Option<String> {
      Some(if search_message(&payload).is_none() {
         "[]".to_owned()
      } else {
         format!(
            r#"[{{"id":"{SEARCH_ROW}","label":"Translate","icon":{},"after":"{COPY_TEXT}"}}]"#,
            ICON.to_json()
         )
      })
   }

   async fn surface_event(_tag: Hook, _area: String, _kind: String, payload: String) {
      let id = Json::parse(&payload)
         .and_then(|pressed| pressed.get("id"))
         .and_then(|id| id.text());
      if id.as_deref() == Some(SEARCH_ROW)
         && let Some((message, text)) = search_message(&payload)
      {
         handle_translate(message, text).await;
      }
   }

   async fn gateway_event(_tag: Hook, payload: &Payload) {
      let Some(message) = payload.message() else {
         return;
      };
      let Some(id) = message.id() else {
         return;
      };
      // An update without content or components (an embed resolving) leaves the
      // text as it was.
      let json = message.json();
      if json.get("content").is_none() && json.get("components").is_none() {
         return;
      }
      let text = message_text(&message);
      // After an edit the stored translation belongs to the old text.
      let stale = ENTRIES.with_borrow_mut(|entries| {
         let stale = entries
            .map
            .get(&id)
            .is_some_and(|entry| entry.source != text);
         stale && entries.remove(id)
      });
      if stale {
         invalidate(id);
      }
   }

   fn render(_tag: Hook, id: u64) -> Option<Rendered> {
      let pieces = ENTRIES.with_borrow(|entries| {
         let translation = entries.map.get(&id)?.translation.as_ref();
         let drawn = (PIECES.get() && CLICKS.with_borrow(Option::is_some))
            .then(|| pieces(translation))
            .flatten();
         Some(drawn.unwrap_or_else(|| {
            vec![Piece {
               text:  note(translation),
               color: None,
               icons: Vec::new(),
            }]
         }))
      })?;
      Some(Rendered {
         pieces,
         tint:   None,
      })
   }
}
