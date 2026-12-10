#[path = "winres.rs"] mod winres;

fn main() {
   winres::embed_with_icon(
      winres::Kind::Dll,
      "phoenix.dll",
      "Cindercord runtime for Discord Phoenix",
      None,
      Some(std::path::Path::new("../inject/cindercord.ico")),
   );
}
