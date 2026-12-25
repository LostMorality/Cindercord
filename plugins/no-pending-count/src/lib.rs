#[derive(sunbird_sdk::Settings)]
#[expect(dead_code, reason = "the host reads these switches itself")]
struct Options {
   #[setting(
      key = "friendRequests",
      title = "Hide Friend Requests Count",
      description = "Hide incoming friend requests count",
      default = true,
      tweak = HideFriendRequestCount
   )]
   friend_requests:  bool,
   #[setting(
      key = "messageRequests",
      title = "Hide Message Requests Count",
      description = "Hide message requests count",
      default = true,
      tweak = HideMessageRequestCount
   )]
   message_requests: bool,
}

struct NoPendingCount;

#[sunbird_sdk::plugin(
   platform: "desktop",
   settings: Options,
   grants: [],
   description: "Removes the ping count of incoming friend requests and message requests.",
   version: "0.2.1",
   author: "0Allu",
)]
impl Plugin for NoPendingCount {}
