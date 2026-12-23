Rustease - a small terminal text editor for Rust and C
======================================================

No external libraries. You only need Rust (cargo) to build it.

DOWNLOAD
    Ready-made programs are on the Releases page once a release is published:
    https://github.com/dontditchmitch/Rustease/releases

UPDATES
    Rustease looks for a newer release when it starts. If there is one, the
    bottom line says so. Ctrl+U installs it,
    then restart. Nothing is installed unless you ask.
        rustease --update     update without opening the editor
        rustease --version    show the version
    Set the environment variable RUSTEASE_NO_UPDATE_CHECK to turn off the
    check at startup. Updating needs curl (included with Windows 10 and 11).

PUBLISHING A RELEASE (maintainer)
    Change "version" in Cargo.toml, run cargo build, commit, then:
        git tag v0.2.0
        git push origin main v0.2.0
    The tag must match the version. GitHub builds and publishes the rest.

BUILD (in the rustease folder)
    cargo build --release

The program is then at target\release\rustease.exe on Windows,
or target/release/rustease on Linux.

To install it so you can type "rustease" anywhere:
    cargo install --path .

USE
    rustease src/main.rs
    rustease hello.c
    rustease            (opens your main folder)
    rustease C:\code\game   (copies that folder into the main folder)

MAIN FOLDER
    Everything you make lives in RusteaseProjects in your user folder
    (C:\Users\you\RusteaseProjects on Windows). Set RUSTEASE_HOME to use
    a different place.
    Opening a folder from somewhere else copies it there. The original is
    not changed, so later edits are only in the copy. Cargo's "target"
    build folder is not copied. An existing copy is never overwritten.
    Opening a single existing file edits it where it is.

KEYS
    Ctrl+E or F2    file panel (press again inside it to hide it)
    Ctrl+Space      complete code (Ctrl+N does the same)
    Ctrl+U          check for and install an update
    Ctrl+S          save
    Ctrl+Q          quit (press twice to discard unsaved changes)
    Ctrl+F          find (Enter to search, Esc to cancel)
    Ctrl+G          find next
    Ctrl+Z          undo
    Ctrl+Y          redo
    F5 or Ctrl+B    save and build only (does not run)
    F6 or Ctrl+R    save, build and run
    Ctrl+O          show the last output again

CODE COMPLETION
    Up / Down to choose, Enter or Tab to accept, Esc to close.
    Keep typing to narrow the list.

    For real completion, install the language servers:
        Rust:  rustup component add rust-analyzer
        C:     clangd (in MSYS2 or the LLVM installer), on your PATH
    Without them you get words from your open files and keywords.
    rust-analyzer needs a few seconds to read a project after you open it,
    and works best inside a Cargo project.

SELECTING AND EDITING SEVERAL LINES
    Shift+arrows / Home / End   select
    Ctrl+A                      select all
    Ctrl+C / Ctrl+X / Ctrl+V    copy, cut, paste (no selection: the line)
    Tab / Shift+Tab             indent / unindent the selected lines
    Ctrl+/                      comment or uncomment lines
    Alt+Up / Alt+Down           add cursors; type, Backspace or Delete on
                                all of them; Esc to finish

MOUSE
    Click to place the cursor, drag to select, click a line number to select
    the line, wheel to scroll, click files and folders in the file panel.
    For the terminal's own selection, hold Shift while dragging.
    Windows Terminal or the VS Code terminal is needed.

FILE PANEL
    Up / Down       move
    Enter / Right   open a file, or open and close a folder
    Left            close a folder, or jump to its parent
    Backspace       show the folder above (stops at the main folder)
    r               move or rename: edit the path and press Enter.
                    Naming an existing folder moves the item into it.
    d or Delete     move to the Trash folder (asks first). Deleting
                    something inside Trash removes it for good.
    o               open a folder (type or paste its path)
    h               go to the main folder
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

CLOCK
    Your local time is shown at the right of the status bar.

NOTES
    Use Windows Terminal or the VS Code terminal. VS Code may grab some
    Ctrl shortcuts for itself; F5/F6 or a separate terminal avoids that.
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
    editor/files.rs   moving, renaming and deleting
    editor/select.rs  selection, block editing and the mouse
    home.rs     the main folder and copying folders into it
    update.rs   checking for and installing new versions
    lsp.rs      talks to rust-analyzer and clangd
    json.rs     reads and writes their messages
    complete.rs the completion menu
    editor.rs   cursor, commands and drawing
