#[derive(sunbird_sdk::Settings)]
#[expect(dead_code, reason = "the host reads these switches itself")]
struct Options {
   #[setting(
      key = "lockout",
      title = "Lockout",
      description = "Bypass the permission lockout prevention (\"Pretty sure you don't want to do this\")",
      default = true,
      tweak = NoPermissionLockout
   )]
   lockout:    bool,
   #[setting(
      key = "onboarding",
      title = "Onboarding",
      description = "Bypass the onboarding requirements (\"Making this change will make your server incompatible [...]\")",
      default = true,
      tweak = NoOnboardingRequirements
   )]
   onboarding: bool,
}

struct PermissionFreeWill;

#[sunbird_sdk::plugin(
   platform: "desktop",
   settings: Options,
   grants: [],
   description: "Skips the permission lockout prevention and onboarding requirements checks (Desktop)",
   version: "0.1.1",
   author: "Cindercord",
)]
impl Plugin for PermissionFreeWill {}
