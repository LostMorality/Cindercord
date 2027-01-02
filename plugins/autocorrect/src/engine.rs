//! The spelling engine: weighted Damerau-Levenshtein against a word
//! frequency list, scored with what the user writes.
//!
//! `core_words.txt` is the top 20000 words of SymSpell's
//! frequency_dictionary_en_82_765.txt (MIT License, Copyright (c) 2018 Wolf
//! Garbe; full notice in LICENSE-SymSpell.txt). Its first field is a level L,
//! and each following `|` group holds words counted about 10^(L/4), L
//! dropping by one per group.

use std::{
   cmp::Reverse,
   collections::{
      HashMap,
      HashSet,
   },
};

/// Words and pairs of words with how often they were written.
type Learned<'a> = (Vec<(&'a str, u32)>, Vec<(String, u32)>);
/// Words within a bound with their costs, and completion seeds, by index.
type Found = (Vec<(usize, f64)>, Vec<(usize, usize, f64)>);

const CORE_WORDS: &str = include_str!("core_words.txt");

const ADJ_SUB: f64 = 0.66;
const VOWEL_SUB: f64 = 0.64;
const OTHER_SUB: f64 = 1.32;
const APOS_SUB: f64 = 0.8;
const TRANSPOSE: f64 = 0.55;
const DOUBLE_INS: f64 = 0.4;
const DOUBLE_OMIT: f64 = 0.21;
const APOS_OMIT: f64 = 0.08;
const APOS_INS: f64 = 0.2;
const ADJ_INS: f64 = 0.72;
const VOWEL_OMIT: f64 = 0.42;
const FIRST: f64 = 0.4;
const LAMBDA: f64 = 7.9;
const COMPLETION: f64 = 2.9;
const COMPLETION_CHAR: f64 = 0.22;
const CONTEXT: f64 = 0.5;
const NARROW: f64 = 1.35;
const BOUNDS: [f64; 10] = [0.0, 1.05, 1.05, 1.35, 1.7, 2.0, 2.0, 2.3, 2.3, 2.6];
const WIDEN: f64 = -17.0;
const SOUND_SUB: f64 = 0.8;
const BARE_BONUS: f64 = 3.0;
const HINT_BONUS: f64 = 2.0;
const USER_WORD_P: f64 = 3e-6;
const USER_MIX: f64 = 0.15;

const APOS: u8 = 27;
const OTHER: u8 = 28;
const SIZE: usize = 29;
const TIER_RANK: [usize; 6] = [0, 150, 700, 2500, 9000, 25000];
const NO_SUGGEST: u8 = 1;
const NOT_KNOWN: u8 = 2;
/// Seeds keep this many completions each, the most frequent first.
const SEED_WORDS: u8 = 3;
pub const LONGEST: usize = 25;
const MAX_LEARNED_WORDS: usize = 20_000;
const MAX_LEARNED_PAIRS: usize = 60_000;
/// Reverted fixes kept, newest last.
const MAX_REVERTS: usize = 2000;
/// Undoing the same fix this often stops it, and adds the typed word.
const REVERTS_TO_KEEP: u32 = 2;
/// What [`Engine::predict`] offers with no word before the caret.
const OPENERS: [&str; 6] = ["i", "the", "lol", "yeah", "it", "what"];
/// Typed words reach at most `LONGEST`, and searches look 4 letters past them.
const ROW: usize = LONGEST + 1;
const ROWS: usize = LONGEST + 5;

const CHAT_WORDS: &str = "
1 lol ok okay yeah yea yep nah hey hi hello thanks pls please gonna wanna gotta idk omg lmao bro dude guys kinda tho cuz cool
2 btw tbh ngl imo brb ty np rn bc smh irl dm dms vc pfp lmk wyd hbu ikr jk nvm ofc fr oof bruh yikes welp yay yup nope mhm hmm huh ugh meh lmfao xd haha hahaha hehe ahh ohh wow whoa damn dang heck sus vibe vibes lowkey legit literally bet deadass fam homie bestie sis thx
3 alright aight dunno sorta lemme gimme outta lotta tryna finna imma wassup sup yo ayo ayy ooh aww uwu owo hype hyped pog poggers kek copium based cringe cringey mid goated simp yeet noob rekt nerf nerfed buff buffed meta grind afk lag laggy ping pinged emoji emojis emote emotes gif gifs meme memes selfie screenshot screenshots livestream streamer streamers subreddit reddit twitch tiktok instagram insta snapchat twitter discord youtube youtuber spotify netflix xbox playstation nintendo minecraft fortnite roblox valorant anime manga cosplay kpop wifi bluetooth app apps login logout username email emails online offline website blog vlog podcast hashtag dev devs bot bots mod mods admin admins server servers lobby ranked teammate teammates gameplay playthrough speedrun modded spam spammed spamming troll trolling trolled toxic glitch glitchy buggy hotfix devlog lowkey highkey vibing ratio stan wtf wth ftw gtg omw otw hmu tmi fyi asap idc istg iirc afaik imho tbf tldr ily wbu ttyl gn gm gl gg ez wp ggs ffs fml rip pov smth bday hbd ppl thru plz srsly obv prob probs def defo bestie besties whatevs coz cos tmrw tonite nite yw nty brainrot unalive skibidi rizz delulu slay slayed bussin fanart fanfic lore npc npcs dlc fps rpg mmo pvp pve
4 pre css html js json api url gpu cpu ram ssd hdd usb pc os ui ux ai ip dns vpn pdf png jpg jpeg sql php npm git ide cli sdk rgb hdmi wasd dpi lan wtv bf gf bff ex lmk btw
4 lolol lmaoo hahah hehehe ehh ahhh mmm hm ya ur u w l sry soz tysm tyvm ngl gj hf og ig tbqh asl wym ikr omfg rofl stfu gtfo smol chonk heckin doggo pupper boi gurl bruv mate cheers innit yall imma ive
4 kk ff umm uhm uhh mb frfr lfg hru wru alr bae yolo altho wbu ttys gnite ofc istg nm nmu wyd idek
";
const NO_SUGGEST_WORDS: &str = "fr bc rn np ty dm vc gg gl gn gm ez wp hf gj yw jk og ig ur u w l ya yo sis sup bet cap mid goat ratio stan rip pov ima cos coz nty sth def prob asl kk ff mb frfr lfg hru wru alr nm nmu idek ttys";
const BANNED: &str = "nigger niggers nigga niggas faggot faggots fag fags retard retards retarded tranny trannies chink chinks spic spics kike kikes";

const CONTRACTIONS: &str = "
120 i'm 130 it's 150 don't 300 that's 300 can't 350 i'll 350 didn't 400 you're 500 i've 500 doesn't 600 what's 700 isn't 700 won't
700 there's 700 let's 900 wasn't 900 i'd 900 he's 900 they're 1100 we're 1200 she's 1300 wouldn't 1500 couldn't 1500 haven't 1500 you'll
1600 aren't 1800 you've 1800 we'll 2000 shouldn't 2000 it'll 2000 ain't 2000 y'all 2500 they'll 2500 who's 2500 here's 2500 we've 3000 he'll
3000 that'll 3000 where's 3000 hasn't 3000 would've 3000 should've 3500 weren't 3500 they've 3500 you'd 4000 she'll 4000 hadn't 4000 could've
4000 how's 4500 they'd 4500 we'd 4500 he'd 5000 it'd 5000 o'clock 6000 she'd 6000 might've 6000 must've 7000 why'd 8000 how'd 8000 what're
8000 who'd 9000 who'll 9000 why's 12000 mustn't 15000 needn't 15000 how'll 15000 who're 15000 why're 15000 how're 9000 what'll 9000 there'll
";
const EXPANSION: &[(&str, &str)] = &[
   ("i'm", "i"),
   ("i'll", "i"),
   ("i've", "i"),
   ("i'd", "i"),
   ("it's", "it"),
   ("it'll", "it"),
   ("it'd", "it"),
   ("won't", "will"),
   ("can't", "can"),
   ("we're", "we"),
   ("we'll", "we"),
   ("we'd", "we"),
   ("we've", "we"),
   ("he's", "he"),
   ("he'll", "he"),
   ("he'd", "he"),
   ("she's", "she"),
   ("she'll", "she"),
   ("she'd", "she"),
   ("let's", "let"),
   ("you're", "you"),
   ("you'll", "you"),
   ("they're", "they"),
   ("that's", "that"),
   ("what's", "what"),
   ("who's", "who"),
];
const HINTS: &[(&str, &str)] = &[
   ("won't", "i,you,we,they,he,she,it,that,this,u,who,people"),
   (
      "it's",
      "think,know,because,cause,cuz,bc,but,and,so,if,said,guess,hope,maybe,when,now,yeah,lol,oh,well,ok,okay",
   ),
   ("i'll", "maybe,think,guess,probably,prob,hope"),
   ("we're", "think,guess,hope"),
   ("i'd", "think,guess,said"),
   ("he'll", "maybe,think,guess,hope,said"),
   ("we'll", "maybe,think,guess,hope"),
];
/// Left out of suggestions, though typing them is fine.
const EXPLICIT: &str = "bestiality blowjob blowjobs bukkake cock cocks creampie cum cumming cumshot cumshots cunt cunts deepthroat dildo dildos ejaculate ejaculated ejaculating ejaculation fellatio gangbang gangbangs handjob handjobs hentai hooker hookers horny incest jizz masturbate masturbated masturbates masturbating masturbation milf milfs molest molested molester nipple nipples orgasm orgasms orgy pedophile pedophiles pedophilia porn porno pornographic pornography pornstar pornstars pussies pussy rape raped rapes raping rapist rapists semen slut sluts sperm threesome threesomes titties titty twat upskirt whore whores xxx zoophilia";
const FORCED: &str = "cant dont didnt doesnt isnt wasnt werent arent havent hasnt hadnt couldnt wouldnt shouldnt mustnt neednt aint im ive youre youve youll youd theyre theyve theyll theyd weve thats whats wheres theres heres whos hows whys itll thatll couldve wouldve shouldve mightve mustve yall hes shes whatre whod wholl";
const JUNK: &str = "you'v";

/// A leading `*` means the word is always written this way, so a lowercase
/// one gets fixed.
const CASING: &str = "
*I *I'm *I'll *I've *I'd *Monday *Tuesday *Wednesday *Thursday *Friday *Saturday *Sunday *January *February *April *June *July *September *October *November *December
March May August *English *Spanish *French *German *Italian *Portuguese *Russian *Chinese *Japanese *Korean *Arabic *Hindi *Dutch *Swedish *Norwegian Danish *Finnish
*Greek *Turkish Polish *Ukrainian *Vietnamese *Thai *Indonesian *Filipino *Irish *Scottish *Welsh *British *American *Canadian *Australian *Mexican *Brazilian *Indian
*African *European *Asian *Latino *Hebrew *Persian *Egyptian *Swiss *Austrian *Belgian *Hungarian *Czech *Romanian *Argentinian *Colombian *Chilean *Peruvian
*America *Canada *Mexico *Brazil *England *France *Germany *Italy *Spain *Japan *Korea China *India *Russia *Australia *Europe *Asia *Africa *Ireland *Scotland *Ukraine
*Sweden *Norway *Denmark *Finland *Netherlands *Poland *Portugal *Egypt *Israel *Iran *Iraq *Pakistan *Vietnam *Thailand *Philippines *Indonesia *Argentina *Texas *California *Florida
*London *Paris *Tokyo *Berlin *Chicago *Toronto *Sydney *Seattle *Boston Discord *YouTube *YouTuber *Google *iPhone *iPad *iOS *macOS Android Windows *Microsoft *Netflix *Spotify
*Twitch *Reddit *TikTok *Instagram *Facebook *Twitter *Snapchat *WhatsApp *Xbox *PlayStation *Nintendo *Minecraft *Fortnite *Roblox *Valorant *Pokemon *Linux *Bluetooth
*ChatGPT *GitHub *PayPal *LinkedIn *Wikipedia *Christmas *Halloween *Easter *Thanksgiving *Jesus *Mr *Mrs *Dr *John *Michael *David *Sarah *Emily *Jessica *Ashley *Kevin
*Jason *Daniel *Emma *Olivia *Ryan *Alex *Chris *Matt Mike Josh *Steve *Elon Trump *Obama *Biden *Covid *NASA *Amazon Apple Steam Nitro *Mario *Zelda Sonic
";

const US_OR: &str = "colour flavour favour honour humour labour neighbour behaviour harbour rumour vapour vigour valour savour splendour odour armour parlour rigour candour clamour endeavour fervour tumour saviour";
const US_ER: &str = "centre theatre fibre litre calibre sombre spectre lustre sabre meagre";
const US_L: &str = "travel cancel model label fuel counsel marvel level signal total channel quarrel tunnel duel jewel rival shovel spiral grovel panel pedal pencil dial gruel libel tassel towel vessel";
const US_L_ENDINGS: [&str; 5] = ["ed", "ing", "er", "ers", "ous"];
const US_WORDS: &str = "mum:mom mums:moms mummy:mommy defence:defense offence:offense pretence:pretense licence:license plough:plow mould:mold aluminium:aluminum programme:program cosy:cozy pyjamas:pajamas sceptic:skeptic sceptical:skeptical manoeuvre:maneuver aeroplane:airplane ageing:aging judgement:judgment artefact:artifact enrol:enroll fulfil:fulfill skilful:skillful encyclopaedia:encyclopedia mediaeval:medieval catalogue:catalog dialogue:dialog analogue:analog jewellery:jewelry analyse:analyze analysed:analyzed analysing:analyzing paralyse:paralyze paralysed:paralyzed catalyse:catalyze grey:gray kerb:curb tyre:tire cheque:check whilst:while momma:momma";

const INFLECTIONS: [(&str, &str); 21] = [
   ("ies", "y"),
   ("ied", "y"),
   ("ier", "y"),
   ("iest", "y"),
   ("ily", "y"),
   ("es", ""),
   ("s", ""),
   ("ed", ""),
   ("ed", "e"),
   ("d", ""),
   ("ing", ""),
   ("ing", "e"),
   ("er", ""),
   ("er", "e"),
   ("r", ""),
   ("ers", ""),
   ("ers", "e"),
   ("est", ""),
   ("est", "e"),
   ("st", ""),
   ("ly", ""),
];
const CLOSED_CLASS: &str = "the and was for you are but not all can her his him one our out has had how its who she they this that with have from what were when your them then than there their these those will would could should into onto upon been also just very much more most some such only";
const DOUBLING_SUFFIXES: [&str; 5] = ["ed", "ing", "er", "ers", "est"];

const QWERTY: [&str; 3] = ["qwertyuiop", "asdfghjkl", "zxcvbnm"];
const VOWELS: &str = "aeiouy";
const SOUNDS: [&str; 10] = ["cs", "ck", "sz", "kq", "gj", "cq", "iy", "fv", "td", "mn"];

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Sensitivity {
   Modest,
   Aggressive,
}

impl Sensitivity {
   const fn keep(self) -> f64 {
      match self {
         Self::Modest => -19.0,
         Self::Aggressive => -20.0,
      }
   }

   const fn ratio(self) -> f64 {
      match self {
         Self::Modest => 3.0,
         Self::Aggressive => 1.25,
      }
   }

   const fn max_auto_cost(self) -> f64 {
      match self {
         Self::Modest => 1.6,
         Self::Aggressive => 2.2,
      }
   }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
   Lower,
   Title,
   Upper,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
   Correction,
   Completion,
}

/// A suggestion for the word at the caret, shaped as it was typed.
#[derive(Clone, Debug)]
pub struct Suggestion {
   pub word: String,
   pub kind: Kind,
}

/// What [`Engine::suggest`] makes of a word.
#[derive(Default, Debug)]
pub struct Suggested {
   /// The word is one the engine never touches: digits, shouting, too long.
   pub skip:         bool,
   pub known:        bool,
   /// Best first.
   pub candidates:   Vec<Suggestion>,
   /// The fix to make on space, when sure enough of one.
   pub auto_correct: Option<String>,
}

struct Candidate {
   word:  String,
   score: f64,
   cost:  f64,
   kind:  Kind,
}

fn char_code(c: char) -> u8 {
   match c {
      'a'..='z' => c as u8 - 96,
      'A'..='Z' => c as u8 - 64,
      '\'' | '\u{2019}' => APOS,
      _ => 0,
   }
}

pub fn normalize(word: &str) -> String {
   word.to_lowercase().replace('\u{2019}', "'")
}

fn encode(word: &str) -> Option<Vec<u8>> {
   word
      .chars()
      .map(|c| Some(char_code(c)).filter(|&code| code != 0))
      .collect()
}

/// `[b-df-hj-np-tv-z]`.
fn consonant(c: char) -> bool {
   c.is_ascii_lowercase() && !"aeiou".contains(c)
}

/// `^[^aeiouy]*[aeiou]X$` with `last` as X: one vowel and a final consonant,
/// the shape that doubles its last letter before -ed and -ing.
fn short_stem(stem: &[char], last: impl Fn(char) -> bool) -> bool {
   let [head @ .., vowel, end] = stem else {
      return false;
   };
   last(*end) && "aeiou".contains(*vowel) && head.iter().all(|c| !VOWELS.contains(*c))
}

fn american_variants(word: &str) -> Vec<String> {
   let mut out = Vec::new();
   for stem in US_OR.split(' ') {
      if let Some(rest) = word.strip_prefix(stem) {
         out.push(format!("{}r{rest}", &stem[..stem.len() - 2]));
      }
   }
   if let Some(rest) = word.strip_prefix("favourit") {
      out.push(format!("favorit{rest}"));
   }
   for stem in US_ER.split(' ') {
      if let Some(rest) = word.strip_prefix(stem) {
         out.push(format!("{}er{rest}", &stem[..stem.len() - 2]));
      }
   }
   for stem in US_L.split(' ') {
      if let Some(rest) = word.strip_prefix(stem).and_then(|rest| rest.strip_prefix('l'))
         && US_L_ENDINGS.contains(&rest)
      {
         out.push(format!("{stem}{rest}"));
         break;
      }
   }
   out
}

fn expansion(word: &str) -> Option<&'static str> {
   EXPANSION
      .iter()
      .find(|(full, _)| *full == word)
      .map(|(_, short)| *short)
}

fn hinted(word: &str, prev: &str) -> bool {
   HINTS
      .iter()
      .find(|(full, _)| *full == word)
      .is_some_and(|(_, list)| list.split(',').any(|hint| hint == prev))
}

fn shape_of(word: &str) -> Option<Shape> {
   let lower = word.to_lowercase();
   let upper = word.to_uppercase();
   if word == lower {
      return Some(Shape::Lower);
   }
   if word.chars().count() > 1 && word == upper {
      return Some(Shape::Upper);
   }
   let mut chars = word.chars();
   let first = chars.next()?;
   let rest = chars.as_str();
   (first.is_uppercase() && rest == rest.to_lowercase()).then_some(Shape::Title)
}

fn capitalize(word: &str) -> String {
   let mut chars = word.chars();
   chars.next().map_or_else(String::new, |first| {
      first.to_uppercase().chain(chars).collect()
   })
}

/// Collapses runs of a letter: to one with `keep` 1, or runs of 3 or more to
/// two with `keep` 2.
fn squeeze(word: &str, keep: usize) -> String {
   let mut out = String::with_capacity(word.len());
   let mut last = None;
   let mut run = 0;
   for c in word.chars() {
      if Some(c) == last {
         run += 1;
      } else {
         run = 1;
         last = Some(c);
      }
      if run <= keep {
         out.push(c);
      }
   }
   out
}

fn has_triple(word: &str) -> bool {
   let chars: Vec<char> = word.chars().collect();
   chars.windows(3).any(|w| w[0] == w[1] && w[1] == w[2])
}

/// Word counts that keep the order words were first added, so ties sort the
/// same way every time.
#[derive(Default)]
struct Counts {
   order: Vec<(String, f64)>,
   at:    HashMap<String, usize>,
}

impl Counts {
   fn get(&self, word: &str) -> Option<f64> {
      self.at.get(word).map(|&i| self.order[i].1)
   }

   fn set(&mut self, word: &str, count: f64) {
      if let Some(&i) = self.at.get(word) {
         self.order[i].1 = count;
      } else {
         self.at.insert(word.to_owned(), self.order.len());
         self.order.push((word.to_owned(), count));
      }
   }

   fn raise(&mut self, word: &str, count: f64) {
      let old = self.get(word).unwrap_or(0.0);
      self.set(word, old.max(count));
   }

   /// Raises an encodable word to at least `count`.
   fn lift(&mut self, word: &str, count: f64) {
      if encode(word).is_some() {
         self.raise(word, count);
      }
   }
}

pub struct Engine {
   words:           Vec<String>,
   encoded:         Vec<Vec<u8>>,
   counts:          Vec<f64>,
   flags:           Vec<u8>,
   log_p:           Vec<f64>,
   total:           f64,
   index:           HashMap<String, usize>,
   casing:          HashMap<String, String>,
   /// Contractions by their spelling without apostrophes, like `dont`.
   bare:            HashMap<String, usize>,
   sub:             Vec<f64>,
   adj:             Vec<bool>,
   vowel:           [bool; SIZE],
   laugh:           fn(&str) -> bool,
   /// Word pairs of the full list, `(word, next, count)` by index, sorted.
   pairs:           Vec<(u32, u32, f32)>,
   /// Every word in the order of its letters, with how many of them it shares
   /// with the one before.
   sorted:          Vec<(usize, usize)>,
   /// Made of the starter list alone.
   core:            bool,
   /// Lowercase names of the people around, known when typed with a capital.
   names:           HashSet<String>,
   user_words:      HashMap<String, String>,
   user_uni:        HashMap<String, u32>,
   user_total:      u64,
   user_bi:         HashMap<String, HashMap<String, u32>>,
   user_bi_total:   HashMap<String, u32>,
   pair_count:      usize,
   /// Learned words the dictionary lacks, searched beside it.
   learned_outside: HashSet<String>,
   /// Words never suggested, lowercase.
   blocked:         HashSet<String>,
   /// How often each fix was undone, keyed `typed\0fixed`, oldest first.
   reverts:         Vec<(String, u32)>,
}

impl Engine {
   /// The starter list. `laugh` says whether a word is laughter or a filler
   /// like `hmm`.
   pub fn new(laugh: fn(&str) -> bool) -> Self {
      let mut base = Counts::default();
      let mut groups = CORE_WORDS.trim().split('|');
      let mut level: f64 = groups
         .next()
         .and_then(|first| first.trim().parse().ok())
         .unwrap_or(0.0);
      for group in groups {
         let count = 10f64.powf(level / 4.0);
         for word in group.split(' ').filter(|word| !word.is_empty()) {
            if word != JUNK && encode(word).is_some() {
               base.raise(word, count);
            }
         }
         level -= 1.0;
      }
      Self::build(base, "", true, laugh)
   }

   /// SymSpell's full lists, with `word count` and `word next count` lines.
   pub fn full(words: &str, pairs: &str, laugh: fn(&str) -> bool) -> Self {
      let mut base = Counts::default();
      for line in words.trim_start_matches('\u{feff}').lines() {
         if let Some((word, count)) = line.split_once(' ')
            && let Some(count) = count.trim().parse::<f64>().ok().filter(|count| *count > 0.0)
         {
            let word = word.to_lowercase();
            if word != JUNK && encode(&word).is_some() {
               base.raise(&word, count);
            }
         }
      }
      Self::build(base, pairs, false, laugh)
   }

   fn build(mut base: Counts, pairs: &str, core: bool, laugh: fn(&str) -> bool) -> Self {
      let known: Vec<(String, f64)> = base.order.clone();
      for (word, count) in &known {
         for variant in american_variants(word) {
            if base.get(&variant).is_none() {
               base.set(&variant, *count);
            }
         }
      }
      for pair in US_WORDS.split(' ') {
         if let Some((uk, us)) = pair.split_once(':')
            && let Some(count) = base.get(uk)
            && base.get(us).unwrap_or(0.0) < count
         {
            base.set(us, count);
         }
      }

      let mut sorted: Vec<f64> = base.order.iter().map(|(_, count)| *count).collect();
      sorted.sort_by(|a, b| b.total_cmp(a));
      let at = |rank: usize| {
         sorted
            .get(rank.min(sorted.len().saturating_sub(1)))
            .copied()
            .unwrap_or(1.0)
      };

      for line in CHAT_WORDS.trim().lines() {
         let mut tokens = line.split_whitespace();
         let tier: usize = tokens.next().and_then(|tier| tier.parse().ok()).unwrap_or(5);
         let count = at(TIER_RANK[tier.min(TIER_RANK.len() - 1)]);
         for word in tokens {
            base.lift(word, count);
         }
      }
      let tokens: Vec<&str> = CONTRACTIONS.split_whitespace().collect();
      for [rank, word] in tokens.as_chunks::<2>().0 {
         if let Ok(rank) = rank.parse::<usize>() {
            base.lift(word, at(rank));
         }
      }

      let mut casing = HashMap::new();
      for raw in CASING.split_whitespace() {
         let shown = raw.replace('*', "");
         let lower = shown.to_lowercase();
         let entry = if raw.starts_with('*') {
            format!("*{shown}")
         } else {
            shown
         };
         casing.insert(lower.clone(), entry);
         if base.get(&lower).is_none() {
            base.lift(&lower, at(TIER_RANK[5]));
         }
      }

      let mut flagged: HashMap<&str, u8> = HashMap::new();
      for word in [NO_SUGGEST_WORDS, BANNED, EXPLICIT].iter().flat_map(|list| list.split(' ')) {
         *flagged.entry(word).or_default() |= NO_SUGGEST;
      }
      for word in FORCED.split(' ') {
         if base.get(word).is_some() {
            *flagged.entry(word).or_default() |= NOT_KNOWN | NO_SUGGEST;
         }
      }

      let mut entries = base.order;
      entries.sort_by(|a, b| b.1.total_cmp(&a.1));
      let total: f64 = entries.iter().map(|(_, count)| count).sum();
      let mut words = Vec::with_capacity(entries.len());
      let mut encoded = Vec::with_capacity(entries.len());
      let mut counts = Vec::with_capacity(entries.len());
      let mut flags = Vec::with_capacity(entries.len());
      let mut index = HashMap::with_capacity(entries.len());
      for (i, (word, count)) in entries.into_iter().enumerate() {
         flags.push(flagged.get(word.as_str()).copied().unwrap_or(0));
         encoded.push(encode(&word).unwrap_or_default());
         counts.push(count);
         index.insert(word.clone(), i);
         words.push(word);
      }
      let mut order: Vec<usize> = (0..encoded.len()).collect();
      order.sort_by(|&a, &b| encoded[a].cmp(&encoded[b]));
      let mut sorted = Vec::with_capacity(order.len());
      let mut last: &[u8] = &[];
      for i in order {
         let shared = encoded[i].iter().zip(last).take_while(|(a, b)| a == b).count();
         sorted.push((i, shared));
         last = &encoded[i];
      }
      let mut followers: Vec<(u32, u32, f32)> = pairs
         .trim_start_matches('\u{feff}')
         .lines()
         .filter_map(|line| {
            let mut fields = line.split(' ');
            let (word, next, count) = (fields.next()?, fields.next()?, fields.next()?);
            let count = count.trim().parse::<f32>().ok().filter(|count| *count > 0.0)?;
            let at = |word: &str| index.get(&word.to_lowercase()).and_then(|&i| u32::try_from(i).ok());
            Some((at(word)?, at(next)?, count))
         })
         .collect();
      followers.sort_by_key(|&(word, next, _)| (word, next));
      let log_p = counts.iter().map(|count| (count / total).ln()).collect();

      let mut engine = Self {
         words,
         encoded,
         counts,
         flags,
         log_p,
         total,
         index,
         casing,
         bare: HashMap::new(),
         sub: vec![0.0; SIZE * SIZE],
         adj: vec![false; SIZE * SIZE],
         vowel: [false; SIZE],
         laugh,
         pairs: followers,
         sorted,
         core,
         names: HashSet::new(),
         user_words: HashMap::new(),
         user_uni: HashMap::new(),
         user_total: 0,
         user_bi: HashMap::new(),
         user_bi_total: HashMap::new(),
         pair_count: 0,
         learned_outside: HashSet::new(),
         blocked: HashSet::new(),
         reverts: Vec::new(),
      };
      for (i, word) in engine.words.iter().enumerate() {
         if !word.contains('\'') {
            continue;
         }
         let bare = word.replace('\'', "");
         if engine.find(&bare).is_none_or(|j| engine.flags[j] & NOT_KNOWN != 0) {
            engine.bare.insert(bare, i);
         }
      }
      engine.set_costs();
      engine
   }

   fn set_costs(&mut self) {
      let mut pos = [(0usize, 0usize); SIZE];
      for (r, row) in QWERTY.iter().enumerate() {
         for (c, letter) in row.bytes().enumerate() {
            pos[usize::from(letter - 96)] = (r, c);
         }
      }
      for v in VOWELS.bytes() {
         self.vowel[usize::from(v - 96)] = true;
      }
      for a in 1..SIZE {
         for b in 1..SIZE {
            let ap = usize::from(APOS);
            let mut near = false;
            if a != b && a < ap && b < ap {
               let ((ra, ca), (rb, cb)) = (pos[a], pos[b]);
               near = (ra == rb && ca.abs_diff(cb) == 1)
                  || (rb == ra + 1 && (cb == ca || cb + 1 == ca))
                  || (ra == rb + 1 && (ca == cb || ca + 1 == cb));
            }
            self.adj[a * SIZE + b] = near;
            let other = usize::from(OTHER);
            self.sub[a * SIZE + b] = if a == b {
               0.0
            } else if a == other || b == other {
               OTHER_SUB
            } else if a == ap || b == ap {
               APOS_SUB
            } else if near {
               ADJ_SUB
            } else if self.vowel[a] && self.vowel[b] {
               VOWEL_SUB
            } else {
               OTHER_SUB
            };
         }
      }
      for pair in SOUNDS {
         let mut letters = pair.bytes().map(|letter| usize::from(letter - 96));
         let (Some(a), Some(b)) = (letters.next(), letters.next()) else {
            continue;
         };
         let cost = self.sub[a * SIZE + b].min(SOUND_SUB);
         self.sub[a * SIZE + b] = cost;
         self.sub[b * SIZE + a] = cost;
      }
   }

   fn find(&self, word: &str) -> Option<usize> {
      self.index.get(word).copied()
   }

   fn base_known(&self, lower: &str) -> bool {
      if self.user_words.contains_key(lower) || self.user_uni.get(lower).is_some_and(|&n| n >= 3) {
         return true;
      }
      self.find(lower).is_some_and(|i| self.flags[i] & NOT_KNOWN == 0)
   }

   pub fn is_known(&self, word: &str) -> bool {
      if word.is_empty() {
         return false;
      }
      let lower = normalize(word);
      if self.base_known(&lower)
         || (self.laugh)(&lower)
         || (word.starts_with(char::is_uppercase) && self.names.contains(&lower))
      {
         return true;
      }
      if lower.len() > 3
         && let Some(stem) = lower.strip_suffix("'s")
         && self.base_known(stem)
      {
         return true;
      }
      if has_triple(&lower) {
         let one = squeeze(&lower, 1);
         let two = squeeze(&lower, 2);
         if self.base_known(&two) || self.base_known(&one) || (self.laugh)(&one) {
            return true;
         }
      }
      if lower.chars().count() >= 4 && lower.ends_with("in") && self.base_known(&format!("{lower}g")) {
         return true;
      }
      if self.core && self.core_inflection(&lower) {
         return true;
      }
      if lower.contains('-') {
         return lower.split('-').all(|part| part.is_empty() || self.is_known(part));
      }
      false
   }

   /// The starter list has few inflected forms, so a regular ending on a known stem
   /// counts as known.
   fn core_inflection(&self, lower: &str) -> bool {
      if !lower.is_ascii() {
         return false;
      }
      // "thats", "shes" and other contractions missing their apostrophe must stay fixable.
      if self.find(lower).is_some_and(|i| self.flags[i] & NOT_KNOWN != 0) || self.bare.contains_key(lower) {
         return false;
      }
      let chars: Vec<char> = lower.chars().collect();
      // A doubled final consonant (stopped, bigger) on a short stem that has no such form of its own.
      for k in 0..chars.len().saturating_sub(1) {
         if chars[k] != chars[k + 1] || !consonant(chars[k]) {
            continue;
         }
         let suffix: String = chars[k + 2..].iter().collect();
         if !matches!(suffix.as_str(), "ed" | "ing" | "er" | "ers" | "est" | "y") {
            continue;
         }
         let stem: String = chars[..=k].iter().collect();
         if short_stem(&chars[..=k], consonant)
            && self.base_known(&stem)
            && !self.base_known(&format!("{stem}{suffix}"))
         {
            return true;
         }
         break;
      }
      for (suffix, add) in INFLECTIONS {
         let Some(stem) = lower.strip_suffix(suffix) else {
            continue;
         };
         let stem_chars: Vec<char> = stem.chars().collect();
         if stem_chars.len() < if suffix == "ly" { 4 } else { 3 } {
            continue;
         }
         let sibilant = stem.ends_with(['s', 'x', 'z']) || stem.ends_with("ch") || stem.ends_with("sh");
         if suffix == "s" && sibilant {
            continue;
         }
         if suffix == "es" && !(sibilant || stem.ends_with('o')) {
            continue;
         }
         if matches!(suffix, "d" | "r" | "st") && !stem.ends_with('e') {
            continue;
         }
         if CLOSED_CLASS.split(' ').any(|word| word == stem) {
            continue;
         }
         let doubling = add.is_empty() && DOUBLING_SUFFIXES.contains(&suffix);
         if doubling && stem.ends_with('e') {
            continue;
         }
         // A short consonant-vowel-consonant stem doubles its last letter (stopped, planned), so "stoped" is a typo.
         if doubling && short_stem(&stem_chars, |c| consonant(c) && !matches!(c, 'w'..='y')) {
            continue;
         }
         // truly, duly, basically, publicly: "truely" and "basicly" are typos.
         if suffix == "ly" && stem != "public" {
            let ue = stem_chars.len() >= 3
               && stem.ends_with("ue")
               && !"aeiou".contains(stem_chars[stem_chars.len() - 3]);
            if ue || stem.ends_with("ic") {
               continue;
            }
         }
         if let [.., a, b] = stem_chars.as_slice()
            && a == b
            && consonant(*a)
            && self.base_known(&format!("{}{suffix}", &stem[..stem.len() - 1]))
         {
            continue;
         }
         if self.base_known(&format!("{stem}{add}")) {
            return true;
         }
      }
      false
   }

   /// Replaces the names of the people around, lowercase.
   pub fn set_names(&mut self, names: HashSet<String>) {
      self.names = names;
   }

   /// Whether this is the full list, or the starter one.
   pub const fn is_full(&self) -> bool {
      !self.core
   }

   /// Takes over what `old` was taught. The full list drops learned words it
   /// doesn't know, which older saves could hold.
   pub fn take_over(&mut self, old: &mut Self) {
      self.names = std::mem::take(&mut old.names);
      self.user_words = std::mem::take(&mut old.user_words);
      self.blocked = std::mem::take(&mut old.blocked);
      self.reverts = std::mem::take(&mut old.reverts);
      let (words, pairs) = old.learned();
      let mut seen: HashMap<String, bool> = HashMap::new();
      let mut keeps = |word: &str| {
         if let Some(&known) = seen.get(word) {
            return known;
         }
         let known = self.core || self.is_known(word);
         seen.insert(word.to_owned(), known);
         known
      };
      let words = words
         .into_iter()
         .filter(|(word, _)| keeps(word))
         .map(|(word, n)| (word.to_owned(), n))
         .collect();
      let pairs = pairs
         .into_iter()
         .filter_map(|(key, n)| {
            let (prev, word) = key.split_once(' ')?;
            (keeps(prev) && keeps(word)).then(|| (prev.to_owned(), word.to_owned(), n))
         })
         .collect();
      self.import_learned(words, pairs);
   }

   /// The pairs of the full list that start with the word at `prev`.
   fn followers(&self, prev: usize) -> &[(u32, u32, f32)] {
      let Ok(prev) = u32::try_from(prev) else {
         return &[];
      };
      let start = self.pairs.partition_point(|&(word, ..)| word < prev);
      let end = start + self.pairs[start..].partition_point(|&(word, ..)| word == prev);
      &self.pairs[start..end]
   }

   /// Replaces the user's own words, which are never fixed and win ties.
   pub fn set_user_words<'a>(&mut self, words: impl Iterator<Item = &'a str>) {
      self.user_words.clear();
      for word in words.map(str::trim).filter(|word| !word.is_empty()) {
         self.user_words.insert(normalize(word), word.to_owned());
      }
   }

   pub fn learn(&mut self, prev: Option<&str>, word: &str) {
      let word = normalize(word);
      if word.is_empty() || word.chars().count() > LONGEST || word.contains(|c: char| c.is_ascii_digit() || c == '_') {
         return;
      }
      let count = self.user_uni.entry(word.clone()).or_default();
      *count += 1;
      let count = *count;
      self.user_total += 1;
      if count == 3 {
         self.note_learned(&word);
      }
      if let Some(prev) = prev {
         self.add_bigram(&normalize(prev), &word, 1);
      }
      self.prune();
   }

   fn note_learned(&mut self, word: &str) {
      let outside = encode(word).is_none()
         || self.find(word).is_none_or(|i| self.flags[i] & NOT_KNOWN != 0);
      if outside {
         self.learned_outside.insert(word.to_owned());
      }
   }

   fn add_bigram(&mut self, prev: &str, word: &str, count: u32) {
      let next = self.user_bi.entry(prev.to_owned()).or_default();
      let old = next.entry(word.to_owned()).or_default();
      if *old == 0 {
         self.pair_count += 1;
      }
      *old += count;
      *self.user_bi_total.entry(prev.to_owned()).or_default() += count;
   }

   /// Keeps the learned tables bounded: once over the cap, only the most used
   /// three quarters stay.
   fn prune(&mut self) {
      if self.user_uni.len() > MAX_LEARNED_WORDS {
         let mut all: Vec<(String, u32)> = self.user_uni.drain().collect();
         all.sort_by_key(|(_, n)| Reverse(*n));
         all.truncate(MAX_LEARNED_WORDS * 3 / 4);
         self.user_total = all.iter().map(|(_, n)| u64::from(*n)).sum();
         self.user_uni = all.into_iter().collect();
         let user_uni = &self.user_uni;
         self.learned_outside.retain(|word| user_uni.get(word).is_some_and(|&n| n >= 3));
      }
      if self.pair_count > MAX_LEARNED_PAIRS {
         let mut all: Vec<(String, String, u32)> = self
            .user_bi
            .drain()
            .flat_map(|(prev, next)| next.into_iter().map(move |(word, n)| (prev.clone(), word, n)))
            .collect();
         all.sort_by_key(|(_, _, n)| Reverse(*n));
         all.truncate(MAX_LEARNED_PAIRS * 3 / 4);
         self.user_bi_total.clear();
         self.pair_count = 0;
         for (prev, word, n) in all {
            self.add_bigram(&prev, &word, n);
         }
      }
   }

   pub fn forget(&mut self) {
      self.user_uni.clear();
      self.user_total = 0;
      self.user_bi.clear();
      self.user_bi_total.clear();
      self.pair_count = 0;
      self.learned_outside.clear();
   }

   pub fn import_learned(&mut self, words: Vec<(String, u32)>, pairs: Vec<(String, String, u32)>) {
      self.forget();
      for (word, n) in words {
         if n == 0 {
            continue;
         }
         self.user_total += u64::from(n);
         self.user_uni.insert(word.clone(), n);
         if n >= 3 {
            self.note_learned(&word);
         }
      }
      for (prev, word, n) in pairs {
         if n > 0 {
            self.add_bigram(&prev, &word, n);
         }
      }
      self.prune();
   }

   /// `(unigrams, bigrams)`, bigrams keyed `"prev word"`.
   pub fn learned(&self) -> Learned<'_> {
      let words = self.user_uni.iter().map(|(word, n)| (word.as_str(), *n)).collect();
      let pairs = self
         .user_bi
         .iter()
         .flat_map(|(prev, next)| next.iter().map(move |(word, n)| (format!("{prev} {word}"), *n)))
         .collect();
      (words, pairs)
   }

   fn p_uni(&self, i: Option<usize>, lower: &str) -> f64 {
      let mut base = i.map_or(0.0, |i| self.counts[i] / self.total);
      if base < USER_WORD_P && self.user_words.contains_key(lower) {
         base = USER_WORD_P;
      }
      if self.user_total == 0 {
         return base;
      }
      let used = f64::from(self.user_uni.get(lower).copied().unwrap_or(0)) / (self.user_total as f64 + 20.0);
      (1.0 - USER_MIX) * base + USER_MIX * used
   }

   /// How likely the word is after `prev`, by the full list and what the user
   /// wrote.
   fn p_ctx(&self, i: Option<usize>, lower: &str, prev: Option<usize>, prev_word: Option<&str>) -> f64 {
      let uni = self.p_uni(i, lower);
      let Some(prev_word) = prev_word else {
         return uni;
      };
      let mut pair = 0.0;
      if let (Some(prev), Some(i)) = (prev, i) {
         let next = self.followers(prev);
         if let Ok(at) = next.binary_search_by(|&(_, word, _)| (word as usize).cmp(&i)) {
            pair = (f64::from(next[at].2) / self.counts[prev]).min(1.0);
         }
      }
      let total = self.user_bi_total.get(prev_word).copied().unwrap_or(0);
      if total > 0 {
         let count = self
            .user_bi
            .get(prev_word)
            .and_then(|next| next.get(lower))
            .copied()
            .unwrap_or(0);
         pair += 10.0 * f64::from(count) / (f64::from(total) + 5.0);
      }
      if prev.is_none() && total == 0 {
         return uni;
      }
      (1.0 - CONTEXT) * uni + CONTEXT * pair
   }

   fn log_score(&self, i: Option<usize>, lower: &str, prev: Option<usize>, prev_word: Option<&str>) -> f64 {
      let p = match prev_word.and(expansion(lower)) {
         Some(short) => {
            let e = self.find(short);
            let pe = self.p_uni(e, short);
            if pe > 0.0 {
               self.p_uni(i, lower) * self.p_ctx(e, short, prev, prev_word) / pe
            } else {
               self.p_uni(i, lower)
            }
         },
         None => self.p_ctx(i, lower, prev, prev_word),
      };
      (if p > 0.0 { p } else { 1e-14 }).ln()
   }

   fn display(&self, lower: &str) -> String {
      if let Some(user) = self.user_words.get(lower)
         && *user != user.to_lowercase()
      {
         return user.clone();
      }
      self
         .casing
         .get(lower)
         .map_or_else(|| lower.to_owned(), |cased| cased.replace('*', ""))
   }

   fn shaped(&self, lower: &str, shape: Shape, curly: bool) -> String {
      let mut word = self.display(lower);
      match shape {
         Shape::Upper => word = word.to_uppercase(),
         Shape::Title => {
            let rest: String = word.chars().skip(1).collect();
            if rest == rest.to_lowercase() {
               word = capitalize(&word);
            }
         },
         Shape::Lower => {},
      }
      if curly {
         word = word.replace('\'', "\u{2019}");
      }
      word
   }

   fn suggestable(&self, i: Option<usize>, lower: &str) -> bool {
      if self.blocked.contains(lower) {
         return false;
      }
      if self.user_words.contains_key(lower) {
         return true;
      }
      match i {
         None => self.user_uni.get(lower).is_some_and(|&n| n >= 3),
         Some(i) => self.flags[i] & NO_SUGGEST == 0,
      }
   }

   fn insert_cost(&self, t: &[u8], j: usize) -> f64 {
      let tj = t[j];
      let before = if j > 0 { t[j - 1] } else { 0 };
      let after = t.get(j + 1).copied().unwrap_or(0);
      if tj == before {
         return DOUBLE_INS;
      }
      if tj == APOS {
         return APOS_INS;
      }
      let near = |other: u8| other != 0 && self.adj[usize::from(tj) * SIZE + usize::from(other)];
      if near(before) || near(after) { ADJ_INS } else { 1.0 }
   }

   /// The first row of a comparison with `ins.len() - 1` typed letters.
   fn first_row(ins: &[f64]) -> [f64; ROW] {
      let mut row = [0.0; ROW];
      for j in 1..ins.len() {
         row[j] = row[j - 1] + ins[j] + if j == 1 { FIRST } else { 0.0 };
      }
      row
   }

   /// The row of the letter `c[d - 1]` against typed `t`, from the rows of the
   /// one and two letters before it, and its lowest cost.
   fn next_row(&self, t: &[u8], ins: &[f64], c: &[u8], d: usize, prev: &[f64; ROW], prev2: &[f64; ROW]) -> ([f64; ROW], f64) {
      let ch = c[d - 1];
      let pc = if d > 1 { c[d - 2] } else { 0 };
      let omit = if ch == pc {
         DOUBLE_OMIT
      } else if ch == APOS {
         APOS_OMIT
      } else if self.vowel[usize::from(ch)] {
         VOWEL_OMIT
      } else {
         1.0
      };
      let mut cur = [0.0f64; ROW];
      cur[0] = prev[0] + omit + if d == 1 { FIRST } else { 0.0 };
      let mut min = cur[0];
      let row = usize::from(ch) * SIZE;
      for j in 1..=t.len() {
         let tj = t[j - 1];
         let mut v = prev[j - 1]
            + if ch == tj {
               0.0
            } else {
               self.sub[row + usize::from(tj)] + if d == 1 && j == 1 { FIRST } else { 0.0 }
            };
         v = v.min(prev[j] + omit);
         v = v.min(cur[j - 1] + ins[j]);
         if d > 1 && j > 1 && ch == t[j - 2] && pc == tj && ch != tj {
            v = v.min(prev2[j - 2] + TRANSPOSE);
         }
         cur[j] = v;
         min = min.min(v);
      }
      (cur, min)
   }

   /// What turning typed `t` into all of `c` costs, if at most `bound`.
   fn cost(&self, t: &[u8], ins: &[f64], c: &[u8], bound: f64) -> Option<f64> {
      let mut prev2 = [0.0; ROW];
      let mut prev = Self::first_row(ins);
      for d in 1..=c.len() {
         let (cur, min) = self.next_row(t, ins, c, d, &prev, &prev2);
         if min > bound {
            return None;
         }
         prev2 = prev;
         prev = cur;
      }
      Some(prev[t.len()]).filter(|cost| !c.is_empty() && *cost <= bound)
   }

   /// Every dictionary word within `bound`, and the completion seeds, both by
   /// index. Words that start alike share the rows of those letters.
   fn search(&self, t: &[u8], ins: &[f64], bound: f64, compl: f64) -> Found {
      let n = t.len();
      let mut hits = Vec::new();
      let mut seeds = Vec::new();
      let mut rows = [[0.0f64; ROW]; ROWS];
      // The first seed among the first letters of the word, by their count.
      let mut seed_at: [Option<(usize, f64)>; ROWS] = [None; ROWS];
      rows[0] = Self::first_row(ins);
      // Letters whose rows are still those of the word at hand.
      let mut valid = 0;
      let mut dead = None;
      for &(i, shared) in &self.sorted {
         let c = &self.encoded[i];
         if dead.is_some_and(|dead| shared >= dead) {
            if let Some((len, cost)) = seed_at[valid] {
               seeds.push((i, len, cost));
            }
            continue;
         }
         dead = None;
         valid = valid.min(shared);
         let last = c.len().min(n + 4);
         while valid < last {
            let d = valid + 1;
            let before = if d > 1 { rows[d - 2] } else { [0.0; ROW] };
            let (row, min) = self.next_row(t, ins, c, d, &rows[d - 1], &before);
            if min > bound {
               dead = Some(d);
               break;
            }
            seed_at[d] = seed_at[d - 1].or_else(|| (d >= n && row[n] <= compl).then_some((d, row[n])));
            rows[d] = row;
            valid = d;
         }
         if let Some((len, cost)) = seed_at[valid] {
            seeds.push((i, len, cost));
         }
         if dead.is_none() && last > 0 && last == c.len() && rows[last][n] <= bound {
            hits.push((i, rows[last][n]));
         }
      }
      // The most frequent first again.
      hits.sort_unstable_by_key(|&(i, _)| i);
      seeds.sort_unstable_by_key(|&(i, ..)| i);
      (hits, seeds)
   }

   fn candidates(&self, lower: &str, t: &[u8], known: bool, prev: Option<usize>, prev_word: Option<&str>) -> Vec<Candidate> {
      let n = t.len();
      let ins: Vec<f64> = std::iter::once(0.0).chain((0..n).map(|j| self.insert_cost(t, j))).collect();
      let bound = BOUNDS[n.min(BOUNDS.len() - 1)];
      let compl = match n {
         0..=2 => 0.0,
         3 => 0.35,
         4 | 5 => 0.7,
         _ => 1.0,
      };
      let narrow = bound.min(NARROW);
      let (mut hits, mut seeds) = self.search(t, ins.as_slice(), narrow, compl);
      let best_estimate = hits
         .iter()
         .map(|&(i, cost)| self.log_p[i] - LAMBDA * cost)
         .fold(f64::NEG_INFINITY, f64::max);
      if bound > narrow && (hits.is_empty() || best_estimate < WIDEN) {
         (hits, seeds) = self.search(t, ins.as_slice(), bound, compl);
      }

      let mut best: HashMap<String, Candidate> = HashMap::new();
      let mut offer = |i: Option<usize>, word: &str, cost: f64, kind: Kind, bonus: f64| {
         if word == lower || !self.suggestable(i, word) {
            return;
         }
         let mut score = self.log_score(i, word, prev, prev_word) - LAMBDA * cost + bonus;
         if prev_word.is_some_and(|prev| hinted(word, prev)) {
            score += HINT_BONUS;
         }
         if kind == Kind::Completion {
            let extra = word.chars().count().saturating_sub(n) as f64;
            score -= COMPLETION + COMPLETION_CHAR * extra;
         }
         if best.get(word).is_none_or(|old| old.score < score) {
            best.insert(word.to_owned(), Candidate {
               word: word.to_owned(),
               score,
               cost,
               kind,
            });
         }
      };

      if !known && let Some(&i) = self.bare.get(lower) {
         offer(Some(i), &self.words[i], 0.0, Kind::Correction, BARE_BONUS);
      }
      for &(i, cost) in &hits {
         offer(Some(i), &self.words[i], cost, Kind::Correction, 0.0);
      }
      // Words are in frequency order, so the first few per seed are its most frequent.
      let mut per_seed: HashMap<&[u8], u8> = HashMap::new();
      for &(i, len, cost) in &seeds {
         let taken = per_seed.entry(&self.encoded[i][..len]).or_default();
         if *taken >= SEED_WORDS {
            continue;
         }
         *taken += 1;
         if self.encoded[i].len() > n {
            offer(Some(i), &self.words[i], cost, Kind::Completion, 0.0);
         }
      }
      for word in self.side_words() {
         let c: Vec<u8> = word
            .chars()
            .map(|ch| Some(char_code(ch)).filter(|&code| code != 0).unwrap_or(OTHER))
            .collect();
         if let Some(cost) = self.cost(t, ins.as_slice(), &c, bound) {
            offer(self.find(word), word, cost, Kind::Correction, 0.0);
         }
         if c.len() > n
            && compl > 0.0
            && let Some(cost) = self.cost(t, ins.as_slice(), &c[..n], compl)
         {
            offer(self.find(word), word, cost, Kind::Completion, 0.0);
         }
      }

      let mut ranked: Vec<Candidate> = best.into_values().collect();
      ranked.sort_by(|a, b| b.score.total_cmp(&a.score));
      ranked
   }

   /// The user's words and learned words that the dictionary lacks.
   fn side_words(&self) -> Vec<&str> {
      self
         .user_words
         .keys()
         .chain(self.learned_outside.iter().filter(|word| !self.user_words.contains_key(*word)))
         .map(String::as_str)
         .filter(|word| self.find(word).is_none_or(|i| self.flags[i] & NOT_KNOWN != 0))
         .collect()
   }

   /// Replaces the blocked words.
   pub fn set_blocked<'a>(&mut self, words: impl Iterator<Item = &'a str>) {
      self.blocked = words
         .map(str::trim)
         .filter(|word| !word.is_empty())
         .map(normalize)
         .collect();
   }

   /// Notes that a fix of `typed` to `fixed` was undone. True the time it
   /// reaches [`REVERTS_TO_KEEP`], when `typed` should join the dictionary.
   pub fn note_revert(&mut self, typed: &str, fixed: &str) -> bool {
      let key = format!("{}\0{}", normalize(typed), normalize(fixed));
      let count = match self.reverts.iter().position(|(held, _)| *held == key) {
         Some(at) => {
            let (key, count) = self.reverts.remove(at);
            self.reverts.push((key, count + 1));
            count + 1
         },
         None => {
            self.reverts.push((key, 1));
            1
         },
      };
      if self.reverts.len() > MAX_REVERTS {
         let extra = self.reverts.len() - MAX_REVERTS;
         self.reverts.drain(..extra);
      }
      count == REVERTS_TO_KEEP
   }

   /// The undone fixes, oldest first, for saving.
   pub fn reverts(&self) -> &[(String, u32)] {
      &self.reverts
   }

   /// Merges saved undone fixes, keeping the higher count of each.
   pub fn import_reverts(&mut self, list: Vec<(String, u32)>) {
      for (key, count) in list {
         if !key.contains('\0') {
            continue;
         }
         match self.reverts.iter_mut().find(|(held, _)| *held == key) {
            Some(held) => held.1 = held.1.max(count),
            None => self.reverts.push((key, count)),
         }
      }
      if self.reverts.len() > MAX_REVERTS {
         let extra = self.reverts.len() - MAX_REVERTS;
         self.reverts.drain(..extra);
      }
   }

   fn reverted(&self, typed: &str, fixed: &str) -> bool {
      let key = format!("{typed}\0{}", normalize(fixed));
      self
         .reverts
         .iter()
         .any(|(held, count)| *held == key && *count >= REVERTS_TO_KEEP)
   }

   /// Suggestions for `word`, up to `max`, and the fix to make on space.
   /// `prev` is the word before it in the same sentence. With no
   /// `sensitivity` it only suggests, never fixes.
   pub fn suggest(
      &self,
      word: &str,
      prev: Option<&str>,
      max: usize,
      sensitivity: Option<Sensitivity>,
      sentence_start: bool,
   ) -> Suggested {
      let mut result = Suggested {
         known: self.is_known(word),
         ..Suggested::default()
      };
      let length = word.chars().count();
      let letters = word.chars().filter(|c| !matches!(c, '\'' | '\u{2019}' | '-')).count();
      let edge = |c: Option<char>| c.is_some_and(|c| matches!(c, '\'' | '\u{2019}' | '-'));
      let Some(shape) = shape_of(word) else {
         result.skip = true;
         return result;
      };
      if length > LONGEST
         || word.chars().any(|c| !(c.is_ascii_alphabetic() || matches!(c, '\'' | '\u{2019}' | '-')))
         || edge(word.chars().next())
         || edge(word.chars().next_back())
         || (length == 1 && !matches!(word, "a" | "i" | "I"))
         || (shape == Shape::Upper && letters <= 5 && word != "I")
         || word.contains('-')
      {
         result.skip = true;
         return result;
      }

      let lower = normalize(word);
      let curly = word.contains('\u{2019}');
      let Some(t) = encode(&lower) else {
         result.skip = true;
         return result;
      };
      let prev_word = prev.map(normalize);
      let prev_word = prev_word.as_deref();
      let prev_idx = prev_word.and_then(|prev| self.find(prev));

      let ranked = self.candidates(&lower, &t, result.known, prev_idx, prev_word);
      result.candidates = ranked
         .iter()
         .take(max)
         .map(|candidate| Suggestion {
            word: self.shaped(&candidate.word, shape, curly),
            kind: candidate.kind,
         })
         .collect();
      let Some(sensitivity) = sensitivity else {
         return result;
      };

      let finish = |fixed: &str| {
         let mut out = self.shaped(fixed, shape, curly);
         let mut chars = out.chars();
         if sentence_start
            && let Some(first) = chars.next()
            && !first.is_uppercase()
            && !chars.any(char::is_uppercase)
         {
            out = capitalize(&out);
         }
         (out != word).then_some(out)
      };

      if result.known {
         let cased = match self.user_words.get(&lower) {
            Some(user) => *user != lower,
            None => self.casing.get(&lower).is_some_and(|cased| cased.starts_with('*')),
         };
         if shape == Shape::Lower && cased && !self.blocked.contains(&lower) && !self.reverted(&lower, &lower) {
            result.auto_correct = finish(&lower);
         }
         // A known word that is also a contraction without its apostrophe ("its", "were") only
         // changes when the word before makes the contraction far likelier.
         let bare_contraction = EXPANSION.iter().any(|(full, _)| full.replace('\'', "") == lower);
         if sensitivity == Sensitivity::Aggressive
            && bare_contraction
            && let Some(prev_word) = prev_word
            && !self.user_words.contains_key(&lower)
            && let Some(top) = ranked.first()
            && top.kind == Kind::Correction
            && top.word.replace('\'', "") == lower
            && expansion(&top.word).is_some()
            && hinted(&top.word, prev_word)
            && top.score - self.log_score(self.find(&lower), &lower, prev_idx, Some(prev_word)) >= 4f64.ln()
            && !self.reverted(&lower, &top.word)
         {
            result.auto_correct = finish(&top.word);
         }
         return result;
      }

      let mut corrections = ranked.iter().filter(|candidate| candidate.kind == Kind::Correction);
      let Some(top) = corrections.next() else {
         return result;
      };
      if top.cost > sensitivity.max_auto_cost()
         || top.word.chars().count() * 2 < t.len()
         || self.reverted(&lower, &top.word)
      {
         return result;
      }
      let second = corrections.next().map_or(f64::NEG_INFINITY, |candidate| candidate.score);
      if top.score - second < sensitivity.ratio() || top.score < sensitivity.keep() {
         return result;
      }
      result.auto_correct = finish(&top.word);
      result
   }

   /// Up to `max` words likely to follow `prev`, by the full list and what the
   /// user wrote.
   pub fn predict(&self, prev: Option<&str>, max: usize) -> Vec<String> {
      if max == 0 {
         return Vec::new();
      }
      let mut scores: HashMap<String, f64> = HashMap::new();
      let prev = prev.map(normalize);
      if let Some(i) = prev.as_deref().and_then(|prev| self.find(prev)) {
         for &(_, word, count) in self.followers(i) {
            scores.insert(self.words[word as usize].clone(), f64::from(count) / self.counts[i]);
         }
      }
      if let Some(prev) = &prev
         && let Some(next) = self.user_bi.get(prev)
      {
         let total = f64::from(self.user_bi_total.get(prev).copied().unwrap_or(0));
         for (word, count) in next {
            *scores.entry(word.clone()).or_default() += 10.0 * f64::from(*count) / (total + 5.0);
         }
      }
      if scores.is_empty() && prev.is_none() {
         for (word, &count) in &self.user_uni {
            if count >= 3 {
               scores.insert(word.clone(), f64::from(count) / (self.user_total as f64 + 20.0));
            }
         }
         for (k, word) in OPENERS.iter().enumerate() {
            *scores.entry((*word).to_owned()).or_default() += 0.01 / (k as f64 + 1.0);
         }
      }
      let mut ranked: Vec<(String, f64)> = scores.into_iter().collect();
      ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
      ranked
         .into_iter()
         .filter(|(word, _)| {
            let i = self.find(word);
            self.suggestable(i, word) && i.is_none_or(|i| self.flags[i] & NOT_KNOWN == 0)
         })
         .take(max)
         .map(|(word, _)| self.display(&word))
         .collect()
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   fn engine() -> Engine {
      Engine::new(|_| false)
   }

   #[test]
   fn fixes_a_plain_typo() {
      let found = engine().suggest("teh", None, 3, Some(Sensitivity::Modest), false);
      assert!(!found.skip && !found.known);
      assert_eq!(found.auto_correct.as_deref(), Some("the"));
      assert_eq!(found.candidates.first().map(|c| c.word.as_str()), Some("the"));
   }

   #[test]
   fn suggest_only_never_fixes() {
      let found = engine().suggest("teh", None, 3, None, false);
      assert!(found.auto_correct.is_none());
      assert!(!found.candidates.is_empty());
   }

   #[test]
   fn reverts_stop_a_fix() {
      let mut engine = engine();
      assert!(!engine.note_revert("teh", "the"));
      assert!(engine.note_revert("teh", "the"));
      assert!(engine.suggest("teh", None, 3, Some(Sensitivity::Modest), false).auto_correct.is_none());
   }

   #[test]
   fn blocked_words_are_not_offered() {
      let mut engine = engine();
      engine.set_blocked(["the"].into_iter());
      let found = engine.suggest("teh", None, 3, Some(Sensitivity::Modest), false);
      assert!(found.candidates.iter().all(|c| c.word != "the"));
      assert_ne!(found.auto_correct.as_deref(), Some("the"));
   }

   #[test]
   fn predicts_from_learned_pairs() {
      let mut engine = engine();
      for _ in 0..4 {
         engine.learn(Some("good"), "morning");
      }
      assert_eq!(engine.predict(Some("good"), 3).first().map(String::as_str), Some("morning"));
      assert!(!engine.predict(None, 3).is_empty());
   }

   #[test]
   fn the_full_list_knows_its_words_and_pairs() {
      let words = "the 1000\nof 900\nkind 50\nzyxt 40\n";
      let mut full = Engine::full(words, "kind of 45\nof the 500\n", |_| false);
      assert!(full.is_full() && full.is_known("zyxt") && !full.is_known("zyxts"));
      assert_eq!(full.predict(Some("kind"), 3), ["of"]);
      let mut old = engine();
      old.learn(Some("the"), "zyxt");
      old.learn(None, "qqqq");
      full.take_over(&mut old);
      assert_eq!(full.learned().0, [("zyxt", 1)]);
   }

   #[test]
   fn names_are_known_with_a_capital() {
      let mut engine = engine();
      engine.set_names(["wierd".to_owned()].into());
      assert!(engine.is_known("Wierd") && !engine.is_known("wierd"));
   }

   #[test]
   fn sentence_start_capitalizes_a_fix() {
      let found = engine().suggest("teh", None, 3, Some(Sensitivity::Modest), true);
      assert_eq!(found.auto_correct.as_deref(), Some("The"));
   }
}
