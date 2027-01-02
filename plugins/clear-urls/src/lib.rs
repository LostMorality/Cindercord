use std::cell::RefCell;

use exports::sunbird::plugin::{
   discord_write_handler::RequestVerdict,
   messages_handler::Verdict,
};
use sunbird::plugin::{
   discord::{
      Interceptor,
      Method,
      Request,
      Route,
   },
   discord_write::intercept_requests,
   entities::Body,
   host::defer,
   http::{
      self,
      fetch,
   },
   json::Value,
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
   types::Place,
};
use sunbird_sdk::Api;

/// The rules of the ClearURLs browser extension.
const RULES_URL: &str = "https://raw.githubusercontent.com/ClearURLs/Rules/master/data.min.json";

/// What ClearURLs takes off the links of one site.
struct RuleSet {
   url:        Pattern,
   exceptions: Vec<Pattern>,
   params:     Vec<Pattern>,
   raw:        Vec<Pattern>,
}

// The lists from here to `SITES` stand in while the rules can't be downloaded.

/// Tracking parameters on every host. A trailing `*` matches any suffix.
const EVERYWHERE: &[&str] = &[
   "utm_*",
   "ref_src",
   "ref_url",
   "fbclid",
   "gclid",
   "dclid",
   "gbraid",
   "wbraid",
   "msclkid",
   "yclid",
   "twclid",
   "ttclid",
   "igshid",
   "igsh",
   "mc_eid",
   "mc_cid",
   "_hsenc",
   "_hsmi",
   "mkt_tok",
   "oly_anon_id",
   "oly_enc_id",
   "vero_id",
   "wickedid",
   "__s",
];

/// X and TikTok with their embed mirrors (fix-embeds' presets among them), so
/// links are cleaned whichever plugin's send hook runs first.
const TWITTER: &[&str] = &[
   "twitter.com",
   "x.com",
   "fixupx.com",
   "fixvx.com",
   "fxtwitter.com",
   "vxtwitter.com",
   "goyimx.com",
];
const TIKTOK: &[&str] = &["tiktok.com", "tnktok.com", "vxtiktok.com", "tfxktok.com"];
/// The mirrors among them, which ClearURLs has no rules for.
const MIRRORS: &[&str] = &[
   "fixupx.com",
   "fixvx.com",
   "fxtwitter.com",
   "vxtwitter.com",
   "goyimx.com",
   "tnktok.com",
   "vxtiktok.com",
   "tfxktok.com",
];
const AMAZON: &[&str] = &["amazon.*"];

/// Parameters that track only on some hosts. Elsewhere short names like `t`
/// are often real, such as a YouTube start time.
struct Site {
   domains: &'static [&'static str],
   params:  &'static [&'static str],
}

const SITES: &[Site] = &[
   Site {
      domains: TWITTER,
      params:  &["s", "t"],
   },
   Site {
      domains: TIKTOK,
      params:  &["s", "t"],
   },
   Site {
      domains: &["youtube.com", "youtu.be"],
      params:  &["feature", "pp", "si"],
   },
   Site {
      domains: &["spotify.com", "soundcloud.com"],
      params:  &["si"],
   },
   Site {
      domains: AMAZON,
      params:  &[
         "ref",
         "ref_*",
         "tag",
         "psc",
         "th",
         "content-id",
         "pd_rd_*",
         "pf_rd_*",
         "crid",
         "dib",
         "dib_tag",
         "sprefix",
         "qid",
         "sr",
         "linkCode",
         "linkId",
         "camp",
         "creative",
         "creativeASIN",
         "_encoding",
         "__mk_*",
         "ascsubtag",
         "social_share",
         "dchild",
         "rnid",
         "aaxitk",
         "hsa_cr_id",
         "colid",
         "coliid",
         "refRID",
         "spIA",
         "skipTwisterOG",
         "starsLeft",
      ],
   },
   Site {
      domains: &["reddit.com"],
      params:  &["share_id", "rdt", "ref_campaign", "ref_source"],
   },
   Site {
      domains: &["instagram.com", "threads.net", "threads.com"],
      params:  &[
         "xmt", "slof", "cnvx", "igsi", "evlk", "stkn", "rpxt", "srtk", "dlrf", "xtok", "vrfl",
         "obrf", "exln", "psln", "cplk", "mdxt",
      ],
   },
   Site {
      domains: &["facebook.com", "fb.watch"],
      params:  &[
         "mibextid",
         "__cft__*",
         "__tn__",
         "rdid",
         "share_url",
         "sfnsn",
      ],
   },
   Site {
      domains: &["google.*"],
      params:  &[
         "ved", "ei", "sca_esv", "sca_upv", "sxsrf", "gs_*", "oq", "aqs", "sourceid", "ie", "rlz",
         "uact", "sclient", "bih", "biw", "client",
      ],
   },
   Site {
      domains: &["linkedin.com"],
      params:  &[
         "trk",
         "trkInfo",
         "trackingId",
         "rcm",
         "lipi",
         "refId",
         "midToken",
         "midSig",
         "eid",
         "originalSubdomain",
      ],
   },
   Site {
      domains: &["ebay.*"],
      params:  &[
         "_trkparms",
         "_trksid",
         "hash",
         "amdata",
         "mkcid",
         "mkevt",
         "mkrid",
         "campid",
         "customid",
         "toolid",
         "_from",
      ],
   },
   Site {
      domains: &["aliexpress.*", "aliexpress.us"],
      params:  &[
         "spm",
         "scm",
         "aff_*",
         "algo_*",
         "pdp_*",
         "utparam",
         "gps-id",
         "pvid",
         "btsid",
         "sk",
         "gatewayAdapt",
      ],
   },
];

/// Whether `host` is one of `domains` or under one. `name.*` stands for
/// `name` under any country domain, such as `amazon.co.jp`.
fn on(host: &str, domains: &[&str]) -> bool {
   domains.iter().any(|domain| {
      let Some(name) = domain.strip_suffix(".*") else {
         return host == *domain
            || host
               .strip_suffix(domain)
               .is_some_and(|rest| rest.ends_with('.'));
      };
      let labels = host.split('.').collect::<Vec<_>>();
      labels
         .iter()
         .rposition(|label| *label == name)
         .is_some_and(|at| {
            let tld = &labels[at + 1..];
            (1..=2).contains(&tld.len()) && tld.iter().all(|label| (2..=3).contains(&label.len()))
         })
   })
}

fn matches(pattern: &str, key: &str) -> bool {
   pattern
      .strip_suffix('*')
      .map_or(pattern == key, |prefix| key.starts_with(prefix))
}

fn tracker(key: &str, host: &str) -> bool {
   EVERYWHERE.iter().any(|pattern| matches(pattern, key))
      || SITES
         .iter()
         .filter(|site| on(host, site.domains))
         .any(|site| site.params.iter().any(|pattern| matches(pattern, key)))
}

/// Whether `path` is a post on X or TikTok. Those take no query, so every
/// parameter is a share tracker, including ones added after this list.
fn post(host: &str, path: &str) -> bool {
   let id_after = |marker: &str| {
      path
         .split_once(marker)
         .is_some_and(|(_, id)| id.starts_with(|c: char| c.is_ascii_digit()))
   };
   (on(host, TWITTER) && id_after("/status/"))
      || (on(host, TIKTOK) && (id_after("/video/") || id_after("/photo/")))
}

/// `%XX` escapes decoded, or `None` for a malformed escape or bad UTF-8.
fn percent_decoded(text: &str) -> Option<String> {
   let bytes = text.as_bytes();
   let mut out = Vec::with_capacity(bytes.len());
   let mut at = 0;
   while at < bytes.len() {
      if bytes[at] == b'%' {
         let hex = text.get(at + 1..at + 3)?;
         out.push(u8::from_str_radix(hex, 16).ok()?);
         at += 3;
      } else {
         out.push(bytes[at]);
         at += 1;
      }
   }
   String::from_utf8(out).ok()
}

/// `url` up to its query, the query and the fragment with its `#`.
fn parts(url: &str) -> (&str, Option<&str>, &str) {
   let (before, fragment) = url.split_at(url.find('#').unwrap_or(url.len()));
   before
      .split_once('?')
      .map_or((before, None, fragment), |(base, query)| (base, Some(query), fragment))
}

/// `base`'s scheme and authority, then its path, which is empty without one.
fn split_origin(base: &str) -> (&str, &str) {
   let authority_at = base.find("//").map_or(base.len(), |start| start + 2);
   let path_at = base[authority_at..]
      .find('/')
      .map_or(base.len(), |at| authority_at + at);
   base.split_at(path_at)
}

fn host_of(origin: &str) -> String {
   let authority = origin
      .split_once("//")
      .map_or("", |(_, authority)| authority);
   authority
      .rsplit('@')
      .next()
      .unwrap_or_default()
      .split(':')
      .next()
      .unwrap_or_default()
      .trim_end_matches('.')
      .to_ascii_lowercase()
}

fn hits(pattern: &Pattern, text: &str) -> bool {
   !pattern.find(text).is_empty()
}

/// `url` without what the downloaded `rules` name. One without a query is left
/// alone.
fn clean_by(rules: &[RuleSet], url: &str) -> String {
   let (base, query, fragment) = parts(url);
   let Some(query) = query.filter(|query| query.split('&').any(|pair| !pair.is_empty())) else {
      return url.to_owned();
   };
   // The patterns expect the `/` a parsed URL always has after its host.
   let slash = if split_origin(base).1.is_empty() {
      "/"
   } else {
      ""
   };
   let mut href = format!("{base}{slash}?{query}{fragment}");
   let mut changed = false;
   for rule in rules {
      if !hits(&rule.url, &href) || rule.exceptions.iter().any(|except| hits(except, &href)) {
         continue;
      }
      if let (base, Some(query), fragment) = parts(&href)
         && !rule.params.is_empty()
      {
         let pairs = query.split('&').collect::<Vec<_>>();
         let kept = pairs
            .iter()
            .filter(|pair| {
               let raw = pair.split('=').next().unwrap_or_default().replace('+', " ");
               let key = percent_decoded(&raw).unwrap_or(raw);
               pair.is_empty() || !rule.params.iter().any(|param| hits(param, &key))
            })
            .copied()
            .collect::<Vec<_>>();
         if kept.len() != pairs.len() {
            let mark = if kept.is_empty() { "" } else { "?" };
            href = format!("{base}{mark}{}{fragment}", kept.join("&"));
            changed = true;
         }
      }
      for raw in &rule.raw {
         let cut = raw.replace(&href, "");
         if cut != href {
            href = cut;
            changed = true;
         }
      }
   }
   if changed { href } else { url.to_owned() }
}

fn clean_url(url: &str) -> String {
   RULES.with_borrow(|rules| {
      if rules.is_empty() || on(&host_of(split_origin(parts(url).0).0), MIRRORS) {
         clean(url)
      } else {
         clean_by(rules, url)
      }
   })
}

fn clean(url: &str) -> String {
   let (base, query, fragment) = parts(url);
   let (origin, path) = split_origin(base);
   let host = host_of(origin);
   let host = host.as_str();
   // Amazon puts a `ref=` segment last in product and search paths.
   let path = if on(host, AMAZON) {
      path.split_once("/ref=").map_or(path, |(kept, _)| kept)
   } else {
      path
   };
   let post = post(host, path);
   let pairs = query.map_or_else(Vec::new, |query| query.split('&').collect());
   let kept = pairs
      .iter()
      .filter(|pair| {
         !post
            && !pair.is_empty()
            && percent_decoded(pair.split('=').next().unwrap_or_default())
               .is_none_or(|key| !tracker(&key, host))
      })
      .copied()
      .collect::<Vec<_>>();
   if kept.len() == pairs.len() && path.len() + origin.len() == base.len() {
      return url.to_owned();
   }
   let mut cleaned = format!("{origin}{path}");
   if !kept.is_empty() {
      cleaned.push('?');
      cleaned.push_str(&kept.join("&"));
   }
   cleaned.push_str(fragment);
   cleaned
}

/// Whether `text` has a query or an Amazon `ref=` segment to clean, so most
/// messages skip [`clean_links`].
fn may_track(text: &str) -> bool {
   text.contains('?') || text.contains("/ref=")
}

const fn stops(byte: u8) -> bool {
   byte.is_ascii_whitespace() || matches!(byte, b'<' | b'>' | b'(' | b')' | b'`' | b'|')
}

/// The length of the link starting at `text`, which starts with a scheme,
/// taking balanced parentheses like a Wikipedia URL.
fn link_length(text: &str) -> usize {
   let bytes = text.as_bytes();
   let mut at = 0;
   while at < bytes.len() {
      if !stops(bytes[at]) {
         at += 1;
         continue;
      }
      if bytes[at] != b'(' {
         break;
      }
      let inner = bytes[at + 1..]
         .iter()
         .position(|byte| stops(*byte))
         .map(|offset| at + 1 + offset);
      match inner {
         Some(close) if bytes[close] == b')' => at = close + 1,
         _ => break,
      }
   }
   at
}

/// The punctuation after a link that belongs to the sentence. An underscore
/// stays with the link, since a real value can end in one.
fn trailing(link: &str) -> usize {
   let mut rest = link;
   loop {
      if let Some(stripped) = rest.strip_suffix("~~") {
         rest = stripped;
      } else if let Some(stripped) =
         rest.strip_suffix(['.', ',', '!', '?', ';', ':', ']', '"', '\'', '*'])
      {
         rest = stripped;
      } else {
         return link.len() - rest.len();
      }
   }
}

fn clean_links(text: &str) -> String {
   let mut out = String::with_capacity(text.len());
   let mut rest = text;
   loop {
      let lower = rest.to_ascii_lowercase();
      let start = [lower.find("https://"), lower.find("http://")]
         .into_iter()
         .flatten()
         .min();
      let Some(start) = start else {
         out.push_str(rest);
         return out;
      };
      out.push_str(&rest[..start]);
      let link = &rest[start..start + link_length(&rest[start..])];
      let (url, suffix) = link.split_at(link.len() - trailing(link));
      out.push_str(&clean_url(url));
      out.push_str(suffix);
      rest = &rest[start + link.len()..];
   }
}

/// The patterns in `provider`'s list `key`, each wrapped in `around`, without
/// the ones the host can't read.
fn patterns(provider: &Value, key: &str, around: (&str, &str)) -> Vec<Pattern> {
   let (before, after) = around;
   provider
      .get(key)
      .map(|list| list.items())
      .unwrap_or_default()
      .iter()
      .filter_map(|source| {
         let source = source.text()?;
         Pattern::parse(
            &format!("{before}{source}{after}"),
            PatternFlags::IGNORE_CASE,
         )
         .ok()
      })
      .collect()
}

/// The rule sets in ClearURLs' `data.min.json`, in its order.
fn rule_sets(data: &Value) -> Vec<RuleSet> {
   data
      .get("providers")
      .map(|providers| providers.entries())
      .unwrap_or_default()
      .into_iter()
      .filter_map(|(_, provider)| {
         let url = provider.get("urlPattern")?.text()?;
         Some(RuleSet {
            url:        Pattern::parse(&url, PatternFlags::IGNORE_CASE).ok()?,
            exceptions: patterns(&provider, "exceptions", ("", "")),
            params:     patterns(&provider, "rules", ("^(?:", ")$")),
            raw:        patterns(&provider, "rawRules", ("", "")),
         })
      })
      .collect()
}

async fn download() -> Result<Vec<RuleSet>, String> {
   let response = fetch(http::Request {
      method:  http::Method::Get,
      url:     RULES_URL.to_owned(),
      headers: Vec::new(),
      body:    None,
   })
   .await
   .map_err(|err| format!("{err:?}"))?;
   if !(200..300).contains(&response.status) {
      return Err(format!("HTTP {}", response.status));
   }
   let rules = Value::parse(&String::from_utf8_lossy(&response.body))
      .map(|data| rule_sets(&data))
      .unwrap_or_default();
   if rules.is_empty() {
      return Err("no rules in the answer".to_owned());
   }
   Ok(rules)
}

/// The handles that keep the plugin's hooks registered.
struct Hooks {
   _send: SendHook,
   _edit: Interceptor,
}

thread_local! {
   static HOOKS: RefCell<Option<Hooks>> = const { RefCell::new(None) };
   static RULES: RefCell<Vec<RuleSet>> = const { RefCell::new(Vec::new()) };
}

struct ClearUrls;

#[sunbird_sdk::plugin(
   grants: [messages, discord_write, http],
   description: "Automatically removes tracking elements from URLs you send",
   version: "0.5.2",
   min_sunbird: "2027.01.02.0130",
   author: "amaanq",
)]
impl Plugin for ClearUrls {
   async fn init() -> Result<(), String> {
      HOOKS.set(Some(Hooks {
         _send: hook_send(0),
         _edit: intercept_requests(0, &Route {
            method:   Some(Method::Patch),
            endpoint: Api::Message.into(),
         }),
      }));
      defer(0, 0);
      Ok(())
   }

   async fn deferred(_tag: u32, _id: u64) {
      match download().await {
         Ok(rules) => RULES.set(rules),
         Err(why) => {
            write(
               Level::Warn,
               &format!("ClearURLs' rules didn't download, using the built-in ones: {why}"),
            )
         },
      }
   }

   fn send(_tag: u32, text: String, _place: Place) -> Verdict {
      if !may_track(&text) {
         return Verdict::Keep;
      }
      let cleaned = clean_links(&text);
      if cleaned == text {
         Verdict::Keep
      } else {
         Verdict::Replace(cleaned)
      }
   }

   fn discord_request(_tag: u32, _request: Request, body: &Body) -> RequestVerdict {
      // Only an edit of the text has one.
      for message in body.messages() {
         if let Some(text) = message.content().filter(|text| may_track(text)) {
            let cleaned = clean_links(&text);
            if cleaned != text {
               let _ = message.set_content(&cleaned);
            }
         }
      }
      RequestVerdict::Keep
   }
}
