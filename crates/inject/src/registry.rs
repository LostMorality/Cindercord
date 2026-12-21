//! The user's own registry values: Discord's autostart and links, and the
//! entry Windows lists under Installed apps.

use std::{
   ffi::{
      OsStr,
      c_void,
   },
   os::windows::ffi::OsStrExt as _,
   ptr,
};

/// `HKEY_CURRENT_USER`, a sign-extended predefined handle.
const HKEY_CURRENT_USER: isize = 0x8000_0001_u32.cast_signed() as isize;
const REG_SZ: u32 = 1;
const REG_DWORD: u32 = 4;

pub const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
pub const LINK_KEY: &str = r"Software\Classes\discord\shell\open\command";
pub const UNINSTALL_KEY: &str =
   r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Cindercord";

#[link(name = "advapi32")]
unsafe extern "system" {
   fn RegDeleteKeyValueW(key: isize, sub_key: *const u16, value: *const u16) -> i32;
   fn RegDeleteTreeW(key: isize, sub_key: *const u16) -> i32;
   fn RegGetValueW(
      key: isize,
      sub_key: *const u16,
      value: *const u16,
      flags: u32,
      kind: *mut u32,
      data: *mut c_void,
      len: *mut u32,
   ) -> i32;
   fn RegSetKeyValueW(
      key: isize,
      sub_key: *const u16,
      value: *const u16,
      kind: u32,
      data: *const c_void,
      len: u32,
   ) -> i32;
}

fn wide(text: &str) -> Vec<u16> {
   OsStr::new(text).encode_wide().chain([0]).collect()
}

/// `name`'s pointer, null for a key's default value.
fn pointer(name: Option<&Vec<u16>>) -> *const u16 {
   name.map_or(ptr::null(), Vec::as_ptr)
}

/// The value `name` of `key`, or its default one, when it is a string.
pub fn read(key: &str, name: Option<&str>) -> Option<String> {
   /// `RRF_RT_REG_SZ`.
   const STRING: u32 = 0x2;
   let (key, name) = (wide(key), name.map(wide));
   let mut buf = vec![0u16; 2048];
   let mut len = u32::try_from(size_of_val(buf.as_slice())).unwrap_or(u32::MAX);
   // SAFETY: both names are NUL-terminated and `len` is `buf`'s size in bytes.
   let read = unsafe {
      RegGetValueW(
         HKEY_CURRENT_USER,
         key.as_ptr(),
         pointer(name.as_ref()),
         STRING,
         ptr::null_mut(),
         buf.as_mut_ptr().cast(),
         &raw mut len,
      )
   };
   if read != 0 {
      return None;
   }
   let units = &buf[..(len as usize / 2).min(buf.len())];
   let end = units.iter().position(|&unit| unit == 0).unwrap_or(units.len());
   Some(String::from_utf16_lossy(&units[..end]))
}

/// Sets the value `name` of `key`, or its default one, adding the key.
pub fn write(key: &str, name: Option<&str>, text: &str) -> bool {
   let (key, name, data) = (wide(key), name.map(wide), wide(text));
   // SAFETY: NUL-terminated names and `data`'s length in bytes.
   unsafe {
      RegSetKeyValueW(
         HKEY_CURRENT_USER,
         key.as_ptr(),
         pointer(name.as_ref()),
         REG_SZ,
         data.as_ptr().cast(),
         u32::try_from(size_of_val(data.as_slice())).unwrap_or(u32::MAX),
      ) == 0
   }
}

pub fn write_number(key: &str, name: &str, number: u32) -> bool {
   let (key, name) = (wide(key), wide(name));
   // SAFETY: NUL-terminated names and a `u32`'s four bytes.
   unsafe {
      RegSetKeyValueW(
         HKEY_CURRENT_USER,
         key.as_ptr(),
         name.as_ptr(),
         REG_DWORD,
         (&raw const number).cast(),
         4,
      ) == 0
   }
}

/// Removes the value `name` of `key`, or its default one. One that isn't
/// there is no error worth reporting.
pub fn remove(key: &str, name: Option<&str>) {
   let (key, name) = (wide(key), name.map(wide));
   // SAFETY: both names are NUL-terminated and outlive the call.
   unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), pointer(name.as_ref())) };
}

/// Removes `key` with everything in it.
pub fn remove_key(key: &str) {
   let key = wide(key);
   // SAFETY: a NUL-terminated name. A missing key is left as it is.
   unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, key.as_ptr()) };
}

#[cfg(test)]
mod tests {
   #[test]
   fn writes_reads_and_removes() {
      let key = format!(r"Software\CindercordTest-{}", std::process::id());
      assert_eq!(super::read(&key, None), None);
      assert!(super::write(&key, None, "plain"));
      assert!(super::write(&key, Some("Name"), "with \"quotes\""));
      assert!(super::write_number(&key, "Number", 1));
      assert_eq!(super::read(&key, None).as_deref(), Some("plain"));
      assert_eq!(super::read(&key, Some("Name")).as_deref(), Some("with \"quotes\""));
      assert_eq!(super::read(&key, Some("Number")), None);
      super::remove(&key, Some("Name"));
      assert_eq!(super::read(&key, Some("Name")), None);
      super::remove_key(&key);
      assert_eq!(super::read(&key, None), None);
   }
}
