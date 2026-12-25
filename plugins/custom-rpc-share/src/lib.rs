//! Equicord's CustomRPCShare lives inside CustomRPC here: its profile page has
//! Export and Import with the same `RPC1.` codes, `.customrpc.json` files and
//! checks. Plugins keep their data apart, so a separate plugin couldn't reach
//! CustomRPC's profiles; this one only says where the feature went.

struct CustomRpcShare;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [],
   description: "Adds Export and Import buttons to CustomRPC's presets, so you can share them as a code or a .json file.",
   version: "1.0.1",
   author: "Cindercord",
)]
impl Plugin for CustomRpcShare {
   async fn init() -> Result<(), String> {
      Err(
         "built into CustomRPC: open CustomRPC's settings, Edit profiles, then Export or Import"
            .to_owned(),
      )
   }
}
