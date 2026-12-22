mod buffer;
mod build;
mod complete;
mod editor;
mod home;
mod input;
mod json;
mod lsp;
mod syntax;
mod term;
mod tree;
mod update;

fn main() {
    // A file, a folder, or nothing (meaning the main folder).
    let path = std::env::args_os().nth(1);
    match path.as_ref().and_then(|p| p.to_str()) {
        Some("--version") => return println!("rustease {}", update::VERSION),
        Some("--update") => return update_now(),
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
