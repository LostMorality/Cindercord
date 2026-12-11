#[derive(sunbird_sdk::Settings)]
#[expect(dead_code, reason = "the host reads these switches itself")]
struct Options {
   #[setting(
      key = "lockout",
      title = "Skip the lockout prevention check",
      description = "Lets you save role and permission edits that take permissions away from you",
      default = true,
      tweak = NoPermissionLockout
   )]
   lockout:    bool,
   #[setting(
      key = "onboarding",
      title = "Skip the onboarding requirements check",
      description = "Lets you edit or delete channels the server's onboarding needs",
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
   version: "0.1.0",
   author: "Cindercord",
)]
impl Plugin for PermissionFreeWill {}
