use sunbird::plugin::settings::{
   self,
   Hold,
   Kind,
   Spec,
   SwitchSpec,
};

/// The host switch that lays a theme's translucent surfaces opaque.
const SOLID_SURFACES: &str = "solid-surfaces";
const SOLID: &str = "solid";

struct SolidToggle;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [],
   description: "Shows a theme's see-through panels solid, over Discord's own background (Desktop)",
   version: "0.1.0",
   author: "Cindercord",
)]
impl Plugin for SolidToggle {
   async fn init() -> Result<(), String> {
      settings::define(&[Spec {
         key:         SOLID.to_owned(),
         title:       "Solid theme panels".to_owned(),
         description: Some(
            "Panels a theme makes see-through show solid, even over a background shader".to_owned(),
         ),
         kind:        Kind::Switch(SwitchSpec {
            default: true,
            holds:   Some(Hold::Tweak(SOLID_SURFACES.to_owned())),
         }),
      }]);
      Ok(())
   }
}
