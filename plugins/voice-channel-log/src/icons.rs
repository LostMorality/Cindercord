//! The original's icons, and the colors its rows give them.

use crate::log::What;

pub const LOG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none"><path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/><path d="M14 2v6h6M8 13h8M8 17h8M8 9h2" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;
pub const PLAY: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="currentColor" d="M8 5v14l11-7z"/></svg>"##;
pub const SAVE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none"><path stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4M7 10l5 5 5-5M12 15V3"/></svg>"##;
pub const VIEW: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none"><path stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6M15 3h6v6M10 14L21 3"/></svg>"##;

const ENTER: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18"><path d="m0 8h14.2l-3.6-3.6 1.4-1.4 6 6-6 6-1.4-1.4 3.6-3.6h-14.2" fill="currentColor"/></svg>"##;
const LEAVE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 18 18"><path d="m3.8 8 3.6-3.6-1.4-1.4-6 6 6 6 1.4-1.4-3.6-3.6h14.2v-2" fill="currentColor"/></svg>"##;
const SOUND: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none"><path d="M12 3v18M8 7v10M4 10v4M16 7v10M20 10v4" stroke="currentColor" stroke-width="2" stroke-linecap="round"/></svg>"##;
const MUTE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M12 1a4 4 0 0 0-4 4v7a4 4 0 0 0 8 0V5a4 4 0 0 0-4-4z" fill="currentColor"/><path d="M19 10v2a7 7 0 0 1-14 0v-2" stroke="currentColor" stroke-width="2" fill="none"/><path d="M12 19v4" stroke="currentColor" stroke-width="2" fill="none"/><path d="M3 3l18 18" stroke="currentColor" stroke-width="2" stroke-linecap="round" fill="none"/></svg>"##;
const DEAFEN: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M3 14h3a2 2 0 0 1 2 2v3a2 2 0 0 1-2 2H3v-7zM21 14h-3a2 2 0 0 0-2 2v3a2 2 0 0 0 2 2h3v-7z" fill="currentColor"/><path d="M3 14v-2a9 9 0 0 1 18 0v2" stroke="currentColor" stroke-width="2" fill="none"/><path d="M3 3l18 18" stroke="currentColor" stroke-width="2" stroke-linecap="round" fill="none"/></svg>"##;
const VIDEO: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><rect x="2" y="6" width="14" height="12" rx="2" fill="currentColor"/><path d="M17 9.5l5-3v11l-5-3v-5z" fill="currentColor"/></svg>"##;
const STREAM: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><rect x="2" y="3" width="20" height="14" rx="2" fill="currentColor"/><path d="M8 21h8M12 17v4" stroke="currentColor" stroke-width="2" fill="none"/></svg>"##;
const ACTIVITY: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><rect x="2.5" y="2.5" width="7" height="7" rx="1" transform="rotate(15 6 6)" fill="currentColor"/><path d="M17 3l2.5 4.5h-5z" fill="currentColor"/><path d="M7 14.2l.9-1.9.7.5 1.2-.8 1 .8.7-.5.9 1.9-.9 1.3.3 1.5-1.2-.6-1.2.6.3-1.5z" fill="currentColor"/><path d="M18.5 14c.2-.7.8-.7 1 0l.4 1.1 1.1.4c.7.2.7.8 0 1l-1.1.4-.4 1.1c-.2.7-.8.7-1 0l-.4-1.1-1.1-.4c-.7-.2-.7-.8 0-1l1.1-.4z" fill="currentColor"/></svg>"##;

/// Leaves the icon 18 of the 20 pixels a dialog draws one in.
const MARGINS: [(&str, &str); 2] = [
   (r#"viewBox="0 0 18 18""#, r#"viewBox="-1 -1 20 20""#),
   (
      r#"viewBox="0 0 24 24""#,
      r#"viewBox="-1.333 -1.333 26.667 26.667""#,
   ),
];

const POSITIVE: &str = "status-positive";
const DANGER: &str = "status-danger";
const WARNING: &str = "status-warning";
const BRAND: &str = "brand-experiment";

pub fn of(what: &What) -> (String, &'static str) {
   let (icon, color) = match what {
      What::Join => (ENTER, POSITIVE),
      What::Leave => (LEAVE, DANGER),
      What::Move { .. } => (ENTER, WARNING),
      What::Sound { .. } => (SOUND, BRAND),
      What::Mute(_) => (MUTE, DANGER),
      What::Deafen(_) => (DEAFEN, DANGER),
      What::Video(_) => (VIDEO, POSITIVE),
      What::Stream(_) => (STREAM, BRAND),
      What::Activity(_) | What::ActivityStop(_) => (ACTIVITY, BRAND),
   };
   let icon = MARGINS
      .iter()
      .fold(icon.to_owned(), |icon, (whole, smaller)| icon.replace(whole, smaller));
   (icon, color)
}
