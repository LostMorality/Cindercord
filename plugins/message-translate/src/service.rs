//! Google Translate, as the original asks it.

use crate::sunbird::plugin::{
   http::{
      FetchError,
      Method,
      Request,
      fetch,
   },
   json::Value,
};

pub struct Answer {
   /// The language Google found the text to be in.
   pub source:     String,
   pub confidence: Option<f64>,
   pub text:       String,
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

pub async fn translate(text: &str, target: &str) -> Result<Answer, String> {
   let response = fetch(Request {
      method:  Method::Get,
      url:     format!(
         "https://translate.googleapis.com/translate_a/single?client=gtx&sl=auto&tl={}&dt=t&dj=1&\
          q={}",
         url_encode(target),
         url_encode(text)
      ),
      headers: vec![],
      body:    None,
   })
   .await
   // The network's own words may quote the address, and with it the text.
   .map_err(|err| {
      match err {
         FetchError::BadUrl => "the address is refused",
         FetchError::Timeout => "no answer in time",
         FetchError::TooLarge => "the answer is too large",
         FetchError::Network(_) => "the network failed",
      }
   })?;
   if !(200..300).contains(&response.status) {
      return Err(format!("Translation API returned {}", response.status));
   }
   let read = || {
      let answer = Value::parse(std::str::from_utf8(&response.body).ok()?)?;
      Some(Answer {
         source:     answer.get("src")?.text()?,
         confidence: answer.get("confidence").and_then(|value| value.number()),
         text:       answer
            .get("sentences")?
            .items()
            .iter()
            .filter_map(|sentence| sentence.get("trans")?.text())
            .collect(),
      })
   };
   read().ok_or_else(|| "the answer could not be read".to_owned())
}
