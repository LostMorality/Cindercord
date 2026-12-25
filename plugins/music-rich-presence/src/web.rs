//! Web requests and the URL text around them.

use crate::sunbird::plugin::{
   http::{
      Method,
      Request,
      fetch,
   },
   json::Value,
};

pub struct Answer {
   pub status: u16,
   pub body:   String,
}

impl Answer {
   pub fn ok(&self) -> bool {
      (200..300).contains(&self.status)
   }

   pub fn json(&self) -> Result<Value, String> {
      Value::parse(&self.body).ok_or_else(|| "the answer is not JSON".to_owned())
   }
}

pub async fn get(url: String, headers: &[(&str, &str)]) -> Result<Answer, String> {
   let response = fetch(Request {
      method: Method::Get,
      url,
      headers: headers
         .iter()
         .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
         .collect(),
      body: None,
   })
   .await
   .map_err(|err| format!("{err:?}"))?;
   Ok(Answer {
      status: response.status,
      body:   String::from_utf8_lossy(&response.body).into_owned(),
   })
}

/// `text` as `encodeURIComponent` writes it.
pub fn encode(text: &str) -> String {
   escape(text, |byte| {
      byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte)
   })
}

/// `text` with what a URL can't hold percent-encoded, as parsing it as a URL
/// does.
pub fn tidy(text: &str) -> String {
   escape(text, |byte| {
      byte.is_ascii_graphic() && !b"\"<>\\^`{|}".contains(&byte)
   })
}

fn escape(text: &str, keep: impl Fn(u8) -> bool) -> String {
   let mut out = String::with_capacity(text.len());
   for byte in text.bytes() {
      if keep(byte) {
         out.push(char::from(byte));
      } else {
         out.push_str(&format!("%{byte:02X}"));
      }
   }
   out
}
