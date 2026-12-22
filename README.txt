Rustease - a small terminal text editor for Rust and C
======================================================

No external libraries. You only need Rust (cargo) to build it.

BUILD (in the rustease folder)
    cargo build --release

The program is then at target\release\rustease.exe on Windows,
or target/release/rustease on Linux.

To install it so you can type "rustease" anywhere:
    cargo install --path .

USE
    rustease src/main.rs
    rustease hello.c
    rustease .          (a folder: starts in the file panel)
    rustease            (same as "rustease .")

KEYS
    Ctrl+E or F2    file panel (press again inside it to hide it)
    Ctrl+Space      complete code (Ctrl+N does the same)
    Ctrl+S          save
    Ctrl+Q          quit (press twice to discard unsaved changes)
    Ctrl+F          find (Enter to search, Esc to cancel)
    Ctrl+G          find next
    Ctrl+Z          undo
    Ctrl+Y          redo
    F5 or Ctrl+B    save and build
    F6 or Ctrl+R    save, build and run

CODE COMPLETION
    Up / Down to choose, Enter or Tab to accept, Esc to close.
    Keep typing to narrow the list.

    For real completion, install the language servers:
        Rust:  rustup component add rust-analyzer
        C:     clangd (in MSYS2 or the LLVM installer), on your PATH
    Without them you get words from your open files and keywords.
    rust-analyzer needs a few seconds to read a project after you open it,
    and works best inside a Cargo project.

FILE PANEL
    Up / Down       move
    Enter / Right   open a file, or open and close a folder
    Left            close a folder, or jump to its parent
    Backspace       show the folder above
    n               new file
    m               new folder (same thing as a directory)
    A new item goes inside the selected folder if it is open, otherwise
    next to the selected item. The bottom line shows where. You can type a
    path such as util/math.rs to create the folder and file together.
    Esc             back to the editor
    Switching files keeps unsaved edits in memory. Quitting warns you,
    and building saves all changed files first.

BUILDING YOUR CODE FROM THE EDITOR
    Rust file inside a Cargo project: cargo build / cargo run
    Rust file on its own: rustc
    C file: gcc -Wall -Wextra -g (gcc must be installed and on your PATH)
    On an error, the file is opened and the cursor jumps to the first one.

NOTES
    Use Windows Terminal or the VS Code terminal. VS Code may grab some
    Ctrl shortcuts for itself; F5/F6 or a separate terminal avoids that.
    After resizing the window, press any key to redraw.
    Undo goes back one keystroke at a time.
    Multi-file C projects are not built yet.

CODE LAYOUT (src folder)
    main.rs     starts the editor
    term.rs     Windows and Linux specific code
    input.rs    turns terminal input into key presses
    buffer.rs   the text, undo/redo, load and save
    syntax.rs   colouring for Rust and C
    build.rs    compiling and finding errors
    tree.rs     the file panel
    lsp.rs      talks to rust-analyzer and clangd
    json.rs     reads and writes their messages
    complete.rs the completion menu
    editor.rs   cursor, commands and drawing
