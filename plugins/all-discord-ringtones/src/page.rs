//! The settings page: a card for each way a call goes.

use crate::{
   sunbird::plugin::settings::{
      Choice as Entry,
      Field,
      FieldKind,
      Kind,
      Multiselect,
      Select,
      Slider,
      Value,
      define_page,
      get,
      get_list,
   },
   tunes::{
      Choice,
      Origin,
      Tune,
      Way,
   },
};

pub const TUNE: &str = "tune";
pub const SHUFFLED: &str = "shuffled";
pub const VOLUME: &str = "volume";
pub const PREVIEW: &str = "preview";

/// What the user set for calls that go `way`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Set {
   pub choice:   Choice,
   pub shuffled: Vec<String>,
   pub volume:   u8,
}

fn key(way: Way, part: &str) -> String {
   format!("{}.{part}", way.key())
}

/// A setting's key as its way and the part after it.
pub fn split(key: &str) -> Option<(Way, &str)> {
   let (prefix, part) = key.split_once('.')?;
   let way = Way::BOTH.into_iter().find(|way| way.key() == prefix)?;
   Some((way, part))
}

fn entry(key: String, title: &str, description: &str, kind: FieldKind) -> Field {
   Field {
      key,
      title: title.to_owned(),
      description: (!description.is_empty()).then(|| description.to_owned()),
      kind,
   }
}

fn option(value: &str, label: &str) -> Entry {
   Entry {
      value: value.to_owned(),
      label: label.to_owned(),
   }
}

/// Whether this Discord can play `tune`, one of whose names are `names`.
pub fn has(names: &[String], tune: &Tune) -> bool {
   match tune.from {
      Origin::Discord(name) => names.iter().any(|known| known == name),
      Origin::Web(_) => true,
   }
}

fn fields(way: Way, names: &[String], heard: Option<Way>, all: bool) -> Vec<Field> {
   let (title, description) = match way {
      Way::Incoming => {
         (
            "Incoming Calls",
            "The ringtone you hear when someone calls you",
         )
      },
      Way::Outgoing => {
         (
            "Outgoing Calls",
            "The sound you hear while you wait for someone to pick up",
         )
      },
   };
   let tunes = way
      .tunes()
      .iter()
      .filter(|tune| has(names, tune))
      .map(|tune| option(tune.id, tune.label))
      .collect::<Vec<_>>();
   let mut choices = vec![
      option(Choice::SHUFFLE, "Shuffle"),
      option(Choice::SEASON, "By Season"),
      option(Choice::DISCORD, "Discord's Own Choice"),
   ];
   choices.extend(tunes.iter().cloned());
   let mut fields = vec![
      entry(
         format!("card:{}", way.key()),
         title,
         description,
         FieldKind::Notice(false),
      ),
      entry(
         key(way, TUNE),
         "Ringtone",
         "Shuffle plays another one every call. By Season plays the Halloween, winter and April \
          Fools ones at their time of year, and Classic the rest of it",
         FieldKind::Basic(Kind::Select(Select {
            options: choices,
            default: Choice::SHUFFLE.to_owned(),
         })),
      ),
   ];
   if all || matches!(read(way).choice, Choice::Shuffle) {
      fields.push(entry(
         key(way, SHUFFLED),
         "Shuffle Between",
         "",
         FieldKind::Multiselect(Multiselect {
            default: tunes.iter().map(|tune| tune.value.clone()).collect(),
            options: tunes,
         }),
      ));
   }
   let (press, look) = if heard == Some(way) {
      ("Stop", "critical medium")
   } else {
      ("Preview", "positive medium")
   };
   fields.extend([
      entry(
         key(way, VOLUME),
         "Volume",
         "",
         FieldKind::Slider(Slider {
            default: 100.0,
            min:     0.0,
            max:     100.0,
            step:    5.0,
         }),
      ),
      entry(
         format!("row:{}", way.key()),
         "",
         "",
         FieldKind::Notice(false),
      ),
      entry(
         key(way, PREVIEW),
         press,
         look,
         FieldKind::Basic(Kind::Button(None)),
      ),
   ]);
   fields
}

/// Shows the page for a Discord whose sounds are `names`, while the user hears
/// the tune for `heard`. Fields that don't matter for what is chosen show with
/// `all` only.
pub fn define(names: &[String], heard: Option<Way>, all: bool) {
   let fields = Way::BOTH
      .into_iter()
      .flat_map(|way| fields(way, names, heard, all))
      .collect::<Vec<_>>();
   define_page(&fields);
}

/// What is set for `way`, whose fields have to be on the page.
pub fn read(way: Way) -> Set {
   let choice = match get(&key(way, TUNE)) {
      Value::Text(value) => Choice::read(&value),
      _ => Choice::Shuffle,
   };
   Set {
      choice,
      shuffled: get_list(&key(way, SHUFFLED))
         .unwrap_or_else(|| way.tunes().iter().map(|tune| tune.id.to_owned()).collect()),
      volume: match get(&key(way, VOLUME)) {
         Value::Number(volume) => percent(volume),
         _ => 100,
      },
   }
}

#[expect(
   clippy::cast_possible_truncation,
   clippy::cast_sign_loss,
   reason = "within a percentage"
)]
fn percent(volume: f64) -> u8 {
   volume.clamp(0.0, 100.0).round() as u8
}
