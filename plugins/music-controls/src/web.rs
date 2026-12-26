use crate::sunbird::plugin::http::{
   Method,
   Request,
   Response,
   fetch,
};

/// `pairs` as a query, encoded as `URLSearchParams` does.
pub fn query(pairs: &[(&str, &str)]) -> String {
   let mut query = String::new();
   for (key, value) in pairs {
      if !query.is_empty() {
         query.push('&');
      }
      query.push_str(key);
      query.push('=');
      for byte in value.bytes() {
         match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'*' | b'-' | b'.' | b'_' => {
               query.push(char::from(byte));
            },
            b' ' => query.push('+'),
            _ => query.push_str(&format!("%{byte:02X}")),
         }
      }
   }
   query
}

pub async fn read(url: String) -> Result<Response, String> {
   fetch(Request {
      method: Method::Get,
      url,
      headers: Vec::new(),
      body: None,
   })
   .await
   .map_err(String::from)
}
