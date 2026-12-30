mod assist;
mod config;
mod editor;
mod project;
mod terminal;
mod text;
mod update;

const HELP: &str = "Usage: rustease [FILE or FOLDER]

  --help      show this
  --version   show the version
  --update    install the latest release
  --config    create the settings file and print where it is
  --tools     list the compilers and language servers found";

fn main() {
    // A file, a folder, or nothing (meaning the main folder).
    let path = std::env::args_os().nth(1);
    match path.as_ref().and_then(|p| p.to_str()) {
        Some("--version") => return println!("rustease {}", update::VERSION),
        Some("--update") => return update_now(),
        Some("--config") => return show_config(),
        Some("--tools") => return println!("{}", assist::tools::report()),
        Some("--help" | "-h") => return println!("{HELP}"),
        // Without this a mistyped option would become a new file.
        Some(option) if option.starts_with('-') => {
            eprintln!("rustease: unknown option {option}\n\n{HELP}");
            std::process::exit(2);
        }
        _ => {}
    }
    update::clean_up();
    let result = editor::Editor::start(path.map(Into::into)).and_then(|mut e| e.run());
    if let Err(e) = result {
        eprintln!("rustease: {e}");
        std::process::exit(1);
    }
}

fn update_now() {
    let result = update::check().and_then(|found| match found {
        Some(r) => update::install(&r).map(|()| format!("Updated to {}", r.version)),
        None => Ok(format!("Already up to date ({})", update::VERSION)),
    });
    match result {
        Ok(message) => println!("{message}"),
        Err(e) => {
            eprintln!("Update failed: {e}");
            std::process::exit(1);
        }
    }
}

fn show_config() {
    match project::home::dir().and_then(|home| config::Config::create(&home)) {
        Ok(path) => println!("{}", path.display()),
        Err(e) => eprintln!("rustease: {e}"),
    }
}
