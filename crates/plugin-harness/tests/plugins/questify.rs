use plugin_harness::{
   App,
   Banner,
   Change,
   Read,
   scenario,
};
use serde::{
   Deserialize,
   Serialize,
};

/// What the client gets for its quests, as far as the plugin reads it.
#[derive(Serialize, Deserialize)]
struct Quests {
   quests: Vec<Quest>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Quest {
   id:          String,
   config:      Config,
   user_status: Status,
}

#[derive(Clone, Serialize, Deserialize)]
struct Config {
   starts_at:      String,
   expires_at:     String,
   messages:       QuestName,
   rewards_config: Rewards,
}

#[derive(Clone, Serialize, Deserialize)]
struct QuestName {
   quest_name: String,
}

#[derive(Clone, Serialize, Deserialize)]
struct Rewards {
   rewards: Vec<Reward>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Reward {
   messages: RewardName,
}

#[derive(Clone, Serialize, Deserialize)]
struct RewardName {
   name: String,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Status {
   completed_at: Option<String>,
   claimed_at:   Option<String>,
}

const DONE: &str = "2026-01-02T03:04:05+00:00";

fn quest(id: &str, name: &str, reward: &str) -> Quest {
   quest_until(id, name, reward, 2090)
}

/// A quest that runs out when `expires` starts.
fn quest_until(id: &str, name: &str, reward: &str, expires: u32) -> Quest {
   Quest {
      id:          id.to_owned(),
      config:      Config {
         starts_at:      "2026-01-01T00:00:00+00:00".to_owned(),
         expires_at:     format!("{expires}-01-01T00:00:00.000000+00:00"),
         messages:       QuestName {
            quest_name: name.to_owned(),
         },
         rewards_config: Rewards {
            rewards: vec![Reward {
               messages: RewardName {
                  name: reward.to_owned(),
               },
            }],
         },
      },
      user_status: Status::default(),
   }
}

/// The ids of the quests the client is left with.
fn load(app: &App, quests: &[Quest]) -> Vec<String> {
   let answer = Quests {
      quests: quests.to_vec(),
   };
   app.reads::<Quests>(Read::Quests, &answer)
      .quests
      .into_iter()
      .map(|quest| quest.id)
      .collect()
}

scenario!(announces_a_quest_that_is_new_since_the_last_look, |app| {
   let first = quest("1", "Play Chess", "Chess Decoration");
   let second = quest("2", "Watch a Trailer", "700 Orbs");

   load(app, std::slice::from_ref(&first));
   assert_eq!(app.banners(), []);

   load(app, &[first, second]);
   assert_eq!(app.banners(), [Banner {
      title: "New Quest Detected!".to_owned(),
      body:  "The WATCH A TRAILER Quest is now available.".to_owned(),
   }]);
});

scenario!(announces_a_quest_once_it_completes, |app| {
   let mut chess = quest("1", "Play Chess", "Chess Decoration");
   load(app, std::slice::from_ref(&chess));

   app.change(Change::QuestCompleted { quest: 1 });
   chess.user_status.completed_at = Some(DONE.to_owned());
   load(app, std::slice::from_ref(&chess));
   app.change(Change::QuestCompleted { quest: 1 });

   assert_eq!(app.banners(), [Banner {
      title: "Quest Completed!".to_owned(),
      body:  "The PLAY CHESS Quest has completed.".to_owned(),
   }]);
});

scenario!(leaves_claimed_quests_off_the_page_when_set_to, |app| {
   let open = quest("1", "Play Chess", "Chess Decoration");
   let mut claimed = quest("2", "Watch a Trailer", "700 Orbs");
   claimed.user_status.claimed_at = Some(DONE.to_owned());
   let both = [open, claimed];
   assert_eq!(load(app, &both), ["1", "2"]);

   app.setting("questOrderClaimed").pick("hidden");

   assert_eq!(load(app, &both), ["1"]);
});

scenario!(sorts_the_page_by_status_and_then_by_time, |app| {
   let expired = quest_until("1", "Long Gone", "700 Orbs", 2020);
   let mut claimed = quest("2", "Watch a Trailer", "700 Orbs");
   claimed.user_status.claimed_at = Some(DONE.to_owned());
   let mut done = quest_until("3", "Play Chess", "Chess Decoration", 2080);
   done.user_status.completed_at = Some(DONE.to_owned());
   let late = quest_until("4", "Stream It", "700 Orbs", 2095);
   let soon = quest_until("5", "Play Go", "700 Orbs", 2085);
   let all = [expired, claimed, done, late, soon];

   assert_eq!(load(app, &all), ["5", "4", "3", "2", "1"]);

   app.setting("unclaimedSubsort").pick("Expiring DESC");
   assert_eq!(load(app, &all), ["4", "5", "3", "2", "1"]);
});

scenario!(swaps_two_statuses_when_a_taken_place_is_picked, |app| {
   let open = quest("1", "Play Chess", "Chess Decoration");
   let mut claimed = quest("2", "Watch a Trailer", "700 Orbs");
   claimed.user_status.claimed_at = Some(DONE.to_owned());
   let expired = quest_until("3", "Long Gone", "700 Orbs", 2020);
   let all = [open, claimed, expired];
   assert_eq!(load(app, &all), ["1", "2", "3"]);

   app.setting("questOrderExpired").pick("0");

   app.wait_until("the page to be reordered", |app| load(app, &all) == ["3", "2", "1"]);
});

scenario!(stays_quiet_about_quests_filtered_by_name, |app| {
   let chess = quest("1", "Play Chess", "Chess Decoration");
   let trailer = quest("2", "Watch a Trailer", "700 Orbs");
   let go = quest("3", "Play Go", "700 Orbs");
   app.setting("preventNotificationTerms").pick("name: trailer");
   app.setting("hiddenQuestTerms").pick("PLAY GO, game:");
   load(app, std::slice::from_ref(&chess));

   assert_eq!(load(app, &[chess, trailer, go]), ["1", "2"]);

   assert_eq!(app.banners(), []);
});
