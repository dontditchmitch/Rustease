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

fn main() {
    // A file, a folder, or nothing (meaning the current folder).
    let path = std::env::args_os().nth(1).unwrap_or_else(|| ".".into());
    let result = editor::Editor::start(path.into()).and_then(|mut e| e.run());
    if let Err(e) = result {
        eprintln!("rustease: {e}");
        std::process::exit(1);
    }
}
