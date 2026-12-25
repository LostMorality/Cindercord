mod custom;

use custom::Hook;
use sunbird::plugin::{
   gateway::Payload,
   settings::Value,
};

#[derive(sunbird_sdk::Settings)]
#[expect(dead_code, reason = "the host reads these switches itself")]
struct Options {
   #[setting(
      key = "sidebar",
      title = "Sidebar",
      description = "Display servers from folder on dedicated sidebar",
      default = true,
      tweak = FolderColumn
   )]
   sidebar:             bool,
   #[setting(
      key = "closeAllFolders",
      title = "Close All Folders",
      description = "Close all folders when selecting a server not in a folder",
      default = false,
      tweak = FolderCloseOutside
   )]
   close_all_folders:   bool,
   #[setting(
      key = "closeAllHomeButton",
      title = "Close All Home Button",
      description = "Close all folders when clicking on the home button",
      default = false,
      tweak = FolderCloseHome
   )]
   close_all_home:      bool,
   #[setting(
      key = "closeOthers",
      title = "Close Others",
      description = "Close other folders when opening a folder",
      default = false,
      tweak = FolderCloseOthers
   )]
   close_others:        bool,
   #[setting(
      key = "closeServerFolder",
      title = "Close Server Folder",
      description = "Close folder when selecting a server in that folder",
      default = false,
      tweak = FolderCloseSelected
   )]
   close_server_folder: bool,
   #[setting(
      key = "forceOpen",
      title = "Force Open",
      description = "Force a folder to open when switching to a server of that folder",
      default = false,
      tweak = FolderForceOpen
   )]
   force_open:          bool,
   #[setting(
      key = "plainFolderIcons",
      title = "Plain Folder Icons",
      description = "Show a plain icon on collapsed folders without a custom picture",
      default = false,
      tweak = PlainFolderIcons
   )]
   plain_folder_icons:  bool,
}

struct BetterFolders;

#[sunbird_sdk::plugin(
   platform: "desktop",
   tags: Hook,
   grants: [gateway, http],
   description: "Shows server folders on dedicated sidebar and adds folder related improvements",
   version: "0.2.1",
   author: "bilgi42",
   min_sunbird: "2026.12.13.2208",
   enabled: false,
)]
impl Plugin for BetterFolders {
   async fn init() -> Result<(), String> {
      custom::init().await;
      Ok(())
   }

   async fn gateway_event(_tag: Hook, _payload: &Payload) {
      custom::refresh().await;
   }

   async fn setting_changed(key: String, _value: Value) {
      if key.starts_with("folder-") {
         custom::refresh().await;
      }
   }
}
