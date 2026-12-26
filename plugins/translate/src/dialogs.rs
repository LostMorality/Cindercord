//! The language picker, and what turning Auto Translate on says.

use crate::{
   AUTO_TRANSLATE_TEXT,
   AUTO_TRANSLATE_TITLE,
   Hook,
   LanguageSetting,
   Options,
   sunbird::plugin::ui::{
      Align,
      Button,
      ButtonStyle,
      Checkbox,
      Component,
      Dialog,
      DialogSize,
      Mounted,
      Node,
      Select,
      SelectEntry,
      Space,
      Stack,
      Text,
      TextStyle,
      Toggle,
      UiError,
      open_dialog,
   },
};

const fn stack(gap: Space) -> Stack {
   Stack {
      gap,
      align: Align::Stretch,
      wrap: false,
   }
}

fn text(value: &str, style: TextStyle) -> Result<Node, UiError> {
   Node::create(
      Hook::Dialog.into(),
      &Component::Text(Text {
         value: value.to_owned(),
         style,
         color: None,
      }),
   )
}

fn switch(on: bool) -> Component {
   Component::Toggle(Toggle {
      label: AUTO_TRANSLATE_TITLE.to_owned(),
      on,
   })
}

pub struct Languages {
   toggle:  Node,
   _dialog: Mounted,
}

impl Languages {
   pub fn open(options: &Options) -> Result<Self, UiError> {
      let root = Node::create(Hook::Dialog.into(), &Component::Column(stack(Space::Lg)))?;
      for setting in LanguageSetting::ALL {
         let section = Node::create(Hook::Dialog.into(), &Component::Column(stack(Space::Sm)))?;
         section.insert(&text(setting.description(), TextStyle::Label)?, None);
         let known = options.service.languages();
         // Only what a text is translated from can be detected.
         let known = if setting.is_input() {
            known
         } else {
            &known[1..]
         };
         let current = setting.load(options.service);
         let select = Node::create_select(setting.hook().into(), &Select {
            entries:  known
               .iter()
               .map(|(value, label)| {
                  SelectEntry {
                     value: (*value).to_owned(),
                     label: (*label).to_owned(),
                  }
               })
               .collect(),
            selected: known
               .iter()
               .any(|(value, _)| *value == current)
               .then_some(current),
         })?;
         // Phones open their own list, which has no text box.
         let _ = select.set_select_search(Some("Select a language"));
         section.insert(&select, None);
         root.insert(&section, None);
      }
      root.insert(
         &Node::create(Hook::Dialog.into(), &Component::Divider)?,
         None,
      );
      let auto = Node::create(Hook::Dialog.into(), &Component::Column(stack(Space::Xs)))?;
      let toggle = Node::create(Hook::AutoTranslate.into(), &switch(options.auto_translate))?;
      auto.insert(&toggle, None);
      auto.insert(&text(AUTO_TRANSLATE_TEXT, TextStyle::Muted)?, None);
      root.insert(&auto, None);
      let dialog = open_dialog(
         &Dialog {
            title:    "Translate".to_owned(),
            subtitle: None,
            size:     DialogSize::Small,
         },
         &root,
         None,
      )?;
      Ok(Self {
         toggle,
         _dialog: dialog,
      })
   }

   pub fn set_auto_translate(&self, on: bool) {
      let _ = self.toggle.update(&switch(on));
   }
}

fn checkbox(checked: bool) -> Checkbox {
   Checkbox {
      label: "Don't show again".to_owned(),
      checked,
   }
}

pub struct Alert {
   /// None where the client has no checkbox.
   checkbox: Option<Node>,
   _dialog:  Mounted,
}

impl Alert {
   pub fn open() -> Result<Self, UiError> {
      let root = Node::create(Hook::Alert.into(), &Component::Column(stack(Space::Sm)))?;
      let checkbox = Node::create_checkbox(Hook::AlertCheckbox.into(), &checkbox(false)).ok();
      if let Some(checkbox) = &checkbox {
         root.insert(checkbox, None);
      }
      let footer = Node::create(
         Hook::Alert.into(),
         &Component::Row(Stack {
            align: Align::Center,
            ..stack(Space::Sm)
         }),
      )?;
      for (tag, label, style) in [
         (Hook::AlertOk, "Got it", ButtonStyle::Secondary),
         (
            Hook::AlertDisable,
            "Disable Auto-Translate",
            ButtonStyle::Primary,
         ),
      ] {
         footer.insert(
            &Node::create(
               tag.into(),
               &Component::Button(Button {
                  label: label.to_owned(),
                  icon: None,
                  style,
                  active: false,
                  disabled: false,
               }),
            )?,
            None,
         );
      }
      let dialog = open_dialog(
         &Dialog {
            title:    "Vencord Auto-Translate Enabled".to_owned(),
            subtitle: Some(
               "You just enabled Auto Translate! Any message will automatically be translated \
                before being sent."
                  .to_owned(),
            ),
            size:     DialogSize::Small,
         },
         &root,
         Some(&footer),
      )?;
      Ok(Self {
         checkbox,
         _dialog: dialog,
      })
   }

   pub fn set_checked(&self, on: bool) {
      if let Some(node) = &self.checkbox {
         let _ = node.update_checkbox(&checkbox(on));
      }
   }
}
