use std::{
   collections::BTreeMap,
   fs,
   path::{
      Path,
      PathBuf,
   },
};

use miniz_oxide::inflate::decompress_to_vec;
use plugin_harness::{
   App,
   scenario,
};

const CHANNEL: u64 = 500;

/// A folder of this process's own for what the user drops.
struct Desk(PathBuf);

impl Desk {
   fn new() -> Self {
      let path = std::env::temp_dir().join(format!("sunbird-auto-zipper-{}", std::process::id()));
      let _ = fs::remove_dir_all(&path);
      fs::create_dir_all(&path).expect("the folder is made");
      Self(path)
   }

   fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
      let path = self.0.join(name);
      fs::create_dir_all(path.parent().expect("a file is in a folder")).expect("folders are made");
      fs::write(&path, bytes).expect("the file is written");
      path
   }

   fn folder(&self, name: &str) -> PathBuf {
      let path = self.0.join(name);
      fs::create_dir_all(&path).expect("the folder is made");
      path
   }
}

impl Drop for Desk {
   fn drop(&mut self) {
      let _ = fs::remove_dir_all(&self.0);
   }
}

fn number(bytes: &[u8], at: usize, length: usize) -> usize {
   bytes[at..at + length]
      .iter()
      .rev()
      .fold(0, |all, byte| all << 8 | usize::from(*byte))
}

/// What is in a zip, read from its directory at the end as programs do.
fn unzip(zip: &[u8]) -> BTreeMap<String, Vec<u8>> {
   let end = zip.len() - 22;
   assert_eq!(&zip[end..end + 4], b"PK\x05\x06");
   let mut at = number(zip, end + 16, 4);
   let files = (0..number(zip, end + 10, 2))
      .map(|_| {
         assert_eq!(&zip[at..at + 4], b"PK\x01\x02");
         let packed = number(zip, at + 20, 4);
         let size = number(zip, at + 24, 4);
         let length = number(zip, at + 28, 2);
         let name = String::from_utf8(zip[at + 46..at + 46 + length].to_vec()).expect("a name");
         let local = number(zip, at + 42, 4);
         assert_eq!(&zip[local..local + 4], b"PK\x03\x04");
         assert_eq!(&zip[local + 30..local + 30 + length], name.as_bytes());
         let data = local + 30 + length;
         let bytes = decompress_to_vec(&zip[data..data + packed]).expect("the data inflates");
         assert_eq!(bytes.len(), size);
         let after = data + packed;
         assert_eq!(&zip[after..after + 4], b"PK\x07\x08");
         assert_eq!(zip[after + 4..after + 8], zip[at + 16..at + 20], "one checksum");
         at += 46 + length;
         (name, bytes)
      })
      .collect();
   assert_eq!(at, end, "the directory ends where the archive does");
   files
}

fn files(entries: &[(&str, &[u8])]) -> BTreeMap<String, Vec<u8>> {
   entries
      .iter()
      .map(|(name, bytes)| ((*name).to_owned(), bytes.to_vec()))
      .collect()
}

fn dropped(app: &App, paths: &[PathBuf]) -> Vec<(String, Vec<u8>)> {
   app.drop_files(CHANNEL, false, paths)
      .expect("the plugin takes the files")
}

fn exists(path: &Path) -> bool {
   path.exists()
}

scenario!(zips_a_listed_file_and_leaves_the_others_as_they_are, |app| {
   let desk = Desk::new();
   // Over a chunk, and nothing to compress well.
   let mut seed = 1_u32;
   let large = (0..2_500_000)
      .map(|_| {
         seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
         seed.to_le_bytes()[3]
      })
      .collect::<Vec<u8>>();
   let setup = desk.file("Setup.v2.EXE", &large);
   let staged = dropped(app, &[desk.file("cat.png", b"cat"), setup.clone(), desk.file("a.txt", b"a")]);
   let names = staged.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>();
   assert_eq!(names, ["cat.png", "Setup.v2.zip", "a.txt"]);
   assert_eq!(staged[0].1, b"cat");
   assert_eq!(unzip(&staged[1].1), files(&[("Setup.v2.EXE", &large)]));
   assert!(exists(&setup), "the user's own file stays");
});

scenario!(leaves_a_drop_without_a_listed_file_to_discord, |app| {
   let desk = Desk::new();
   let paths = [desk.file("cat.png", b"cat"), desk.file("exe", b"no extension")];
   assert_eq!(app.drop_files(CHANNEL, false, &paths), None);
   assert_eq!(app.drop_files(CHANNEL, true, &paths), None);
});

scenario!(zips_a_dropped_folder_with_the_folders_in_it, |app| {
   let desk = Desk::new();
   desk.file("My Art/one.txt", b"one");
   desk.file("My Art/deep/er/two \u{e9}.txt", b"two");
   desk.file("My Art/empty.bin", b"");
   let staged = dropped(app, &[desk.folder("My Art"), desk.file("cat.png", b"cat")]);
   assert_eq!(staged.len(), 2);
   assert_eq!(staged[0].0, "My Art.zip");
   assert_eq!(
      unzip(&staged[0].1),
      files(&[
         ("one.txt", b"one"),
         ("deep/er/two \u{e9}.txt", b"two"),
         ("empty.bin", b""),
      ])
   );
   assert_eq!(staged[1], ("cat.png".to_owned(), b"cat".to_vec()));
});

scenario!(an_empty_folder_is_an_empty_zip, |app| {
   let desk = Desk::new();
   let staged = dropped(app, &[desk.folder("Nothing")]);
   assert_eq!(staged[0].0, "Nothing.zip");
   assert_eq!(staged[0].1.len(), 22);
   assert!(unzip(&staged[0].1).is_empty());
});

scenario!(pasted_files_are_zipped_but_folders_are_not, |app| {
   let desk = Desk::new();
   let folder = desk.folder("Pictures.app");
   assert_eq!(app.drop_files(CHANNEL, true, &[folder]), None);
   let staged = app
      .drop_files(CHANNEL, true, &[desk.file("disc.iso", b"disc"), desk.file("a.txt", b"a")])
      .expect("the plugin takes the files");
   assert_eq!(staged[0].0, "disc.zip");
   assert_eq!(unzip(&staged[0].1), files(&[("disc.iso", b"disc")]));
   assert_eq!(staged[1].0, "a.txt");
});

scenario!(the_list_takes_extensions_as_people_write_them, |app| {
   let desk = Desk::new();
   app.setting("extensions").text(" TXT , .Tar.gz,, .png");
   let staged = dropped(app, &[
      desk.file("a.txt", b"a"),
      desk.file("b.tar.gz", b"b"),
      desk.file(".png", b"c"),
      desk.file("d.exe", b"d"),
   ]);
   let names = staged.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>();
   assert_eq!(names, ["a.zip", "b.tar.gz", ".png.zip", "d.exe"]);
});

scenario!(files_stay_with_discord_once_it_is_off, |app| {
   let desk = Desk::new();
   let paths = [desk.file("a.exe", b"a")];
   app.turn(false);
   assert_eq!(app.drop_files(CHANNEL, false, &paths), None);
});
