mod buffer;
mod build;
mod complete;
mod editor;
mod input;
mod json;
mod lsp;
mod syntax;
mod term;
mod tree;
mod update;

fn main() {
    // A file, a folder, or nothing (meaning the current folder).
    let path = std::env::args_os().nth(1).unwrap_or_else(|| ".".into());
    match path.to_str() {
        Some("--version") => return println!("rustease {}", update::VERSION),
        Some("--update") => return update_now(),
        _ => {}
    }
    update::clean_up();
    let result = editor::Editor::start(path.into()).and_then(|mut e| e.run());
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
