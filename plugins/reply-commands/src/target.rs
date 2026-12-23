//! Which box of an open command the person a reply answers goes in.

use std::collections::HashMap;

/// What a command's option is called when Discord's list never told its type.
const PEOPLE: &[&str] = &[
   "member", "mention", "person", "persona", "someone", "target", "user", "usuario", "who",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandOption {
   pub names:  Vec<String>,
   /// It takes a person.
   pub person: bool,
}

/// What each app calls its options, by the app.
type Options = Vec<(String, Vec<CommandOption>)>;

/// The options of every command seen, by its words, like `interact hug`. Apps
/// can share a name, so each keeps its own.
#[derive(Default)]
pub struct Commands(HashMap<String, Options>);

impl Commands {
   /// Takes in what `app`'s command is like now.
   pub fn learn(&mut self, words: String, app: &str, options: Vec<CommandOption>) {
      let known = self.0.entry(words).or_default();
      match known.iter_mut().find(|(of, _)| of == app) {
         Some((_, before)) => *before = options,
         None => known.push((app.to_owned(), options)),
      }
   }

   /// The words of the command whose empty box `text` ends in, when a person
   /// goes there.
   pub fn blank<'t>(&self, text: &'t str) -> Option<&'t str> {
      let typed = text.strip_prefix('/')?;
      let command = self.command(typed);
      let Some(open) = typed.strip_suffix(':') else {
         // Discord puts what is typed next in the first option.
         let (words, options, rest) = command?;
         let mut firsts = options.iter().map(|(_, options)| options.first());
         let person = firsts.all(|first| first.is_some_and(|option| option.person));
         return (rest.is_empty() && person).then_some(words);
      };
      let (before, name) = open.rsplit_once(' ').filter(|(_, name)| !name.is_empty())?;
      let (words, person) = match command {
         Some((words, options, _)) => {
            let mut called = options
               .iter()
               .flat_map(|(_, options)| options)
               .filter(|option| option.names.iter().any(|known| known == name))
               .peekable();
            (
               words,
               called.peek().is_some() && called.all(|option| option.person),
            )
         },
         None => (before, PEOPLE.contains(&name)),
      };
      person.then_some(words)
   }

   /// The longest command `typed` starts with: its words, its options and what
   /// follows its space.
   fn command<'t>(&self, typed: &'t str) -> Option<(&'t str, &Options, &'t str)> {
      typed
         .match_indices(' ')
         .take(3)
         .filter_map(|(at, _)| Some((&typed[..at], self.0.get(&typed[..at])?, &typed[at + 1..])))
         .last()
   }
}

#[cfg(test)]
mod tests {
   use super::*;

   fn option(name: &str, person: bool) -> CommandOption {
      CommandOption {
         names: vec![name.to_owned()],
         person,
      }
   }

   fn commands() -> Commands {
      let mut commands = Commands::default();
      commands.learn("interact hug".to_owned(), "app", vec![option(
         "member", true,
      )]);
      commands.learn("interact kiss".to_owned(), "app", vec![
         option("member", true),
         option("cheeks", false),
      ]);
      commands.learn("8ball".to_owned(), "app", vec![option("question", false)]);
      commands.learn("ship".to_owned(), "app", vec![option("user", false)]);
      commands
   }

   fn place(text: &str) -> Option<String> {
      commands().blank(text).map(str::to_owned)
   }

   #[test]
   fn a_person_goes_in_an_empty_box() {
      assert_eq!(
         place("/interact kiss member:").as_deref(),
         Some("interact kiss")
      );
      assert_eq!(place("/interact hug ").as_deref(), Some("interact hug"));
      assert_eq!(place("/unseen user:").as_deref(), Some("unseen"));
   }

   #[test]
   fn other_boxes_and_words_are_left_alone() {
      for text in [
         "",
         "/",
         "hello member:",
         "/member:",
         "/interact",
         "/interact hug",
         "/interact kiss member:a",
         "/interact kiss member:<@1>",
         "/interact kiss member:<@1> cheeks:",
         "/8ball ",
         "/8ball question:",
         "/ship ",
         "/ship user:",
         "/unseen ",
         "/unseen text:",
      ] {
         assert_eq!(place(text), None, "{text}");
      }
   }

   #[test]
   fn apps_sharing_a_name_have_to_agree() {
      let mut commands = commands();
      commands.learn("interact hug".to_owned(), "other", vec![option(
         "member", false,
      )]);
      assert_eq!(commands.blank("/interact hug "), None);
      assert_eq!(commands.blank("/interact hug member:"), None);
   }

   #[test]
   fn a_changed_command_replaces_what_it_was() {
      let mut commands = commands();
      commands.learn("ship".to_owned(), "app", vec![option("user", true)]);
      assert_eq!(commands.blank("/ship "), Some("ship"));
      commands.learn("ship".to_owned(), "app", Vec::new());
      assert_eq!(commands.blank("/ship "), None);
   }
}
