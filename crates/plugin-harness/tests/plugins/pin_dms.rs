use phoenix_runtime::MenuSide;
use plugin_harness::{
   Change,
   Channel,
   DmChannelMove,
   DmSectionEvent,
   DmSectionMove,
   DmSectionOrder,
   Event,
   Host,
   Placement,
   User,
   scenario,
};

/// The "Pin DMs" row the menu on `user` shows, which is never more than one.
fn user_pin(app: &plugin_harness::App, user: User) -> Option<plugin_harness::UserAction<'_>> {
   let mut shown = app
      .user_actions()
      .into_iter()
      .inspect(|row| assert_eq!(row.label(), "Pin DMs"))
      .filter(|row| row.shown_on(user));
   let first = shown.next();
   assert!(shown.next().is_none(), "more than one Pin DMs row");
   first
}

fn user_rows(app: &plugin_harness::App, user: User) -> Vec<String> {
   user_pin(app, user).map_or_else(Vec::new, |row| row.children(user))
}

fn press_user(app: &plugin_harness::App, row: u32, user: User) {
   user_pin(app, user)
      .expect("a Pin DMs row")
      .press_row(row, user);
}

/// The same for the menu on `channel`.
fn channel_pin(
   app: &plugin_harness::App,
   channel: Channel,
) -> Option<plugin_harness::ChannelAction<'_>> {
   let mut shown = app
      .channel_actions()
      .into_iter()
      .inspect(|row| assert_eq!(row.label(), "Pin DMs"))
      .filter(|row| row.shown_on(channel));
   let first = shown.next();
   assert!(shown.next().is_none(), "more than one Pin DMs row");
   first
}

fn channel_rows(app: &plugin_harness::App, channel: Channel) -> Vec<String> {
   channel_pin(app, channel).map_or_else(Vec::new, |row| row.children(channel))
}

fn press_channel(app: &plugin_harness::App, row: u32, channel: Channel) {
   channel_pin(app, channel)
      .expect("a Pin DMs row")
      .press_row(row, channel);
}

fn create_cat(app: &plugin_harness::App, user: User, name: &str, color: Option<u32>) {
   press_user(app, 0, user);
   let dialog = app.page();
   assert_eq!(dialog.title(), "New Category");
   dialog.type_text(0, name);
   if let Some(color) = color {
      dialog.pick_color(color);
   }
   dialog.press(1);
}

fn section_names(app: &plugin_harness::App) -> Vec<String> {
   app.dm_list()
      .unwrap()
      .sections
      .into_iter()
      .map(|s| s.name)
      .collect()
}

fn move_section(app: &plugin_harness::App, section: &str, target: &str, after: bool) {
   app.dm_section(DmSectionEvent::MoveSection(DmSectionMove {
      section: section.to_owned(),
      target: target.to_owned(),
      after,
   }));
}

fn move_channel(
   app: &plugin_harness::App,
   channel: u64,
   section: Option<&str>,
   target: Option<u64>,
   after: bool,
) {
   app.dm_section(DmSectionEvent::MoveChannel(DmChannelMove {
      channel,
      section: section.map(str::to_owned),
      target,
      after,
   }));
}

scenario!(pins_and_unpins_dms_and_group_dms, |app| {
   if matches!(app.host(), Host::Android | Host::Ios) {
      return;
   }
   let (alice, stranger) = (app.user(), app.user());
   let dm = app.dm_with(alice);
   let gdm = app.group_dm(&[alice, stranger]);
   let guild_ch = app.server().channel();
   app.change(Change::SignedIn);

   assert!(user_pin(app, stranger).is_none());
   assert_eq!(user_rows(app, alice), ["Add Category"]);
   let before = |row: &str| {
      Some(Placement {
         side: MenuSide::Before,
         row:  row.to_owned(),
      })
   };
   assert_eq!(
      user_pin(app, alice).expect("a Pin DMs row").place(),
      before("close-dm")
   );
   assert_eq!(
      channel_pin(app, gdm).expect("a Pin DMs row").place(),
      before("leave-group")
   );

   create_cat(app, alice, "Best Friends", Some(0x00E7_4C3C));
   let layout = app.dm_list().unwrap();
   assert_eq!(layout.sections.len(), 1);
   assert_eq!(layout.sections[0].name, "Best Friends");
   assert_eq!(layout.sections[0].color, Some(0x00E7_4C3C));
   assert_eq!(layout.sections[0].channels, [dm.id()]);
   assert!(!layout.sections[0].collapsed && layout.sections[0].order == DmSectionOrder::Recent);

   assert_eq!(user_rows(app, alice), ["Unpin DM"]);
   press_user(app, 0, alice);
   assert_eq!(app.dm_list().unwrap().sections[0].channels, [0u64; 0]);

   assert_eq!(user_rows(app, alice), ["Add Category", "Best Friends"]);
   press_user(app, 1, alice);
   assert_eq!(app.dm_list().unwrap().sections[0].channels, [dm.id()]);

   assert!(channel_pin(app, guild_ch).is_none());
   assert_eq!(channel_rows(app, gdm), ["Add Category", "Best Friends"]);
   press_channel(app, 0, gdm);
   let dialog = app.page();
   dialog.type_text(0, "Squad");
   dialog.press(1);
   let layout = app.dm_list().unwrap();
   assert_eq!(layout.sections[1].name, "Squad");
   assert_eq!(layout.sections[1].channels, [gdm.id()]);
   assert_eq!(channel_rows(app, gdm), ["Unpin DM"]);
   press_channel(app, 0, gdm);
   assert_eq!(app.dm_list().unwrap().sections[1].channels, [0u64; 0]);
});

scenario!(pins_uncached_dms_from_both_session_events, |app| {
   if matches!(app.host(), Host::Android | Host::Ios) {
      return;
   }
   let (alice, bob) = (app.user(), app.user());
   app.gateway_json(
      Event::Ready,
      &format!(
         r#"{{"user":{{"id":"1"}},"lazy_private_channels":[{{"id":"21","type":1,"recipient_ids":["{}"]}}]}}"#,
         alice.id()
      ),
   );
   assert!(user_pin(app, alice).is_some());
   assert!(user_pin(app, bob).is_none());
   let group = app.group_dm(&[alice, bob]);
   assert!(channel_pin(app, group).is_none());

   app.gateway_json(
      Event::ReadySupplemental,
      &format!(
         r#"{{"private_channels":[{{"id":"{}","type":3}}],
              "lazy_private_channels":[{{"id":"22","type":1,"recipient_ids":["{}"]}}]}}"#,
         group.id(),
         bob.id()
      ),
   );
   assert!(channel_pin(app, group).is_some());
   create_cat(app, bob, "Best Friends", None);

   assert_eq!(app.dm_list().unwrap().sections[0].channels, [22]);
});

scenario!(offers_only_cached_dms_beside_another_account, |app| {
   if matches!(app.host(), Host::Android | Host::Ios) {
      return;
   }
   let person = app.user();
   let theirs = Change::DmCreated {
      channel:   22,
      recipient: person.id(),
   };
   app.change(theirs);
   assert!(user_pin(app, person).is_some());
   app.gateway_json(Event::Ready, r#"{"user":{"id":"2"}}"#);
   assert!(user_pin(app, person).is_none());
   app.change(theirs);
   assert!(user_pin(app, person).is_none());
   app.change(Change::SignedIn);
   app.change(theirs);
   assert!(user_pin(app, person).is_none());

   let mine = app.dm_with(person);
   app.change(theirs);
   create_cat(app, person, "Best Friends", None);

   assert_eq!(app.dm_list().unwrap().sections[0].channels, [mine.id()]);

   app.accounts(42, true);
   assert!(user_pin(app, person).is_none());
   app.gateway_json(Event::Ready, r#"{"user":{"id":"42"}}"#);
   assert!(user_pin(app, person).is_none());
});

scenario!(
   collapse_survives_a_restart_and_the_layout_leaves_with_the_plugin,
   |app| {
      if matches!(app.host(), Host::Android | Host::Ios) {
         return;
      }
      let coworker = app.user();
      let dm = app.dm_with(coworker);
      app.change(Change::SignedIn);
      let layout = app.dm_list().expect("dm list registered on start");
      assert_eq!(layout.sections, []);
      assert!(!layout.dm_section_collapsible && !layout.dm_section_collapsed);
      create_cat(app, coworker, "Work", None);

      let cat_id = app.dm_list().unwrap().sections[0].id.clone();
      app.dm_section(DmSectionEvent::Toggle(cat_id));
      assert!(app.dm_list().unwrap().sections[0].collapsed);

      app.setting("canCollapseDmSection").switch(true);
      app.dm_section(DmSectionEvent::ToggleDmSection);
      let collapsed = app.dm_list().unwrap();
      assert!(collapsed.dm_section_collapsible && collapsed.dm_section_collapsed);

      app.turn(false);
      assert!(app.dm_list().is_none());
      app.turn(true);
      let restored = app.dm_list().unwrap();
      assert!(restored.dm_section_collapsible && restored.dm_section_collapsed);
      assert_eq!(restored.sections[0].name, "Work");
      assert!(restored.sections[0].collapsed && restored.sections[0].channels == [dm.id()]);
   }
);

scenario!(
   custom_order_reorders_channels_and_context_menu_manages_categories,
   |app| {
      if matches!(app.host(), Host::Android | Host::Ios) {
         return;
      }
      let (u1, u2, u3) = (app.user(), app.user(), app.user());
      let (dm1, dm2, dm3) = (app.dm_with(u1), app.dm_with(u2), app.dm_with(u3));
      app.change(Change::SignedIn);
      app.setting("pinOrder").pick("custom");

      create_cat(app, u1, "First", None);
      press_user(app, 1, u2);
      create_cat(app, u3, "Second", None);

      let layout = app.dm_list().unwrap();
      let (first_id, second_id) = (layout.sections[0].id.clone(), layout.sections[1].id.clone());
      assert_eq!(layout.sections[0].channels, [dm1.id(), dm2.id()]);
      assert_eq!(layout.sections[1].channels, [dm3.id()]);
      assert_eq!(layout.sections[0].order, DmSectionOrder::Custom);

      assert_eq!(user_rows(app, u1), ["Unpin DM", "Move Down"]);
      assert_eq!(user_rows(app, u2), ["Unpin DM", "Move Up"]);
      press_user(app, 1, u2);
      assert_eq!(app.dm_list().unwrap().sections[0].channels, [
         dm2.id(),
         dm1.id()
      ]);
      assert_eq!(user_rows(app, u2), ["Unpin DM", "Move Down"]);
      press_user(app, 1, u2);
      assert_eq!(app.dm_list().unwrap().sections[0].channels, [
         dm1.id(),
         dm2.id()
      ]);

      // Move Down, Move Up, then move Second up via context menu.
      for (id, expected) in [
         (&first_id, [&second_id, &first_id]),
         (&first_id, [&first_id, &second_id]),
         (&second_id, [&second_id, &first_id]),
      ] {
         app.pick(1);
         app.dm_section(DmSectionEvent::ContextMenu(id.clone()));
         app.wait_until("moving the category", |app| {
            app.dm_list()
               .unwrap()
               .sections
               .iter()
               .map(|s| &s.id)
               .eq(expected)
         });
      }

      app.pick(0);
      app.dm_section(DmSectionEvent::ContextMenu(first_id));
      app.wait_until("opening the category editor", plugin_harness::App::has_page);
      let edit = app.page();
      assert_eq!(edit.title(), "Edit Category");
      edit.type_text(0, "VIP");
      edit.pick_color(0x002E_CC71);
      edit.press(1);
      let edited = app.dm_list().unwrap();
      assert_eq!(edited.sections[1].name, "VIP");
      assert_eq!(edited.sections[1].color, Some(0x002E_CC71));

      app.pick(2);
      app.dm_section(DmSectionEvent::ContextMenu(second_id));
      app.wait_until("deleting the category", |app| {
         app.toasts().iter().any(|t| t == "Category deleted")
      });
      assert_eq!(section_names(app), ["VIP"]);
   }
);

scenario!(
   drag_and_drop_reorders_categories_and_moves_channels,
   |app| {
      if matches!(app.host(), Host::Android | Host::Ios) {
         return;
      }
      let (u1, u2, u3, u4) = (app.user(), app.user(), app.user(), app.user());
      let (dm1, dm2, dm3, dm4) = (
         app.dm_with(u1),
         app.dm_with(u2),
         app.dm_with(u3),
         app.dm_with(u4),
      );
      app.change(Change::SignedIn);

      create_cat(app, u1, "Alpha", None);
      create_cat(app, u2, "Beta", None);
      create_cat(app, u3, "Gamma", None);
      let secs = app.dm_list().unwrap().sections;
      let (alpha, beta, gamma) = (secs[0].id.clone(), secs[1].id.clone(), secs[2].id.clone());

      move_section(app, &alpha, &gamma, true);
      assert_eq!(section_names(app), ["Beta", "Gamma", "Alpha"]);
      assert_eq!(user_rows(app, u4), [
         "Add Category",
         "Beta",
         "Gamma",
         "Alpha"
      ]);

      move_channel(app, dm3.id(), Some(&gamma), Some(dm3.id()), false);
      move_channel(app, dm4.id(), Some(&gamma), None, false);
      move_channel(app, dm2.id(), Some(&gamma), Some(dm4.id()), true);
      move_channel(app, dm2.id(), Some(&gamma), Some(dm4.id()), false);
      assert!(app.toasts().iter().any(|t| t.contains("Custom")));

      app.setting("pinOrder").pick("custom");
      assert_eq!(app.dm_list().unwrap().sections[1].channels, [
         dm2.id(),
         dm4.id(),
         dm3.id()
      ]);

      move_channel(app, dm1.id(), Some(&gamma), Some(dm4.id()), false);
      let updated = app.dm_list().unwrap();
      assert_eq!(updated.sections[2].channels, [0u64; 0]);
      assert_eq!(updated.sections[1].channels, [
         dm2.id(),
         dm1.id(),
         dm4.id(),
         dm3.id()
      ]);

      move_section(app, &beta, &alpha, false);
      move_channel(app, dm1.id(), None, None, false);
      assert_eq!(section_names(app), ["Gamma", "Beta", "Alpha"]);
      assert_eq!(app.dm_list().unwrap().sections[0].channels, [
         dm2.id(),
         dm4.id(),
         dm3.id()
      ]);
      assert_eq!(user_rows(app, u1), [
         "Add Category",
         "Gamma",
         "Beta",
         "Alpha"
      ]);

      app.restart();
      let reloaded = app.dm_list().unwrap();
      assert_eq!(section_names(app), ["Gamma", "Beta", "Alpha"]);
      assert_eq!(reloaded.sections[0].id, gamma);
      assert_eq!(reloaded.sections[0].channels, [
         dm2.id(),
         dm4.id(),
         dm3.id()
      ]);
   }
);

scenario!(
   settings_new_category_button_color_and_name_validation,
   |app| {
      if matches!(app.host(), Host::Android | Host::Ios) {
         return;
      }
      app.change(Change::SignedIn);
      app.setting("addCategory").press();
      let dialog = app.page();
      assert_eq!(dialog.title(), "New Category");
      dialog.type_text(0, "  ");
      dialog.press(1);
      assert!(app.dm_list().unwrap().sections.is_empty());

      dialog.type_text(0, "Palette");
      dialog.pick_color(0x001A_BC9C);
      dialog.press(1);
      let layout = app.dm_list().unwrap();
      assert_eq!(layout.sections[0].name, "Palette");
      assert_eq!(layout.sections[0].color, Some(0x001A_BC9C));

      // One left as it opens gets the original's name and color.
      app.setting("addCategory").press();
      app.page().press(1);
      let layout = app.dm_list().unwrap();
      assert_eq!(layout.sections[1].name, "Pin Category 2");
      assert_eq!(layout.sections[1].color, Some(0x0099_AAB5));
   }
);

scenario!(
   tracks_gateway_channel_lifecycle_and_unpins_deleted_channels,
   |app| {
      if matches!(app.host(), Host::Android | Host::Ios) {
         return;
      }
      let (alice, bob) = (app.user(), app.user());
      let (created_dm_id, updated_dm_id) = (9_100_000_001_u64, 9_100_000_002_u64);
      app.change(Change::SignedIn);
      assert!(
         user_pin(app, alice).is_none() && user_pin(app, bob).is_none()
      );

      app.change(Change::DmCreated {
         channel:   created_dm_id,
         recipient: alice.id(),
      });
      app.change(Change::DmUpdated {
         channel:   updated_dm_id,
         recipient: bob.id(),
      });
      assert!(
         user_pin(app, alice).is_some() && user_pin(app, bob).is_some()
      );

      create_cat(app, alice, "Live", None);
      press_user(app, 1, bob);
      assert_eq!(app.dm_list().unwrap().sections[0].channels, [
         created_dm_id,
         updated_dm_id
      ]);

      app.change(Change::ChannelDeleted {
         channel: created_dm_id,
      });
      assert_eq!(app.dm_list().unwrap().sections[0].channels, [updated_dm_id]);
      assert!(user_pin(app, alice).is_none());
   }
);
