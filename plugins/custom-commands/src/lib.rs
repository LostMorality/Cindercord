//! Port of Equicord's CustomCommands by V and Luny.
//! https://github.com/Equicord/Equicord/tree/main/src/plugins/customCommands

mod dialog;
mod list;
mod tags;

use std::cell::{
   Cell,
   RefCell,
};

use dialog::Editor;
use exports::sunbird::plugin::ui_handler::Event;
use list::{
   List,
   Press,
};
use sunbird::plugin::{
   commands::{
      Branch,
      Command,
      CommandOption,
      CommandShape,
      DeclareError,
      Invocation,
      OptionKind,
      OptionValue,
      Outcome,
      Subcommand,
      declare_command,
   },
   log::{
      Level,
      write,
   },
   messages::{
      LocalMessage,
      show_local,
   },
   settings::{
      Field,
      FieldKind,
      Kind,
      define_page,
   },
   types::Place,
   ui::{
      UiError,
      toast,
   },
};
use tags::{
   Entry,
   Tags,
   arguments,
   filled,
};

const MANAGE: &str = "tags";
const EPHEMERAL: &str = "ephemeral";
/// Discord's limits on a command's and an option's name, and on options.
const LONGEST_NAME: usize = 32;
const MOST_OPTIONS: usize = 25;

const CREATE_KEY: &str = "createTag";
const EDIT_KEY: &str = "edit:";
const DELETE_KEY: &str = "delete:";

const MANAGE_TAG: u32 = 0;
/// How many answers stay in the chat before the oldest goes.
const MAX_SAID: usize = 20;

/// A tag's slash command, unregistered when dropped.
struct Registered {
   name:     String,
   tag:      u32,
   _command: Command,
}

#[derive(Default)]
struct State {
   tags:       Tags,
   registered: Vec<Registered>,
}

thread_local! {
   static STATE: RefCell<State> = RefCell::default();
   static COMMAND: RefCell<Option<Command>> = const { RefCell::new(None) };
   static EDITOR: RefCell<Option<Editor>> = const { RefCell::new(None) };
   static LIST: RefCell<Option<List>> = const { RefCell::new(None) };
   static SAID: RefCell<Vec<LocalMessage>> = const { RefCell::new(Vec::new()) };
   static NEXT: Cell<u32> = const { Cell::new(MANAGE_TAG + 1) };
}

/// `name` as Discord takes the name of a command or an option.
fn slug(name: &str) -> String {
   name
      .trim()
      .chars()
      .map(|letter| if letter.is_whitespace() { '-' } else { letter })
      .take(LONGEST_NAME)
      .collect::<String>()
      .to_lowercase()
}

fn shape(tag: &Entry) -> CommandShape {
   let mut options = Vec::<CommandOption>::new();
   for argument in arguments(&tag.message) {
      let name = slug(&argument.name);
      if name == EPHEMERAL || options.iter().any(|option| option.name == name) {
         continue;
      }
      options.push(CommandOption {
         name,
         description: argument.name,
         kind: OptionKind::Text,
         required: argument.default.is_none(),
         ..Default::default()
      });
   }
   options.truncate(MOST_OPTIONS - 1);
   // Discord takes the required ones first.
   options.sort_by_key(|option| !option.required);
   options.push(CommandOption {
      name: EPHEMERAL.to_owned(),
      description: "Whether the response should only be visible to you".to_owned(),
      kind: OptionKind::Boolean,
      required: false,
      ..Default::default()
   });
   CommandShape::Options(options)
}

fn register(state: &mut State, tag: &Entry) -> Result<(), String> {
   let number = NEXT.get();
   NEXT.set(number + 1);
   let command =
      declare_command(number, &slug(&tag.name), &tag.name, None, &shape(tag)).map_err(|err| {
         match err {
            DeclareError::NotOnThisPlatform => "Commands are not available here.".to_owned(),
            DeclareError::Taken => format!("Command '{}' already exists.", tag.name),
            DeclareError::InvalidParameter(why) => why,
         }
      })?;
   state.registered.push(Registered {
      name:     tag.name.clone(),
      tag:      number,
      _command: command,
   });
   Ok(())
}

/// Registers what another tag's name kept from having a command until now.
fn register_missing(state: &mut State) {
   for tag in state.tags.all().to_vec() {
      if state.registered.iter().all(|held| held.name != tag.name) {
         // Why it has none was said when it was saved.
         let _ = register(state, &tag);
      }
   }
}

fn unregister(state: &mut State, name: &str) {
   state
      .registered
      .retain(|registered| registered.name != name);
}

/// Changes the tags, then saves them and draws the settings page anew.
fn change(change: impl FnOnce(&mut State) -> Result<(), String>) {
   let (changed, saved) = STATE.with_borrow_mut(|state| {
      let changed = change(state);
      register_missing(state);
      (changed, state.tags.save())
   });
   if let Err(why) = changed {
      toast(&why);
   }
   if !saved {
      toast("The tags could not be saved.");
   }
   show_settings();
}

fn remove(name: &str) {
   change(|state| {
      state.tags.remove(name);
      unregister(state, name);
      Ok(())
   });
}

/// Saves `tag`, which had the name `old` when it was edited.
fn save(old: &str, tag: Entry) {
   change(|state| {
      if !old.is_empty() && old != tag.name {
         state.tags.remove(old);
         unregister(state, old);
      }
      unregister(state, &tag.name);
      let registered = register(state, &tag);
      state.tags.add(tag);
      registered
   });
}

fn taken(name: &str) -> bool {
   STATE.with_borrow(|state| state.tags.get(name).is_some())
}

fn drawn(result: Result<(), UiError>) {
   if let Err(err) = result {
      write(Level::Warn, &format!("tag dialog: {}", err.name()));
   }
}

fn edit(tag: Entry) {
   EDITOR.set(None);
   drawn(Editor::open(tag, taken).map(|editor| EDITOR.set(Some(editor))));
}

fn with_editor(act: impl FnOnce(&mut Editor) -> Result<(), UiError>) {
   EDITOR.with_borrow_mut(|editor| {
      if let Some(editor) = editor {
         drawn(act(editor));
      }
   });
}

/// Answers in the chat as Discord's bot, for the user alone.
fn say(place: Place, answer: String) -> Outcome {
   let Some(note) = show_local(place, &answer, "Clyde") else {
      return Outcome::Reply(answer);
   };
   SAID.with_borrow_mut(|said| {
      if said.len() == MAX_SAID {
         said.remove(0);
      }
      said.push(note);
   });
   Outcome::None
}

/// Draws the tags' cards. `false` where the settings page takes none.
fn show_cards() -> bool {
   STATE.with_borrow(|state| {
      let names = || state.tags.all().iter().map(|tag| tag.name.as_str());
      LIST.with_borrow_mut(|list| {
         let shown = match list {
            Some(list) => list.show(names()),
            None => List::open(names()).map(|new| *list = Some(new)),
         };
         shown
            .inspect_err(|err| write(Level::Info, &format!("no cards: {}", err.name())))
            .is_ok()
      })
   })
}

/// A name as markdown shows it.
fn escaped(name: &str) -> String {
   let mut out = String::with_capacity(name.len());
   for letter in name.chars() {
      if letter.is_ascii_punctuation() {
         out.push('\\');
      }
      out.push(letter);
   }
   out
}

fn field(key: String, title: &str, look: &str, kind: FieldKind) -> Field {
   Field {
      key,
      title: title.to_owned(),
      description: (!look.is_empty()).then(|| look.to_owned()),
      kind,
   }
}

fn show_settings() {
   let notice = || FieldKind::Notice(false);
   let button = || FieldKind::Basic(Kind::Button(None));
   let mut fields = vec![field(
      "heading:tags".to_owned(),
      "Registered Tags",
      "",
      notice(),
   )];
   if show_cards() {
      fields.push(field(list::PLACE.to_owned(), "", "", notice()));
   } else {
      STATE.with_borrow(|state| {
         for Entry { name, .. } in state.tags.all() {
            fields.extend([
               field(format!("line:{name}"), &escaped(name), "", notice()),
               field(format!("{EDIT_KEY}{name}"), "Edit Tag", "pencil", button()),
               field(
                  format!("{DELETE_KEY}{name}"),
                  "Delete Tag",
                  "danger",
                  button(),
               ),
            ]);
         }
      });
   }
   fields.extend([
      field("row:create".to_owned(), "", "", notice()),
      field(CREATE_KEY.to_owned(), "Create Tag", "primary", button()),
   ]);
   define_page(&fields);
}

fn manage_shape() -> CommandShape {
   let branch = |name: &str, description: &str, options| {
      Branch::Subcommand(Subcommand {
         name: name.to_owned(),
         description: description.to_owned(),
         options,
      })
   };
   CommandShape::Subcommands(vec![
      branch("create", "Create a new tag", Vec::new()),
      branch("list", "List all your tags", Vec::new()),
      branch("delete", "Remove a tag by name", vec![CommandOption {
         name: "tag-name".to_owned(),
         description: "The name of the tag".to_owned(),
         kind: OptionKind::Text,
         required: true,
         ..Default::default()
      }]),
   ])
}

fn text(invocation: &Invocation, name: &str) -> Option<String> {
   invocation.arguments.iter().find_map(|argument| {
      match &argument.value {
         OptionValue::Text(text) if argument.name == name => Some(text.clone()),
         _ => None,
      }
   })
}

fn manage(invocation: &Invocation, place: Place) -> Outcome {
   match invocation.path.first().map(String::as_str) {
      Some("create") => {
         edit(Entry::default());
         Outcome::None
      },
      Some("delete") => {
         let name = text(invocation, "tag-name").unwrap_or_default();
         if !taken(&name) {
            return say(
               place,
               format!("A Tag with the name **{name}** does not exist!"),
            );
         }
         remove(&name);
         say(
            place,
            format!("Successfully deleted the tag **{name}**!"),
         )
      },
      Some("list") => {
         let list = STATE.with_borrow(|state| state.tags.list());
         say(place, if list.is_empty() {
            "Woops! There are no tags yet, use `/tags create` to create one!".to_owned()
         } else {
            list
         })
      },
      _ => Outcome::None,
   }
}

fn respond(number: u32, invocation: &Invocation, place: Place) -> Outcome {
   let message = STATE.with_borrow(|state| {
      let registered = state
         .registered
         .iter()
         .find(|registered| registered.tag == number)?;
      Some(state.tags.get(&registered.name)?.message.clone())
   });
   let Some(message) = message else {
      return Outcome::None;
   };
   let response = filled(&message, |name| text(invocation, &slug(name)));
   let ephemeral = invocation.arguments.iter().any(|argument| {
      argument.name == EPHEMERAL && matches!(argument.value, OptionValue::Boolean(true))
   });
   if ephemeral {
      say(place, response)
   } else {
      Outcome::Send(response)
   }
}

struct CustomCommands;

#[sunbird_sdk::plugin(
   platform: "desktop",
   grants: [messages],
   description: "Allows you to create custom slash commands / tags",
   version: "1.0.1",
   min_sunbird: "2026.12.24.1700",
   author: "V, Luny",
)]
impl Plugin for CustomCommands {
   async fn init() -> Result<(), String> {
      let tags = Tags::load()?;
      match declare_command(
         MANAGE_TAG,
         MANAGE,
         "Manage all custom commands",
         None,
         &manage_shape(),
      ) {
         Ok(command) => COMMAND.set(Some(command)),
         Err(err) => write(Level::Warn, &format!("no /{MANAGE}: {err:?}")),
      }
      STATE.with_borrow_mut(|state| {
         let missing = tags
            .all()
            .iter()
            .filter(|tag| register(state, tag).is_err())
            .count();
         if missing > 0 {
            write(Level::Warn, &format!("{missing} tags have no command"));
         }
         state.tags = tags;
      });
      show_settings();
      Ok(())
   }

   async fn invoked(tag: u32, invocation: Invocation, place: Place) -> Outcome {
      if tag == MANAGE_TAG {
         manage(&invocation, place)
      } else {
         respond(tag, &invocation, place)
      }
   }

   async fn setting_pressed(key: String) {
      if key == CREATE_KEY {
         edit(Entry::default());
      } else if let Some(name) = key.strip_prefix(EDIT_KEY) {
         let tag = STATE.with_borrow(|state| state.tags.get(name).cloned());
         if let Some(tag) = tag {
            edit(tag);
         }
      } else if let Some(name) = key.strip_prefix(DELETE_KEY) {
         remove(name);
      }
   }

   async fn ui_event(tag: u32, event: Event, _place: Place) {
      if let (Some((name, press)), Event::Press) = (list::pressed(tag), &event) {
         let tag = STATE.with_borrow(|state| state.tags.get(&name).cloned());
         match (tag, press) {
            (Some(tag), Press::Edit) => edit(tag),
            (Some(tag), Press::Delete) => remove(&tag.name),
            (None, _) => {},
         }
         return;
      }
      match (tag, event) {
         (dialog::ROOT, Event::Dismissed) | (dialog::CANCEL, Event::Press) => EDITOR.set(None),
         (dialog::NAME, Event::Input(name)) => with_editor(|editor| editor.name(name, taken)),
         (dialog::RESPONSE, Event::Input(text)) => {
            with_editor(|editor| editor.message(text, taken));
         },
         (dialog::GUIDE, Event::Press) => with_editor(Editor::toggle_guide),
         (dialog::SAVE, Event::Press) => {
            let result = EDITOR.with_borrow(|editor| editor.as_ref()?.result());
            if let Some((old, tag)) = result {
               EDITOR.set(None);
               save(&old, tag);
            }
         },
         _ => {},
      }
   }
}
