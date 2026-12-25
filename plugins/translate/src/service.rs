//! The services that translate.

use std::cell::Cell;

use crate::{
   Direction,
   LanguageSetting,
   Options,
   SERVICE,
   Service,
   ToJson as _,
   Translation,
   languages::{
      self,
      Language,
      deepl_to_google,
   },
   reset_languages,
   sunbird::plugin::{
      http::{
         Method,
         Request,
         Response,
         fetch,
      },
      json::Value,
      log::{
         Level,
         write,
      },
      settings,
      ui::toast,
   },
};

const GOOGLE_KEY: &str = "AIzaSyDLEeFI5OtFBwYBIoK_jj5m32rZK5CkCXA";
const FAILED: &str = "Something went wrong. If this issue persists, please check the console or \
                      ask for help in the support server.";

thread_local! {
   static QUOTA_TOLD: Cell<bool> = const { Cell::new(false) };
}

/// Why there is no translation.
enum Failure {
   /// What the user is told.
   Told(String),
   /// What only the log says.
   Logged(String),
}

/// `text` translated, or `None` with the user told why.
pub async fn translate(direction: Direction, text: &str) -> Option<Translation> {
   let options = Options::load();
   let (input, output) = match direction {
      Direction::Received => {
         (
            LanguageSetting::ReceivedInput,
            LanguageSetting::ReceivedOutput,
         )
      },
      Direction::Sent => (LanguageSetting::SentInput, LanguageSetting::SentOutput),
   };
   let (from, to) = (input.load(options.service), output.load(options.service));
   let translated = match options.service {
      Service::Google => google(text, &from, &to).await,
      Service::Kagi => kagi(&options.kagi_session, text, &from, &to).await,
      Service::Deepl | Service::DeeplPro => deepl(&options, text, &from, &to).await,
   };
   match translated {
      Ok(translation) => Some(translation),
      Err(Failure::Told(reason)) => {
         write(Level::Error, &reason);
         toast(&reason);
         None
      },
      Err(Failure::Logged(reason)) => {
         write(
            Level::Error,
            &format!("Failed to translate ({from} -> {to}): {reason}"),
         );
         toast(FAILED);
         None
      },
   }
}

/// The name `language` has in `known`, else its code.
fn name_of(known: &[Language], language: String) -> String {
   known
      .iter()
      .find(|(code, _)| *code == language)
      .map_or(language, |(_, name)| (*name).to_owned())
}

fn body(response: &Response) -> String {
   String::from_utf8_lossy(&response.body).into_owned()
}

fn unreadable() -> Failure {
   Failure::Logged("the answer could not be read".to_owned())
}

async fn google(text: &str, from: &str, to: &str) -> Result<Translation, Failure> {
   let query = [
      ("params.client", "gtx"),
      ("dataTypes", "TRANSLATION"),
      ("key", GOOGLE_KEY),
      ("query.sourceLanguage", from),
      ("query.targetLanguage", to),
      ("query.text", text),
   ]
   .iter()
   .map(|(name, value)| format!("{name}={}", url_encode(value)))
   .collect::<Vec<_>>()
   .join("&");
   let response = fetch(Request {
      method:  Method::Get,
      url:     format!("https://translate-pa.googleapis.com/v1/translate?{query}"),
      headers: vec![],
      body:    None,
   })
   .await
   .map_err(|err| Failure::Logged(String::from(err)))?;
   if !(200..300).contains(&response.status) {
      return Err(Failure::Logged(response.status.to_string()));
   }
   let answer = Value::parse(&body(&response)).ok_or_else(unreadable)?;
   let field = |key| answer.get(key).and_then(|value| value.text());
   Ok(Translation {
      text: field("translation").ok_or_else(unreadable)?,
      from: name_of(
         &languages::GOOGLE,
         field("sourceLanguage").unwrap_or_default(),
      ),
   })
}

async fn deepl(
   options: &Options,
   text: &str,
   from: &str,
   to: &str,
) -> Result<Translation, Failure> {
   if options.deepl_api_key.is_empty() {
      toast("DeepL API key is not set. Resetting to Google");
      settings::set(SERVICE, &settings::Value::Text("google".to_owned()));
      reset_languages();
      return google(text, deepl_to_google(from), deepl_to_google(to)).await;
   }
   let host = if options.service == Service::DeeplPro {
      "api"
   } else {
      "api-free"
   };
   let source = from.split('-').next().unwrap_or(from);
   let response = fetch(Request {
      method:  Method::Post,
      url:     format!("https://{host}.deepl.com/v2/translate"),
      headers: vec![
         ("Content-Type".to_owned(), "application/json".to_owned()),
         (
            "Authorization".to_owned(),
            format!("DeepL-Auth-Key {}", options.deepl_api_key),
         ),
      ],
      body:    Some(
         // Left out, DeepL finds the language itself.
         if source.is_empty() {
            format!(
               r#"{{"text":[{}],"target_lang":{}}}"#,
               text.to_owned().to_json(),
               to.to_owned().to_json()
            )
         } else {
            format!(
               r#"{{"text":[{}],"target_lang":{},"source_lang":{}}}"#,
               text.to_owned().to_json(),
               to.to_owned().to_json(),
               source.to_owned().to_json()
            )
         }
         .into_bytes(),
      ),
   })
   .await
   .map_err(|err| {
      Failure::Told(format!(
         "Failed to connect to DeepL API: {}",
         String::from(err)
      ))
   })?;
   match response.status {
      200 => {},
      403 => return Err(Failure::Told("Invalid DeepL API key or version".to_owned())),
      456 => {
         if !QUOTA_TOLD.replace(true) {
            toast("Deepl API quota exceeded. Falling back to Google Translate");
         }
         return google(text, deepl_to_google(from), deepl_to_google(to)).await;
      },
      status => return Err(Failure::Logged(format!("{status} {}", body(&response)))),
   }
   let first = Value::parse(&body(&response))
      .and_then(|answer| answer.get("translations")?.items().into_iter().next())
      .ok_or_else(unreadable)?;
   let field = |key| first.get(key).and_then(|value| value.text());
   Ok(Translation {
      text: field("text").ok_or_else(unreadable)?,
      from: name_of(
         &languages::DEEPL,
         field("detected_source_language").unwrap_or_default(),
      ),
   })
}

async fn kagi(session: &str, text: &str, from: &str, to: &str) -> Result<Translation, Failure> {
   let response = fetch(Request {
      method:  Method::Post,
      url:     "https://translate.kagi.com/api/translate".to_owned(),
      headers: vec![
         ("Content-Type".to_owned(), "application/json".to_owned()),
         (
            "Cookie".to_owned(),
            format!("kagi_session={}", session.trim()),
         ),
      ],
      body:    Some(
         format!(
            r#"{{"text":{},"from":{},"to":{},"model":"standard"}}"#,
            text.to_owned().to_json(),
            from.to_owned().to_json(),
            to.to_owned().to_json()
         )
         .into_bytes(),
      ),
   })
   .await
   .map_err(|err| Failure::Logged(String::from(err)))?;
   match response.status {
      200 => {},
      401 => {
         return Err(Failure::Told(
            "Invalid or expired Kagi session token".to_owned(),
         ));
      },
      status => return Err(Failure::Logged(format!("{status} {}", body(&response)))),
   }
   let answer = Value::parse(&body(&response)).ok_or_else(unreadable)?;
   Ok(Translation {
      text: answer
         .get("translation")
         .and_then(|text| text.text())
         .ok_or_else(unreadable)?,
      from: answer
         .get("detected_language")
         .and_then(|language| language.get("label")?.text())
         .unwrap_or_default(),
   })
}

fn url_encode(value: &str) -> String {
   let mut out = String::with_capacity(value.len());
   for byte in value.as_bytes() {
      match *byte {
         b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
            out.push(*byte as char)
         },
         _ => out.push_str(&format!("%{byte:02X}")),
      }
   }
   out
}
