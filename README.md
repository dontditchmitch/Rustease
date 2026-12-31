# Rustease

A small, fast terminal text editor for Rust and C, for Windows and Linux.
It uses no external libraries.

The full user guide and development overview is in [GUIDE.txt](GUIDE.txt).

## Features

- Rust and C syntax colouring, line numbers and current-line highlight
- Code completion through `rust-analyzer` and `clangd`
- Build and run from the editor, jumping to the first error
- File panel: create, move, rename and delete files and folders
- Mouse support, selection, block editing and multiple cursors
- Status bar clock and a built-in updater

## Install

On Linux (64-bit Intel or AMD), this installs the latest release for your user:

```
wget -qO- https://raw.githubusercontent.com/dontditchmitch/Rustease/main/install.sh | sh
```

Download the program for your system from the
[Releases page](https://github.com/dontditchmitch/Rustease/releases), or build it
yourself with [Rust](https://rustup.rs):

```
git clone https://github.com/dontditchmitch/Rustease.git
cd Rustease
cargo install --path .
```

To use it, run it from Windows Terminal or the VS Code terminal:

```
rustease                  open your main folder
rustease hello.rs         open a file
rustease C:\code\game     copy a folder into the main folder and open it
```

## Keys

### Editing

| Key | Action |
|---|---|
| Ctrl+S | Save |
| Ctrl+Q | Quit (twice to discard unsaved changes) |
| Ctrl+Z / Ctrl+Y | Undo / redo |
| Ctrl+F / Ctrl+G | Find / find next |
| Ctrl+Space or Ctrl+N | Complete code |
| F4 | Show which language servers were found |
| F9 | Open the settings file |
| Shift+arrows, Home, End | Select |
| Ctrl+A | Select all |
| Ctrl+C / Ctrl+X / Ctrl+V | Copy / cut / paste (no selection: the line) |
| Tab / Shift+Tab | Indent / unindent selected lines |
| Ctrl+/ | Comment or uncomment lines |
| Alt+Up / Alt+Down | Add cursors (Esc to finish) |

Typing `(`, `[`, `{` or a quote adds the closing one and leaves the cursor in
between. Type the closer to step past it, or Backspace to remove both. With
text selected, the pair goes around it.

### Building

| Key | Action |
|---|---|
| F5 or Ctrl+B | Save all and build (does not run) |
| F6 or Ctrl+R | Save all, build and run |
| Ctrl+O | Show the last output again |
| F8 | Go to the next error |

After a failed build, Rustease jumps to the first error and shows its line and
message at the bottom. Error lines have red line numbers until the next build.

### Other

| Key | Action |
|---|---|
| Ctrl+E or F2 | Show or hide the file panel |
| Ctrl+U | Install an update |
| Ctrl+K | Add or remove a library |

### File panel

| Key | Action |
|---|---|
| Up / Down | Move |
| Enter or Right | Open a file, or open and close a folder |
| Left | Close a folder, or jump to its parent |
| Backspace | Show the folder above |
| n / m | New file / new folder |
| c | New Cargo project (`--lib` for a library) |
| r | Move or rename |
| d or Delete | Move to Trash (inside Trash: delete for good) |
| o | Open a folder by path |
| h | Go to the main folder |
| Esc | Back to the editor |

### Mouse

Click to place the cursor, drag to select, click a line number to select the
line, and scroll with the wheel. Files and folders in the panel can be clicked.
Hold Shift while dragging to use the terminal's own selection.

## Settings

Press **F9** to open `rustease.toml` in your main folder (`rustease --config`
prints where it is). Every setting is listed there, commented out; settings added\nby a newer version appear when it starts. Remove the
`#`, change the value and save; it applies at once.

```
[editor]
tab_width = 2
clock = 24

[build]
c_flags = "-Wall -g -std=c17"

[colors]
keyword = "#ff8800"

[keys]
save = "ctrl+w"
build = "f7"
```

Mistakes are reported on the bottom line and ignored. The single-letter keys in
the file panel and the arrow, Enter, Tab and Esc keys cannot be changed. The key
tables above show the defaults.

## Vi mode

Off by default. Press F9, set `vi_mode = true` under `[editor]` and save. The
status bar then shows the mode.

| Keys | Action |
|---|---|
| `h j k l`, `w b e`, `0 ^ $`, `gg G`, `{ }`, `%`, `f t F T ; ,` | move |
| `i a I A o O` | insert; Esc returns to normal |
| `d c y > <` + a movement, `iw aw i( a{ i"`, or doubled | edit |
| `x X s S D C Y r J ~ p P` | quick edits |
| `v V` | select |
| `u`, Ctrl+R, `.` | undo, redo, repeat |
| `/ n N *` | search |
| `:w :q :q! :wq :x :e FILE :12` | save, quit, open, go to line |
| `:s/old/new/`, `:%s/old/new/g` | replace (plain text, not patterns) |
| `:!COMMAND`, `:sh`, `:update` | shell and updates |

Numbers repeat, as in `3dd`. In normal mode Ctrl+R, Ctrl+D and Ctrl+U are redo
and half pages; in insert mode they keep their usual meaning. `j k l` also move
in the file panel.

The other controls keep working in vi mode: the mouse, Shift and Ctrl+A
selections, Ctrl+C, X, V, Ctrl+/, Tab and Shift+Tab on a selection, bracket
pairs, and code completion while inserting (Ctrl+N and Ctrl+P move in the list).
For multiline editing use Alt+Up or Down, or select lines with `V` and press `I`
or `A`; in normal mode `h l j k 0 $ x r p` act on every cursor, and a second Esc
ends it. With a selection, `( [ " '` wrap it.

Not included: registers, marks, macros, block selection,
splits and search patterns.

## Shell commands and scripts

Press **Ctrl+P** (or F7), type a command and press Enter. It runs in the folder
of the current file, using `sh` (`cmd` on Windows; set `shell` under `[build]`
to change that). Up and Down recall earlier commands. Press Enter on an empty
line to open a shell, and type `exit` to come back. Your files are saved first,
and changes the command makes to open files are loaded (Ctrl+Z undoes them).
Each command starts in the same place, so use `cd folder && command`.

**F6** also runs scripts: a file with a `#!` first line, or `.sh`, `.bash` and
`.ps1` (`.bat` and `.cmd` on Windows). F5 checks the syntax of shell scripts
without running them. On Windows, `.sh` files need `sh`, such as the one that
comes with Git.

## Main folder

Everything you make lives in `RusteaseProjects` in your user folder. Set
`RUSTEASE_HOME` to use a different place.

- Opening a folder from elsewhere **copies** it in. The original is not changed.
- Cargo's `target` folder is not copied, and an existing copy is never overwritten.
- Opening a single existing file edits it where it is.

## Building your code

| File | Command used |
|---|---|
| Rust in a Cargo project | `cargo build` / `cargo run` |
| Single Rust file | `rustc` |
| C file | `gcc -Wall -Wextra -g` |

C builds need `gcc` on your PATH. Only the open `.c` file is compiled; header
files are not built on their own. Press Ctrl+C to stop a running program and
return to Rustease.

## Libraries

Press Ctrl+K, type `add NAME` or `remove NAME`, and press Enter.

**Rust** (inside a Cargo project) runs `cargo add` or `cargo remove`, so
options such as `add serde --features derive` work. If a build fails because a
library is missing, Rustease offers to add it. Check the name before you say
yes: it downloads code from crates.io.

**C** libraries are linked automatically for common headers such as `math.h`,
`pthread.h`, `sqlite3.h` and `curl/curl.h`. Others you add are remembered in
`rustease-libs.txt` beside your `.c` files (`pkg-config` is used when it is
available). Rustease does not install C libraries; install them with your
system's package manager, such as MSYS2 on Windows.

## Code completion

Suggestions appear as you type: after two letters, or after `.`, `::` or `->`.
Press **Tab** to accept, Up or Down to choose (then Enter works too), and Esc
to close. Ctrl+Space asks at any time. Matching is loose, so `gtn` finds
`get_the_name`.

**rust-analyzer** (Rust) is searched for on your PATH, through `rustup`, and in
the VS Code extension. If there is none, Rustease downloads it in the
background the first time you open a Rust file. Set `RUSTEASE_NO_DOWNLOAD` to
prevent that, or `RUSTEASE_RUST_ANALYZER` to point at a particular copy.

**clangd** (C) is not downloaded: install it with MSYS2 or the LLVM installer.

Press **F4**, or run `rustease --tools`, to see what was found. Without a
language server you get keywords and words from your open files.

## Updates

Rustease checks for a newer release when it starts and tells you on the bottom
line. Nothing is installed until you press Ctrl+U; restart afterwards.

- `rustease --update` updates without opening the editor.
- `rustease --version` shows the version.
- Set `RUSTEASE_NO_UPDATE_CHECK` to turn off the startup check.

Updating needs `curl`, which is included with Windows 10 and 11.

## Source layout

```
src/
  main.rs          starts the program
  config.rs        the settings file
  update.rs        checks for and installs new versions
  editor/          the editor itself
    mod.rs         state, keys, cursor and search
    draw.rs        painting the screen
    panel.rs       file panel keys and prompts
    pairs.rs       brackets and quotes
    files.rs       move, rename and delete
    select.rs      selection, block editing and mouse
    completion.rs  completion menu handling
    shell.rs       the shell prompt
    vi.rs          vi mode
    libraries.rs   new projects and libraries
    run.rs         main loop, build and update
  text/            buffer (undo, load, save) and syntax colouring
  terminal/        input decoding, plus Linux and Windows code
  project/         main folder, file tree and compiling
  assist/          language server search and client, JSON and suggestions
```

## Development

```
cargo fmt
cargo test
cargo clippy --all-targets
```

GitHub builds, tests and lints every push on Windows and Linux.

To publish a release, change `version` in `Cargo.toml`, run `cargo build`,
commit and push. Then create a release on GitHub with a matching tag, such as
`v0.6.0`. The programs are built and attached automatically.

## Limits

- Undo goes back one keystroke at a time.
- C projects with several `.c` files are not built yet.
