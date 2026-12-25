//! `local-sockets`: a WebSocket client (RFC 6455) and UDP datagrams, to
//! 127.0.0.1 and nowhere else.

use std::{
   io::{
      self,
      Read,
      Write,
   },
   net::{
      Ipv4Addr,
      Shutdown,
      SocketAddr,
      TcpStream,
      UdpSocket,
   },
   sync::{
      Arc,
      Mutex,
      atomic::{
         AtomicBool,
         AtomicUsize,
         Ordering,
      },
   },
   thread,
   time::{
      Duration,
      Instant,
   },
};

use base64::{
   Engine as _,
   engine::general_purpose::STANDARD,
};
use futures::{
   StreamExt as _,
   channel::mpsc,
};
use wasmtime::component::{
   Accessor,
   HasSelf,
   Resource,
};

use crate::wasm::{
   Guest,
   bindings::sunbird::plugin::local_sockets::{
      self,
      SocketError as Error,
   },
   imports::owner,
   lock,
   session::off_thread,
};

const CONNECT: Duration = Duration::from_secs(3);
/// How long a full send buffer is waited on.
const WRITE: Duration = Duration::from_secs(3);
/// The same for the goodbye, which a plugin being turned off waits on.
const GOODBYE: Duration = Duration::from_millis(50);
const MAX_TEXT: usize = 1 << 20;
/// The most sockets one plugin has open, each with a thread that reads it.
const MAX_OPEN: usize = 16;
/// What fits a UDP datagram over IPv4.
const MAX_DATAGRAM: usize = 65507;
const MAX_HEAD: usize = 16 << 10;
/// Messages kept for a plugin that does not read them.
const UNREAD: usize = 64;

const CONTINUED: u8 = 0;
const TEXT: u8 = 1;
const BINARY: u8 = 2;
const CLOSE: u8 = 8;
const PING: u8 = 9;
const PONG: u8 = 10;

impl From<io::Error> for Error {
   fn from(err: io::Error) -> Self {
      match err.kind() {
         io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => Self::Timeout,
         io::ErrorKind::BrokenPipe
         | io::ErrorKind::ConnectionReset
         | io::ErrorKind::ConnectionAborted
         | io::ErrorKind::UnexpectedEof => Self::Closed,
         _ => Self::Failed(err.to_string()),
      }
   }
}

fn address(port: u16) -> Result<SocketAddr, Error> {
   if port == 0 {
      return Err(Error::Invalid);
   }
   Ok((Ipv4Addr::LOCALHOST, port).into())
}

fn desktop() -> Result<(), Error> {
   crate::platform()
      .filter(|platform| matches!(platform.host().0, "windows" | "macos" | "linux"))
      .map(drop)
      .ok_or(Error::NotOnThisPlatform)
}

fn random<const N: usize>() -> Result<[u8; N], Error> {
   let mut bytes = [0; N];
   getrandom::fill(&mut bytes).map_err(|err| Error::Failed(err.to_string()))?;
   Ok(bytes)
}

/// One frame from the client, which masks every payload.
fn frame(kind: u8, payload: &[u8], mask: [u8; 4]) -> Vec<u8> {
   let mut out = vec![0x80 | kind];
   match payload.len() {
      #[expect(clippy::cast_possible_truncation, reason = "it is under 0x7E")]
      len @ 0..0x7E => out.push(0x80 | len as u8),
      #[expect(clippy::cast_possible_truncation, reason = "it is no more than 0xFFFF")]
      len @ 0x7E..=0xFFFF => {
         out.push(0x80 | 0x7E);
         out.extend((len as u16).to_be_bytes());
      },
      len => {
         out.push(0x80 | 0x7F);
         out.extend((len as u64).to_be_bytes());
      },
   }
   out.extend(mask);
   out.extend(payload.iter().zip(mask.iter().cycle()).map(|(byte, mask)| byte ^ mask));
   out
}

/// One frame from the server: whether it ends its message, its kind and its
/// payload.
fn read_frame(from: &mut impl Read) -> io::Result<(bool, u8, Vec<u8>)> {
   let mut head = [0; 2];
   from.read_exact(&mut head)?;
   let broken = |why| Err(io::Error::new(io::ErrorKind::InvalidData, why));
   if head[0] & 0x70 != 0 || head[1] & 0x80 != 0 {
      return broken("not a server's frame");
   }
   let len = match head[1] {
      126 => {
         let mut len = [0; 2];
         from.read_exact(&mut len)?;
         u64::from(u16::from_be_bytes(len))
      },
      127 => {
         let mut len = [0; 8];
         from.read_exact(&mut len)?;
         u64::from_be_bytes(len)
      },
      len => u64::from(len),
   };
   let Some(len) = usize::try_from(len).ok().filter(|len| *len <= MAX_TEXT) else {
      return broken("a frame over 1 MiB");
   };
   let mut payload = vec![0; len];
   from.read_exact(&mut payload)?;
   Ok((head[0] & 0x80 != 0, head[0] & 0xF, payload))
}

/// What a server answers `key` with.
pub(crate) fn accept(key: &str) -> String {
   STANDARD.encode(sha1(
      format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11").as_bytes(),
   ))
}

#[expect(clippy::many_single_char_names, reason = "the standard's names")]
fn sha1(bytes: &[u8]) -> [u8; 20] {
   let mut state = [
      0x6745_2301_u32,
      0xEFCD_AB89,
      0x98BA_DCFE,
      0x1032_5476,
      0xC3D2_E1F0,
   ];
   let mut padded = bytes.to_vec();
   padded.push(0x80);
   padded.resize(padded.len().next_multiple_of(64), 0);
   if padded.len() - bytes.len() < 9 {
      padded.resize(padded.len() + 64, 0);
   }
   let end = padded.len() - 8;
   padded[end..].copy_from_slice(&(bytes.len() as u64 * 8).to_be_bytes());
   for block in padded.as_chunks::<64>().0 {
      let mut words = [0_u32; 80];
      for (word, bytes) in words.iter_mut().zip(block.as_chunks().0) {
         *word = u32::from_be_bytes(*bytes);
      }
      for at in 16..80 {
         words[at] = (words[at - 3] ^ words[at - 8] ^ words[at - 14] ^ words[at - 16]).rotate_left(1);
      }
      let [mut a, mut b, mut c, mut d, mut e] = state;
      for (at, word) in words.into_iter().enumerate() {
         let (mix, add) = match at {
            0..20 => ((b & c) | (!b & d), 0x5A82_7999),
            20..40 => (b ^ c ^ d, 0x6ED9_EBA1),
            40..60 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
            _ => (b ^ c ^ d, 0xCA62_C1D6_u32),
         };
         let next = a
            .rotate_left(5)
            .wrapping_add(mix)
            .wrapping_add(e)
            .wrapping_add(add)
            .wrapping_add(word);
         (a, b, c, d, e) = (next, a, b.rotate_left(30), c, d);
      }
      for (into, add) in state.iter_mut().zip([a, b, c, d, e]) {
         *into = into.wrapping_add(add);
      }
   }
   let mut out = [0; 20];
   for (into, word) in out.as_chunks_mut::<4>().0.iter_mut().zip(state) {
      *into = word.to_be_bytes();
   }
   out
}

/// The answer's head up to its blank line, a byte at a time so that no frame
/// after it is taken along.
fn read_head(stream: &mut TcpStream, until: Instant) -> Result<String, Error> {
   let mut head = Vec::new();
   while !head.ends_with(b"\r\n\r\n") {
      let left = until.saturating_duration_since(Instant::now());
      if left.is_zero() {
         return Err(Error::Timeout);
      }
      if head.len() == MAX_HEAD {
         return Err(Error::Failed("the answer never ends".to_owned()));
      }
      stream.set_read_timeout(Some(left))?;
      let mut byte = [0];
      stream.read_exact(&mut byte)?;
      head.push(byte[0]);
   }
   String::from_utf8(head).map_err(|err| Error::Failed(err.to_string()))
}

fn upgraded(head: &str, key: &str) -> Result<(), Error> {
   let mut lines = head.split("\r\n");
   let status = lines.next().unwrap_or_default();
   if status.split(' ').nth(1) != Some("101") {
      return Err(Error::Failed(format!(
         "answered {}",
         status.chars().take(80).collect::<String>()
      )));
   }
   lines
      .filter_map(|line| line.split_once(':'))
      .any(|(name, value)| {
         name.eq_ignore_ascii_case("sec-websocket-accept") && value.trim() == accept(key)
      })
      .then_some(())
      .ok_or_else(|| Error::Failed("no WebSocket server".to_owned()))
}

/// Ends every read and write waiting on `stream`.
#[cfg(windows)]
fn cancel(stream: &TcpStream) {
   use std::{
      ffi::c_void,
      os::windows::io::AsRawSocket as _,
      ptr,
   };

   #[link(name = "kernel32")]
   unsafe extern "system" {
      fn CancelIoEx(file: *mut c_void, overlapped: *mut c_void) -> i32;
   }
   // A socket is a handle, as wide as a pointer.
   let Ok(socket) = usize::try_from(stream.as_raw_socket()) else {
      return;
   };
   let handle = ptr::with_exposed_provenance_mut(socket);
   // SAFETY: the socket is open, and null stands for all it waits on. Nothing
   // waiting is an error that changes nothing.
   unsafe { CancelIoEx(handle, ptr::null_mut()) };
}

/// One of the [`MAX_OPEN`] sockets of a plugin, given back on drop.
struct Slot(Arc<AtomicUsize>);

impl Slot {
   fn take(open: &Arc<AtomicUsize>) -> Result<Self, Error> {
      open
         .try_update(Ordering::AcqRel, Ordering::Acquire, |open| {
            (open < MAX_OPEN).then_some(open + 1)
         })
         .map(|_| Self(Arc::clone(open)))
         .map_err(|_| Error::Failed(format!("{MAX_OPEN} sockets are open already")))
   }
}

impl Drop for Slot {
   fn drop(&mut self) {
      self.0.fetch_sub(1, Ordering::AcqRel);
   }
}

struct Connection {
   /// Held by the plugin's socket and by the thread that reads it.
   _slot:  Slot,
   stream: TcpStream,
   /// Held for a whole frame.
   write:  Mutex<()>,
   closed: AtomicBool,
}

impl Connection {
   fn send(&self, kind: u8, payload: &[u8]) -> Result<(), Error> {
      let frame = frame(kind, payload, random()?);
      let writing = lock(&self.write);
      if self.closed.load(Ordering::Acquire) {
         return Err(Error::Closed);
      }
      let sent = (&self.stream).write_all(&frame);
      drop(writing);
      // Half a frame leaves nothing the other side can read after it.
      sent.inspect_err(|_| self.end()).map_err(Into::into)
   }

   fn end(&self) {
      self.closed.store(true, Ordering::Release);
      let _ = self.stream.shutdown(Shutdown::Both);
      // On Windows a read already waiting would go on until the other side
      // closes too, and its thread with it.
      #[cfg(windows)]
      cancel(&self.stream);
   }

   fn serve(&self, texts: &mut mpsc::Sender<String>) {
      let mut message = Vec::new();
      let mut is_text = false;
      let mut left_out = false;
      while let Ok((last, kind, payload)) = read_frame(&mut &self.stream) {
         match kind {
            CLOSE => {
               let _ = self.send(CLOSE, &payload[..payload.len().min(2)]);
               break;
            },
            PING => {
               if self.send(PONG, &payload).is_err() {
                  break;
               }
            },
            PONG => {},
            CONTINUED | TEXT | BINARY => {
               if kind != CONTINUED {
                  message.clear();
                  is_text = kind == TEXT;
               }
               if message.len() + payload.len() > MAX_TEXT {
                  break;
               }
               message.extend(payload);
               if !last {
                  continue;
               }
               let message = std::mem::take(&mut message);
               if is_text
                  && let Ok(text) = String::from_utf8(message)
                  && texts.try_send(text).is_err_and(|err| err.is_full())
                  && !std::mem::replace(&mut left_out, true)
               {
                  log::info!("local sockets: a plugin reads none of its messages, leaving some out");
               }
            },
            _ => break,
         }
      }
      self.end();
   }
}

pub struct WebSocket {
   connection: Arc<Connection>,
   texts:      Arc<futures::lock::Mutex<mpsc::Receiver<String>>>,
}

impl Drop for WebSocket {
   fn drop(&mut self) {
      if self.connection.write.try_lock().is_ok() {
         let _ = self.connection.stream.set_write_timeout(Some(GOODBYE));
         // Going away.
         let _ = self.connection.send(CLOSE, &1001_u16.to_be_bytes());
      }
      self.connection.end();
   }
}

impl WebSocket {
   fn connect(port: u16, path: &str, open: &Arc<AtomicUsize>) -> Result<Self, Error> {
      let address = address(port)?;
      if !path.starts_with('/') || path.len() > 2048 || !path.bytes().all(|byte| byte.is_ascii_graphic())
      {
         return Err(Error::Invalid);
      }
      let slot = Slot::take(open)?;
      let until = Instant::now() + CONNECT;
      let mut stream = TcpStream::connect_timeout(&address, CONNECT)?;
      stream.set_nodelay(true)?;
      stream.set_write_timeout(Some(WRITE))?;
      let key = STANDARD.encode(random::<16>()?);
      stream.write_all(
         format!(
            "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: \
             Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
         )
         .as_bytes(),
      )?;
      upgraded(&read_head(&mut stream, until)?, &key)?;
      stream.set_read_timeout(None)?;
      let connection = Arc::new(Connection {
         _slot: slot,
         stream,
         write: Mutex::new(()),
         closed: AtomicBool::new(false),
      });
      let (mut texts, received) = mpsc::channel(UNREAD - 1);
      let serving = Arc::clone(&connection);
      thread::Builder::new()
         .name("sunbird-local-socket".to_owned())
         .spawn(move || serving.serve(&mut texts))?;
      Ok(Self {
         connection,
         texts: Arc::new(futures::lock::Mutex::new(received)),
      })
   }
}

fn datagram(port: u16, bytes: &[u8]) -> Result<(), Error> {
   let address = address(port)?;
   if bytes.len() > MAX_DATAGRAM {
      return Err(Error::TooLarge);
   }
   UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?.send_to(bytes, address)?;
   Ok(())
}

fn no_thread() -> Error {
   Error::Failed("no thread".to_owned())
}

impl local_sockets::Host for Guest {}

impl local_sockets::HostWebSocket for Guest {
   fn drop(&mut self, socket: Resource<WebSocket>) -> wasmtime::Result<()> {
      self.table.delete(socket)?;
      Ok(())
   }
}

impl<T: Send> local_sockets::HostWithStore<T> for HasSelf<Guest> {
   async fn send_datagram(
      accessor: &Accessor<T, Self>,
      port: u16,
      bytes: Vec<u8>,
   ) -> Result<(), Error> {
      desktop()?;
      off_thread(&owner(accessor), move || datagram(port, &bytes))
         .await
         .ok_or_else(no_thread)?
   }
}

impl<T: Send> local_sockets::HostWebSocketWithStore<T> for HasSelf<Guest> {
   async fn connect(
      accessor: &Accessor<T, Self>,
      port: u16,
      path: String,
   ) -> Result<Resource<WebSocket>, Error> {
      desktop()?;
      let plugin = owner(accessor);
      let open = Arc::clone(&plugin.sockets);
      let socket = off_thread(&plugin, move || WebSocket::connect(port, &path, &open))
         .await
         .ok_or_else(no_thread)??;
      accessor
         .with(|mut access| access.get().table.push(socket))
         .map_err(|err| Error::Failed(err.to_string()))
   }

   async fn send(
      accessor: &Accessor<T, Self>,
      socket: Resource<WebSocket>,
      text: String,
   ) -> Result<(), Error> {
      if text.len() > MAX_TEXT {
         return Err(Error::TooLarge);
      }
      let connection = accessor
         .with(|mut access| {
            access
               .get()
               .table
               .get(&socket)
               .map(|socket| Arc::clone(&socket.connection))
         })
         .map_err(|_| Error::Closed)?;
      off_thread(&owner(accessor), move || {
         connection.send(TEXT, text.as_bytes())
      })
      .await
      .ok_or_else(no_thread)?
   }

   async fn receive(
      accessor: &Accessor<T, Self>,
      socket: Resource<WebSocket>,
   ) -> Result<String, Error> {
      let texts = accessor
         .with(|mut access| {
            access
               .get()
               .table
               .get(&socket)
               .map(|socket| Arc::clone(&socket.texts))
         })
         .map_err(|_| Error::Closed)?;
      let mut texts = texts.lock().await;
      texts.next().await.ok_or(Error::Closed)
   }
}

#[cfg(test)]
mod tests {
   use std::net::TcpListener;

   use super::*;

   /// Reads a masked client frame.
   fn from_client(stream: &mut TcpStream) -> (u8, Vec<u8>) {
      let mut head = [0; 2];
      stream.read_exact(&mut head).unwrap();
      assert_ne!(head[1] & 0x80, 0, "a client masks");
      let len = match head[1] & 0x7F {
         126 => {
            let mut len = [0; 2];
            stream.read_exact(&mut len).unwrap();
            usize::from(u16::from_be_bytes(len))
         },
         len => usize::from(len),
      };
      let mut mask = [0; 4];
      stream.read_exact(&mut mask).unwrap();
      let mut payload = vec![0; len];
      stream.read_exact(&mut payload).unwrap();
      for (byte, mask) in payload.iter_mut().zip(mask.iter().cycle()) {
         *byte ^= mask;
      }
      (head[0], payload)
   }

   fn greet(listener: &TcpListener) -> (TcpStream, String) {
      let (mut stream, _) = listener.accept().unwrap();
      let head = read_head(&mut stream, Instant::now() + CONNECT).unwrap();
      let key = head
         .split("\r\n")
         .find_map(|line| line.strip_prefix("Sec-WebSocket-Key: "))
         .unwrap();
      let answer = format!(
         "HTTP/1.1 101 Switching Protocols\r\nupgrade: websocket\r\nsec-websocket-accept: \
          {}\r\n\r\n",
         accept(key)
      );
      stream.write_all(answer.as_bytes()).unwrap();
      (stream, head)
   }

   #[test]
   fn hashes_as_the_specs_say() {
      let hex = |bytes: &[u8]| crate::hex(bytes);
      assert_eq!(hex(&sha1(b"abc")), "a9993e364706816aba3e25717850c26c9cd0d89d");
      assert_eq!(hex(&sha1(b"")), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
      assert_eq!(
         hex(&sha1(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq")),
         "84983e441c3bd26ebaae4aa1f95129e5e54670f1"
      );
      assert_eq!(
         accept("dGhlIHNhbXBsZSBub25jZQ=="),
         "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
      );
   }

   #[test]
   fn talks_to_a_server_until_it_leaves() {
      let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
      let port = listener.local_addr().unwrap().port();
      let server = thread::spawn(move || {
         let (mut stream, head) = greet(&listener);
         assert!(head.starts_with("GET /?client=Test HTTP/1.1\r\n"), "{head}");
         assert_eq!(from_client(&mut stream), (0x81, b"hello".to_vec()));
         let long = from_client(&mut stream);
         assert_eq!((long.0, long.1.len()), (0x81, 300));
         // A ping between the two halves of a message, after one that is no text.
         stream.write_all(b"\x82\x02no\x01\x03one\x89\x02hi\x80\x04 two").unwrap();
         assert_eq!(from_client(&mut stream), (0x8A, b"hi".to_vec()));
         stream.write_all(b"\x88\x02\x03\xe8").unwrap();
         assert_eq!(from_client(&mut stream), (0x88, vec![3, 0xE8]));
      });
      let socket = WebSocket::connect(port, "/?client=Test", &Arc::default()).unwrap();
      socket.connection.send(TEXT, b"hello").unwrap();
      socket.connection.send(TEXT, &[b'a'; 300]).unwrap();
      let received = futures::executor::block_on(async {
         let mut texts = socket.texts.lock().await;
         let received = (texts.next().await, texts.next().await);
         drop(texts);
         received
      });
      assert_eq!(received, (Some("one two".to_owned()), None));
      server.join().unwrap();
      assert!(matches!(
         socket.connection.send(TEXT, b"late"),
         Err(Error::Closed)
      ));
   }

   #[test]
   fn dropping_it_says_goodbye() {
      let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
      let port = listener.local_addr().unwrap().port();
      let server = thread::spawn(move || from_client(&mut greet(&listener).0));
      drop(WebSocket::connect(port, "/", &Arc::default()).unwrap());
      assert_eq!(server.join().unwrap(), (0x88, vec![3, 0xE9]));
   }

   #[test]
   fn refuses_what_is_no_websocket() {
      let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
      let port = listener.local_addr().unwrap().port();
      let server = thread::spawn(move || {
         let (mut stream, _) = listener.accept().unwrap();
         read_head(&mut stream, Instant::now() + CONNECT).unwrap();
         stream.write_all(b"HTTP/1.1 404 Not Found\r\n\r\n").unwrap();
      });
      assert!(matches!(
         WebSocket::connect(port, "/", &Arc::default()).map(drop),
         Err(Error::Failed(why)) if why == "answered HTTP/1.1 404 Not Found"
      ));
      server.join().unwrap();
      for path in ["", "x", "/a b", "/a\r\nHost: b"] {
         assert!(matches!(
            WebSocket::connect(port, path, &Arc::default()).map(drop),
            Err(Error::Invalid)
         ));
      }
      assert!(matches!(
         WebSocket::connect(0, "/", &Arc::default()).map(drop),
         Err(Error::Invalid)
      ));
   }

   #[test]
   fn a_plugin_has_only_so_many_open() {
      let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
      let port = listener.local_addr().unwrap().port();
      let server = thread::spawn(move || (0..=MAX_OPEN).map(|_| greet(&listener).0).collect::<Vec<_>>());
      let open = Arc::default();
      let connect = || WebSocket::connect(port, "/", &open);
      let mut sockets = (0..MAX_OPEN).map(|_| connect().unwrap()).collect::<Vec<_>>();
      assert!(matches!(connect().map(drop), Err(Error::Failed(_))));
      // Its thread, by now waiting on a server that never closes, gives the
      // place back.
      thread::sleep(Duration::from_millis(100));
      sockets.pop();
      let until = Instant::now() + CONNECT;
      while open.load(Ordering::Acquire) == MAX_OPEN && Instant::now() < until {
         thread::sleep(Duration::from_millis(5));
      }
      sockets.push(connect().unwrap());
      drop(server.join().unwrap());
      drop(sockets);
      // One that never connected keeps none.
      assert!(WebSocket::connect(0, "/", &open).is_err());
      let until = Instant::now() + CONNECT;
      while open.load(Ordering::Acquire) > 0 && Instant::now() < until {
         thread::sleep(Duration::from_millis(5));
      }
      assert_eq!(open.load(Ordering::Acquire), 0);
   }

   #[test]
   fn a_datagram_reaches_its_port() {
      let server = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
      server.set_read_timeout(Some(CONNECT)).unwrap();
      datagram(server.local_addr().unwrap().port(), b"{}").unwrap();
      let mut bytes = [0; 8];
      let (len, from) = server.recv_from(&mut bytes).unwrap();
      assert_eq!(&bytes[..len], b"{}");
      assert!(from.ip().is_loopback());
      assert!(matches!(
         datagram(9, &vec![0; MAX_DATAGRAM + 1]),
         Err(Error::TooLarge)
      ));
   }
}
