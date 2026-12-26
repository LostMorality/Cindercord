use plugin_harness::{
   Read,
   scenario,
};
use serde_json::{
   Value,
   json,
};

const QUEST: u64 = 1_400_000_000_000_000_001;

fn quests(picture: &str) -> Value {
   json!({ "quests": [{
      "id": QUEST.to_string(),
      "config": {
         "starts_at": "2020-01-01T00:00:00+00:00",
         "expires_at": "2090-01-01T00:00:00+00:00",
         "messages": { "quest_name": "Play Chess" },
         "rewards_config": { "rewards": [
            { "asset": picture, "asset_video": "quests/1/reward.mp4" }
         ]},
         "task_config_v2": {
            "join_operator": "or",
            "tasks": { "PLAY_ON_DESKTOP": { "target": 900 } }
         }
      },
      "user_status": null
   }]})
}

fn video(quests: &Value) -> &Value {
   &quests["quests"][0]["config"]["rewards_config"]["rewards"][0]["asset_video"]
}

scenario!(shows_the_picture_of_a_reward_with_a_video, |app| {
   let seen = app.reads::<Value>(Read::Quests, &quests("quests/1/reward.png"));
   assert_eq!(video(&seen), &Value::Null);
   // A reward with nothing but videos keeps its own.
   let seen = app.reads::<Value>(Read::Quests, &quests("quests/1/still.mp4"));
   assert_eq!(video(&seen), "quests/1/reward.mp4");

   app.setting("stillPreviews").switch(false);
   let seen = app.reads::<Value>(Read::Quests, &quests("quests/1/reward.png"));
   assert_eq!(video(&seen), "quests/1/reward.mp4");
});
