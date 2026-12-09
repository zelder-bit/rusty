# Rusty walkthrough 🦀📁

This document explains how Rusty works, from the moment XFCE runs `rusty ~/Documents` to the moment a folder full of coloured tiles appears and you paste a file into it. It goes file by file, shows the important code, and explains the Rust syntax and the GTK ideas behind it as they come up.

You don't need to know Rust or GTK to follow along. When a new idea appears, it is explained right there, and section 21 is a cheat sheet of every piece of Rust syntax the code uses.

Contents

1. [The big picture](#1-the-big-picture)
2. [The files and how they fit together](#2-the-files-and-how-they-fit-together)
3. [GTK 4 and gtk-rs in ten minutes](#3-gtk-4-and-gtk-rs-in-ten-minutes)
4. [`Cargo.toml`: the crate, its dependencies, the release build](#4-cargotoml-the-crate-its-dependencies-the-release-build)
5. [`main.rs`: start-up, command-line options and shared state](#5-mainrs-start-up-command-line-options-and-shared-state)
6. [`settings.rs`: your preferences on disk](#6-settingsrs-your-preferences-on-disk)
7. [`fileops.rs`: the file model and file operations](#7-fileopsrs-the-file-model-and-file-operations)
8. [`archive.rs`: compress and extract](#8-archivers-compress-and-extract)
9. [`integration.rs`: bookmarks, default file manager, terminal](#9-integrationrs-bookmarks-default-file-manager-terminal)
10. [`window/mod.rs`: one window](#10-windowmodrs-one-window)
11. [`window/views.rs`: tiles and the details list](#11-windowviewsrs-tiles-and-the-details-list)
12. [`window/pane.rs`: Places, Pinned and Devices](#12-windowpaners-places-pinned-and-devices)
13. [`window/actions.rs` and `menus.rs`: everything you can do](#13-windowactionsrs-and-menusrs-everything-you-can-do)
14. [`window/clipboard.rs`: copy, cut, paste, drag and drop](#14-windowclipboardrs-copy-cut-paste-drag-and-drop)
15. [`dialog.rs` and `window/personalize.rs`: dialogs and Personalize](#15-dialogrs-and-windowpersonalizers-dialogs-and-personalize)
16. [`style.rs`, the CSS, and `blocks.rs`: the look](#16-stylers-the-css-and-blocksrs-the-look)
17. [`updates.rs`: Check for Updates](#17-updatesrs-check-for-updates)
18. [Following one paste all the way through](#18-following-one-paste-all-the-way-through)
19. [Safety choices](#19-safety-choices)
20. [Tests, installing, and releases](#20-tests-installing-and-releases)
21. [Rust syntax cheat sheet](#21-rust-syntax-cheat-sheet)

---

## 1. The big picture

Rusty is a **file manager**: a program that shows the files and folders on your computer and lets you open, copy, move, rename, compress and delete them. It is built to slot into the **XFCE** desktop in place of XFCE's own file manager, Thunar.

It is written in **Rust**, a programming language that compiles to a fast native program and checks a whole class of memory mistakes before the program ever runs. The window, buttons and lists come from **GTK 4**, the same toolkit XFCE's own apps are built with (they use GTK 3; GTK 4 is its successor and reads the same theme settings). Rust talks to GTK through **gtk-rs**, a set of Rust libraries ("crates") that wrap GTK's C functions.

Here is how the pieces talk to each other:

```
                ┌──────────────────────────── rusty (one process) ─────────────────────────────┐
                │                                                                              │
 XFCE runs ────▶│ main.rs ──▶ gtk::Application ──▶ window::Win  (one per window)               │
 "rusty DIR"    │   │            │                     │  ├─ views.rs    tiles / details list   │
                │   │            │                     │  ├─ pane.rs     Places, Pinned, Devices│
 you ──────────▶│   │            │                     │  ├─ actions.rs  win.copy, win.trash …  │
 keyboard       │   │            │                     │  └─ clipboard.rs                       │
 mouse          │   │            │                     │                                        │
                │   ▼            ▼                     ▼  worker threads (gio::spawn_blocking)  │
                │ settings.rs  style.rs + CSS     fileops.rs, archive.rs, updates.rs            │
                │ ~/.config/   (the look)              │            │            │              │
                │ rusty/                               │            │            │              │
                └──────────────────────────────────────┼────────────┼────────────┼──────────────┘
                                                       ▼            ▼            ▼
                                              GIO / GVfs        your disk     curl → GitHub
                                        (file://, trash://, smb://, sftp://, USB sticks)
```

Three rules shape the whole design:

1. **The window never waits on the disk.** Listing a folder, copying files, building a zip or asking GitHub for the latest version all happen on **worker threads**. The window keeps drawing and answering clicks while they run, and the result is handed back when it's ready.
2. **Fit in with XFCE, don't fight it.** Rusty reads the XFCE theme's colours, uses the same bookmarks file as Thunar, puts files on the clipboard in the same format Thunar does, opens files with your XFCE default apps, and registers itself in *Settings › Default Applications* the same way Thunar does.
3. **One source of truth for each fact.** The settings live in one struct, the list of files in one list model that both views share, the "make Rusty the default" logic in one function that the Personalize button, `install.sh` and `rusty --set-default` all call.

---

## 2. The files and how they fit together

```
rusty/
├── Cargo.toml              the crate: name, version, dependencies, release build settings
├── Cargo.lock              the exact versions of every dependency, so builds are repeatable
├── install.sh              builds a release and installs it for you (or system-wide)
├── README.md               what Rusty is and how to install it
├── WALKTHROUGH.md          this document
├── LICENSE                 MIT
├── src/
│   ├── main.rs             start-up, command-line options, state shared by all windows
│   ├── settings.rs         Mode, Accent, View, SortKey and the settings file
│   ├── fileops.rs          FileItem, folder listing, copy/move/trash/delete/restore, sorting keys
│   ├── archive.rs          compress to .zip / .tar.gz, extract .zip / .tar / .tar.gz
│   ├── integration.rs      GTK bookmarks, default file manager, opening a terminal
│   ├── dbus.rs             org.freedesktop.FileManager1 ("Show in folder" from other apps)
│   ├── dialog.rs           the flat dialogs: small prompt / confirm ones and a larger scrollable one
│   ├── style.rs            builds the CSS for the current mode and accent colour
│   ├── aero.rs             Aero mode's background picture
│   ├── blocks.rs           Blocks mode: the pixel font and the generated voxel textures
│   ├── markdown.rs         light Markdown (AI answers) as Pango markup
│   ├── updates.rs          Check for Updates: asks GitHub for the latest release
│   ├── chats/              Recent chats: what coding agents touched
│   │   ├── mod.rs          the Chat model, the Harness trait, shared helpers
│   │   ├── claude.rs       Claude Code's session logs
│   │   └── opencode.rs     OpenCode's session database
│   ├── ai/                 AI actions, without any GTK: prompts, plans, the CLI providers
│   └── window/
│       ├── mod.rs          the Win struct, its constructor and shared helpers
│       ├── layout.rs       building the window's widgets
│       ├── signals.rs      hooking the widgets up; clicks and activations
│       ├── navigation.rs   history, breadcrumbs, the location entry, watching the folder
│       ├── listing.rs      loading a folder, sorting, the sort header, filter and status bar
│       ├── banner.rs       the message banner
│       ├── views.rs        the tile grid and the details list (cell factories, thumbnails)
│       ├── pane.rs         the left-hand pane
│       ├── actions.rs      every win.* action and the file-view shortcuts
│       ├── app_actions.rs  app.* actions and keyboard accelerators
│       ├── updates.rs      the update check, offer, install and restart
│       ├── menus.rs        right-click menus and the ☰ menu
│       ├── clipboard.rs    copy, cut, paste, drag and drop
│       ├── personalize.rs  the Personalize popover
│       ├── chats.rs        the Recent chats panel
│       ├── ai.rs           the AI actions' menus, previews and results
│       └── ai_settings.rs  the AI Settings dialog
├── data/
│   ├── style.css           the flat tile look, with @@tokens@@ for colours
│   ├── aero.css            extra rules for Aero mode
│   ├── blocks.css          extra rules for Blocks mode
│   ├── rusty.desktop.in    the menu entry (installed as rusty.desktop)
│   ├── rusty-helper.desktop.in   the XFCE "preferred file manager" entry
│   ├── icons/rusty.svg     the rusted-folder app icon
│   └── fonts/              Pixelify Sans and its licence (OFL.txt), used by Blocks mode
└── docs/                   screenshots used by the README
```

A Rust program is a **crate**. Its root is `src/main.rs`, and every other file becomes part of it through a `mod` line:

```rust
mod archive;
mod blocks;
mod dialog;
mod fileops;
mod integration;
mod settings;
mod style;
mod updates;
mod window;
```

`mod archive;` tells the compiler "there is a module called `archive`; its code is in `src/archive.rs`". `mod window;` finds the folder `src/window/` and reads `src/window/mod.rs`, which in turn declares its own sub-modules (`mod views;`, `mod pane;` …). Code in one module reaches another with a path such as `crate::fileops::human_size` ("from the root of this crate, go into `fileops`, take `human_size`"), or `super::Win` ("the parent module's `Win`").

Things are **private** to their module unless marked `pub`. `pub(super)` means "visible to the parent module only". You'll see that a lot in `window/`: the helpers in `views.rs` are `pub(super)` so `window/mod.rs` can use them, but nothing outside `window/` can.

---

## 3. GTK 4 and gtk-rs in ten minutes

### Widgets and the widget tree

Everything you see is a **widget**: a `gtk::Button`, a `gtk::Label`, a `gtk::Box` (a row or column that holds other widgets), a `gtk::ScrolledWindow`, and so on. Widgets nest inside each other to form a tree, with a `gtk::ApplicationWindow` at the top.

gtk-rs offers two ways to make a widget. A plain constructor:

```rust example
let pane = gtk::Box::new(gtk::Orientation::Vertical, 0);
```

or a **builder**, which reads like a list of settings and ends with `.build()`:

```rust
        let heading = gtk::Label::builder().xalign(0.0).ellipsize(pango::EllipsizeMode::End).build();
```

`xalign(0.0)` lines the text up on the left; `ellipsize(End)` cuts long names off with "…" instead of making the window wider.

### Signals and closures

When something happens to a widget (a click, a key press, a change of text), GTK emits a **signal**. You react by connecting a **closure**, a small unnamed function written with bars around its arguments:

```rust example
button.connect_clicked(|b| println!("clicked {b:?}"));
```

`|b| …` is a closure taking one argument, the button. If the closure needs a value from around it, it **captures** it. Adding `move` in front (`move |b| …`) means "take ownership of what you capture", which is almost always what GTK needs, because the closure has to live as long as the button does.

### GObject, reference counting and `clone()`

GTK is written in C on top of **GObject**, a system for objects with reference counts. Every gtk-rs widget value is really a pointer plus a reference count. That is why you'll see `.clone()` on widgets everywhere: cloning a `gtk::Label` does **not** copy the label, it makes a second handle to the same label and bumps the count. The label is destroyed when the last handle is dropped.

Rust's own version of this, for plain Rust values, is `Rc<T>` ("reference counted"). Rusty keeps each window's state in an `Rc<Win>`.

### The cycle problem, and `Weak`

A window owns its buttons. If a button's click handler also owned the window (`Rc<Win>`), the two would keep each other alive forever and closing the window would leak it. The fix is a **weak reference**, `Weak<Win>`: a handle that does not keep the window alive. Before using it you **upgrade** it, which gives `Some(Rc<Win>)` if the window still exists and `None` if it has gone:

```rust
        self.btn_tiles.connect_toggled(glib::clone!(#[strong] w, move |b| {
            let Some(s) = w.upgrade() else { return };
            if b.is_active() {
                s.apply_view(View::Tiles);
            }
        }));
```

Read it as: "when the Tiles button is toggled, if the window still exists call it `s`, otherwise stop; if the button is now pressed, switch to tile view". `glib::clone!(#[strong] w, …)` is a gtk-rs helper macro that clones `w` into the closure for you. Since `w` is the `Weak`, the closure holds a weak reference. This pattern, `let Some(s) = w.upgrade() else { return };`, appears in nearly every handler in Rusty.

### Actions and menus

Rather than wiring every menu item and keyboard shortcut to its own closure, GTK has **actions**: named commands such as `win.copy` or `app.quit`. A `win.` action belongs to one window, an `app.` action to the whole application. Menus, buttons and shortcuts just name the action:

```rust
            ("go-previous-symbolic", "Back (Alt+Left)", "win.back"),
```

That line is part of a list used to make the Back button: icon name, tooltip, action. Clicking the button runs `win.back`; pressing Alt+Left runs `win.back`; both arrive in the same place. An action can be disabled (`set_enabled(false)`), and every button and menu item pointing at it greys out on its own.

Actions can carry a parameter (`win.compress::zip`, the part after `::` is a string) or hold a **state** (`app.show-hidden` is on or off, and its menu item shows a tick).

### List models, factories, and recycling

A folder can hold 50,000 files. Making 50,000 tile widgets would be slow, so GTK 4 list views only make widgets for the rows you can see, and **recycle** them as you scroll. Three parts make this work:

1. A **model** holds the data, one object per file. Rusty uses a `gio::ListStore`.
2. Models can be stacked: a `gtk::FilterListModel` hides some items (hidden files, search), and a `gtk::MultiSelection` remembers which are selected.
3. A **factory** (`gtk::SignalListItemFactory`) makes and fills the widgets. It emits `setup` when a new empty widget is needed, `bind` to show a particular file in it, `unbind` when that file scrolls away, and `teardown` when the widget is thrown away.

Both views (the tile grid and the details list) sit on the **same** selection model, so switching views keeps your selection.

### The main loop, threads and `async`

GTK runs a **main loop** on the main thread: wait for an event, handle it, redraw, repeat. If a handler takes two seconds (copying a big file), the window freezes for two seconds. So slow work goes to a worker thread:

```rust example
glib::spawn_future_local(async move {
    let result = gio::spawn_blocking(move || slow_work()).await;
    // back on the main thread: safe to touch widgets
});
```

`gio::spawn_blocking` runs the closure on a pool of worker threads and gives back a **future**, a value that will be ready later. `.await` waits for it *without* blocking the main loop: GTK carries on drawing and handling clicks, and the code after `.await` runs when the result arrives. `glib::spawn_future_local` starts that `async` block on the main loop.

There is one hard rule: **GTK widgets may only be touched on the main thread.** Rust enforces it. Widgets are not `Send` (the marker for "safe to move to another thread"), so the compiler refuses to let you pass one into `spawn_blocking`. That is why worker code in Rusty only ever receives plain data such as URIs (`String`) and paths (`PathBuf`).

### GIO and GVfs

**GIO** is GTK's input/output library. Its `gio::File` is not a file on disk but a *location*: `file:///home/ben/notes.txt`, `trash:///`, `smb://nas/photos`, `sftp://server/home`. The same calls (`enumerate_children`, `copy`, `trash`, `delete`) work on all of them. The non-local ones are provided by **GVfs**, a set of background services XFCE already runs. That is how Rusty gets a Trash, network shares and USB sticks without writing any code for them.

---

## 4. `Cargo.toml`: the crate, its dependencies, the release build

**Cargo** is Rust's build tool and package manager. `Cargo.toml` describes the crate:

```toml
[package]
name = "rusty"
description = "A flat, tile-based file manager for XFCE"
license = "MIT"
edition = "2024"
rust-version = "1.85"
```

* `name` is also the name of the program Cargo builds (`target/release/rusty`).
* `edition = "2024"` picks the version of the Rust language rules. Editions let Rust change small details without breaking older code; `let … else` and `if let` chains used here are fine in it.
* `rust-version = "1.85"` is the oldest compiler that can build Rusty. If yours is older, Cargo says so instead of failing with a confusing error.
* The `version` line (left out above because it changes every release) is what `rusty --version`, the About dialog and Check for Updates report. The program reads it at compile time with `env!("CARGO_PKG_VERSION")`.

The dependencies:

```toml
[dependencies]
flate2 = "1.1.11"
gdk-pixbuf = "0.22.11"
gtk = { version = "0.11.5", package = "gtk4", features = ["v4_8"] }
serde = { version = "1.0.229", features = ["derive"] }
serde_json = "1.0.157"
tar = "0.4.46"
zip = { version = "7.3.0", default-features = false, features = ["deflate"] }
```

| Crate | What Rusty uses it for |
| --- | --- |
| `gtk` (published as `gtk4`) | the whole user interface. It also re-exports `gio`, `glib`, `gdk` and `pango`, so they don't need their own lines. |
| `gdk-pixbuf` | loading images to make thumbnails, and saving the Blocks textures as PNGs |
| `serde`, `serde_json` | turning the `Settings` struct into JSON and back, and reading GitHub's reply in Check for Updates |
| `zip` | reading and writing `.zip` files |
| `tar`, `flate2` | reading and writing `.tar` files, and the gzip compression in `.tar.gz` |

Two details are worth knowing:

* `package = "gtk4"` with the name `gtk`: the crate on crates.io is called `gtk4`, but the code can write `gtk::Button` instead of `gtk4::Button`.
* `features = ["v4_8"]` turns on the parts of the GTK API added up to GTK 4.8, and makes 4.8 the minimum Rusty needs at run time. Debian 12, Ubuntu 22.10 and anything newer have it. Newer features such as `gtk::UriLauncher` (4.10) are deliberately not used, so Rusty keeps working on those older systems.
* `zip` with `default-features = false, features = ["deflate"]` builds only the ordinary zip compression. The default build would also pull in bzip2, zstd, AES encryption and more, with a lot more to compile.

The release build is tuned for size:

```toml
[profile.release]
lto = "thin"
strip = true
```

**LTO** ("link-time optimisation") lets the compiler optimise across crates at the very end, which makes the program a little faster and smaller; `"thin"` is the cheaper variant. `strip = true` removes debugging symbols from the finished binary.

`Cargo.lock` records the exact version of every crate (and every crate *they* use) that the last build used. `install.sh` builds with `--locked`, so your build uses exactly those versions.

---

## 5. `main.rs`: start-up, command-line options and shared state

### `main` and the `gtk::Application`

```rust
fn main() -> glib::ExitCode {
    let app = gtk::Application::builder()
        .application_id(integration::APP_ID)
        .flags(gio::ApplicationFlags::HANDLES_OPEN)
        .build();
```

A `gtk::Application` is the object that owns all of Rusty's windows. Its **application id** is a reverse-domain name:

```rust
pub const APP_ID: &str = "io.github.zelder_bit.Rusty";
```

GTK uses it to make Rusty a **single-instance** app. The first `rusty` you start registers that name on the session's message bus (D-Bus). If you run `rusty ~/Music` while Rusty is already running, the new process notices the name is taken, sends "please open `~/Music`" to the running one, and exits. The running Rusty opens a new window. This is why opening a second folder is instant, and why every window shares the same settings and clipboard.

`HANDLES_OPEN` says "this app can be given files to open". GTK then turns command-line arguments such as `rusty ~/Music smb://nas/share` into a list of `gio::File`s and emits the `open` signal with them.

### Command-line options

```rust
    app.add_main_option("version", glib::Char::from(b'v'), glib::OptionFlags::NONE, glib::OptionArg::None, "Print the version and exit", None);
```

`add_main_option` registers `--version` (and `-v`), so it shows up in `rusty --help`. `--set-default` and `--unset-default` are added the same way. They are handled before any window opens:

```rust
    app.connect_handle_local_options(|_, opts| {
        if opts.contains("version") {
            println!("rusty {}", env!("CARGO_PKG_VERSION"));
            return std::ops::ControlFlow::Break(glib::ExitCode::SUCCESS);
        }
        let problems = if opts.contains("set-default") {
            integration::make_default()
        } else if opts.contains("unset-default") {
            integration::unset_default()
        } else {
            return std::ops::ControlFlow::Continue(()); // start the app
        };
```

`handle-local-options` runs in the process you just started, before it contacts any running Rusty. The handler returns a `ControlFlow`: `Break(code)` means "stop here and exit with this code", `Continue(())` means "carry on and start the app normally". `--set-default` prints any problems to the terminal (`eprintln!` writes to standard error) and exits with failure if there were any, which is what lets `install.sh` report a problem.

### Start-up, activate, open

```rust
    app.connect_startup(|app| {
        let sh = shared();
        style::install(&sh.provider);
        blocks::write_textures();
        install_icon();
        {
            let s = sh.settings.borrow();
            style::apply(&sh.provider, &s.accent, s.mode);
        }
        window::register_app_actions(app);
    });
```

`startup` runs once, in the first Rusty process, before any window exists:

1. `style::install` attaches Rusty's stylesheet to the screen (see [§16](#16-stylers-the-css-and-blocksrs-the-look)).
2. `blocks::write_textures` draws the Blocks-mode textures into `~/.cache/rusty/blocks/`.
3. `install_icon` makes the rusted-folder icon available even if you're running a development build that was never installed.
4. `style::apply` builds the CSS for your saved mode and accent and loads it.
5. `register_app_actions` creates the app-wide actions (`app.quit`, `app.about`, `app.show-hidden`, `app.sort` …) and the keyboard shortcuts.

The inner `{ … }` block is there on purpose: `sh.settings.borrow()` borrows the settings, and the borrow ends at the closing brace (see `RefCell` below).

```rust
    app.connect_activate(|app| new_window(app, None, None));
```

`activate` happens when Rusty is started with no folder: open a window at your home folder.

```rust
    app.connect_open(|app, files, _hint| {
        for f in files {
            let ty = f.query_file_type(gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE);
            if ty == gio::FileType::Regular {
                // A file: show its folder with the file selected.
                let name = f.basename().map(|b| b.to_string_lossy().into_owned());
                new_window(app, f.parent(), name);
            } else {
                new_window(app, Some(f.clone()), None);
            }
        }
    });
```

`open` gets each argument as a `gio::File`. A folder opens in a new window. A *file* opens a window on its parent folder with that file selected, which is what other apps expect when they ask the file manager to "show this file in its folder".

`gio::Cancellable::NONE` appears in almost every GIO call. Many GIO functions accept a "cancellable" so another part of the program can stop them half-way; `NONE` means "this one can't be cancelled".

Finally:

```rust
    blocks::register_font();
    app.run()
}
```

`register_font` makes the bundled pixel font available to this process (see [§16](#blocks-mode-blocksrs-and-blockscss)). It has to happen before GTK lays out any text. `app.run()` starts the main loop and only returns when the last window closes. Its `ExitCode` becomes the process exit code, because it is the last expression of `main` (a Rust function returns its last expression when it has no `;`).

### Shared state

Some things belong to the whole app, not one window: the settings, the stylesheet, the internal clipboard, and the list of open windows.

```rust
pub struct Shared {
    pub settings: RefCell<settings::Settings>,
    /// Internal clipboard fallback: (uris, cut?)
    pub clip: RefCell<Option<(Vec<String>, bool)>>,
    pub provider: gtk::CssProvider,
    pub windows: RefCell<Vec<Rc<window::Win>>>,
}
```

**`RefCell`**. Rust normally checks at compile time that nobody changes a value while someone else is reading it. GTK callbacks make that impossible to prove ahead of time, so values that callbacks change are wrapped in a `RefCell`, which does the same check **while the program runs**. `.borrow()` gives read access, `.borrow_mut()` gives write access, and asking for write access while a read is still active stops the program with a clear message instead of silently corrupting data. In Rusty the rule of thumb is: borrow, do one small thing, let the borrow end.

`Option<(Vec<String>, bool)>` reads as "either nothing, or a pair of a list of strings and a true/false": the copied URIs and whether they were *cut*.

```rust
thread_local! {
    pub static SHARED: Rc<Shared> = Rc::new(Shared {
        settings: RefCell::new(settings::Settings::load()),
        clip: RefCell::new(None),
        provider: gtk::CssProvider::new(),
        windows: RefCell::new(vec![]),
    });
}

pub fn shared() -> Rc<Shared> {
    SHARED.with(|s| s.clone())
}
```

`thread_local!` makes one `SHARED` per thread, created the first time it is used. Since everything that touches it runs on the main thread, that is effectively one global. `shared()` hands out a new `Rc` to it, so any code can write `shared().settings.borrow()`.

`Settings::load()` runs on first use, so the settings file is read once, when the first window asks for it.

### Opening a window

```rust
pub fn new_window(app: &gtk::Application, folder: Option<gio::File>, select: Option<String>) {
    let win = window::Win::new(app, folder, select);
    win.window.present();
    shared().windows.borrow_mut().push(win);
}
```

`present()` shows the window and brings it to the front. The `Rc<Win>` is pushed into `windows`, which is what keeps the window's Rust state alive. It is removed again when the window closes (see [§10](#closing-a-window)).

### Changing the look

```rust
/// Change the accent colour for every window, and remember it.
pub fn set_accent(accent: settings::Accent) {
    update_theme(|s| s.accent = accent);
}

/// Change light/dark/Aero mode for every window, and remember it.
pub fn set_mode(mode: settings::Mode) {
    update_theme(|s| s.mode = mode);
}

fn update_theme(change: impl FnOnce(&mut settings::Settings)) {
    let sh = shared();
    change(&mut sh.settings.borrow_mut());
    let s = sh.settings.borrow();
    style::apply(&sh.provider, &s.accent, s.mode);
    s.save();
}
```

`update_theme` takes a closure that changes the settings, then rebuilds the CSS and saves. `impl FnOnce(&mut Settings)` means "any closure that can be called once with mutable access to a `Settings`". Because there is a single stylesheet for the whole screen, reloading it restyles every open window at once.

### The app icon

```rust
const ICON_SVG: &[u8] = include_bytes!("../data/icons/rusty.svg");
```

`include_bytes!` copies the file into the program when it is compiled. `install_icon` writes it to `~/.cache/rusty/icons/hicolor/scalable/apps/rusty.svg` (only if it's missing or different) and adds that folder to GTK's icon search path, then sets `rusty` as the default icon for every window. That is why the window and taskbar icon work even for a build you run straight from `cargo run`. Menus, panel launchers and *Default Applications* find the icon through the copy `install.sh` puts in `~/.local/share/icons` (see [§20](#installing)).

---

## 6. `settings.rs`: your preferences on disk

Your preferences are saved as JSON in `~/.config/rusty/settings.json`:

```json example
{
  "accent": "#c62845",
  "mode": "aero",
  "view": "tiles",
  "show_hidden": false,
  "sort": "name",
  "sort_reverse": false,
  "window": [1100, 700],
  "system_titlebar": true
}
```

### Enums instead of strings

Each choice is an **enum**, a type whose value is one of a fixed list:

```rust
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    System,
    Light,
    Dark,
    Aero,
    Blocks,
}
```

* `#[derive(…)]` asks the compiler to write standard code for the type: `Serialize`/`Deserialize` (to and from JSON, from serde), `Clone`/`Copy` (cheap copies), `PartialEq`/`Eq` (`==` works), `Debug` (printable in error messages), `Default` (has a default value, the one marked `#[default]`).
* `#[serde(rename_all = "lowercase")]` stores `Mode::Aero` as `"aero"` in the file.

Using an enum instead of a string means a typo such as `Mode::Areo` is a compile error, and a `match` that forgets a mode is a compile error too:

```rust
    pub fn label(self) -> &'static str {
        match self {
            Mode::System => "XFCE theme",
            Mode::Light => "Light",
            Mode::Dark => "Dark",
            Mode::Aero => "Aero",
            Mode::Blocks => "Blocks",
        }
    }
```

`&'static str` is "a piece of text that lives for the whole program", which every quoted string written in the code does.

```rust
    /// Whether this mode asks GTK for a dark variant (None: leave the theme's choice).
    pub fn prefer_dark(self) -> Option<bool> {
        match self {
            Mode::System => None,
            Mode::Dark | Mode::Blocks => Some(true),
            Mode::Light | Mode::Aero => Some(false),
        }
    }
```

`System` returns `None`, meaning "don't override whatever your GTK theme prefers". `|` in a `match` arm means "either of these".

`SortKey` works the same way and adds a stable id used in menu actions:

```rust
    pub fn from_id(id: &str) -> Self {
        Self::ALL.into_iter().find(|k| k.id() == id).unwrap_or_default()
    }
```

"Go through every sort key, find the one whose id matches; if none does, use the default (`Name`)."

### The accent colour, validated on the way in

```rust
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, Default)]
#[serde(from = "String", into = "String")]
pub enum Accent {
    #[default]
    Theme,
    Hex(String),
}
```

`Accent::Theme` means "use the XFCE theme's selection colour"; `Accent::Hex("#c62845")` is a fixed colour. `#[serde(from = "String", into = "String")]` tells serde to store it as a plain string and to convert through these functions:

```rust
impl From<String> for Accent {
    fn from(s: String) -> Self {
        let valid = s.len() <= 9 && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit());
        if valid { Accent::Hex(s.to_lowercase()) } else { Accent::Theme }
    }
}
```

The accent ends up pasted into the CSS (see [§16](#16-stylers-the-css-and-blocksrs-the-look)), so anything that isn't a `#` followed by up to 8 hex digits is thrown away and replaced by `Theme`. A hand-edited settings file containing `"red; } * { color: x"` can't inject CSS. There's a test for exactly that.

### The settings struct

```rust
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Settings {
    pub accent: Accent,
    pub mode: Mode,
    pub view: View,
    pub show_hidden: bool,
    pub sort: SortKey,
    pub sort_reverse: bool,
    pub window: (i32, i32),
    /// Use the window manager's (xfwm4) title bar instead of a GTK header bar.
    pub system_titlebar: bool,
}
```

`#[serde(default)]` is what makes the file **forgiving**: any field missing from the file takes its value from `Settings::default()`. A settings file written by an older Rusty, before `system_titlebar` existed, still loads, and a new field never breaks your old settings.

### Loading and saving

```rust
    pub fn load() -> Self {
        fs::read_to_string(config_file())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }
```

Read it as a chain: read the file to a string; `.ok()` turns "error" into "nothing"; if there was something, parse it as JSON, again turning a parse error into nothing; if there's still nothing, use the defaults. A missing or broken settings file therefore just means default settings, never a crash.

```rust
    pub fn save(&self) {
        let path = config_file();
        if let Some(dir) = path.parent() {
            let _ = fs::create_dir_all(dir);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let tmp = path.with_extension("json.tmp");
            if fs::write(&tmp, json).is_ok() {
                let _ = fs::rename(tmp, path);
            }
        }
    }
```

Saving writes `settings.json.tmp` first and then **renames** it over `settings.json`. A rename is atomic on Linux: at every moment the file is either the complete old version or the complete new one. If the power goes out mid-write, you lose the last change, not the whole file.

`let _ = …` means "I know this can fail and I'm deliberately ignoring the result". Rust warns if you silently drop a `Result`, so this makes the choice visible.

---

## 7. `fileops.rs`: the file model and file operations

This file holds no widgets at all. Everything in it is plain data or runs on worker threads, which is why its functions take and return URIs (`String`) rather than GTK objects.

### `FileItem`: one row of a folder

```rust
/// One entry of a folder listing. Plain data so it can be built off-thread.
#[derive(Clone, Debug)]
pub struct FileItem {
    pub uri: String,
    pub name: String,
    pub display: String,
    pub is_dir: bool,
    pub target_uri: Option<String>,
    pub size: u64,
    pub mtime: u64,
    pub hidden: bool,
    pub ctype: String,
    pub kind: Kind,
    pub icon: Option<String>,
    pub thumb_path: Option<PathBuf>,
    pub local_path: Option<PathBuf>,
    pub orig_path: Option<PathBuf>,
    pub type_desc: String,
}
```

| Field | Meaning | Example |
| --- | --- | --- |
| `uri` | where it is | `file:///home/ben/Photos/cat.jpg` |
| `name` | the real name on disk | `cat.jpg` |
| `display` | the name to show (can differ, e.g. in the Trash or on network shares) | `cat.jpg` |
| `is_dir` | folder or not | `false` |
| `target_uri` | for "mountable" entries (network places), where they really lead | `smb://nas/photos/` |
| `size`, `mtime` | bytes, and last-modified time in seconds since 1970 | `48213`, `1733616000` |
| `hidden` | dotfile, backup file (`notes.txt~`) or marked hidden | `false` |
| `ctype` | the content type GIO detected | `image/jpeg` |
| `kind` | Rusty's own category, which picks the tile colour | `Kind::Image` |
| `icon` | the theme icon, saved as text so it can cross threads | `". GThemedIcon image-x-generic-symbolic …"` |
| `thumb_path` | a ready-made thumbnail from XFCE's thumbnailer (tumbler), if any | `~/.cache/thumbnails/normal/3f…png` |
| `local_path` | the path on disk, if it is a local file | `/home/ben/Photos/cat.jpg` |
| `orig_path` | for items in the Trash: where they came from | `/home/ben/Photos/cat.jpg` |
| `type_desc` | a human description | `JPEG image` |

`Option<String>` is how Rust says "maybe a string": it is either `Some("…")` or `None`. There is no `null` in Rust, so a value that might be missing has to say so in its type, and code must handle both cases before using it.

Why not keep the `gio::FileInfo` that GIO gives us? Because the folder is listed on a worker thread and GIO objects can't be passed between threads. `FileItem` is plain Rust data, so the compiler is happy to move a whole `Vec<FileItem>` from the worker back to the main thread. The icon is stored as a string and turned back into a `gio::Icon` on the main thread:

```rust
    pub fn gicon(&self) -> Option<gio::Icon> {
        self.icon.as_deref().and_then(|s| gio::Icon::for_string(s).ok())
    }
```

### Listing a folder

```rust
pub const ATTRS: &str = "standard::name,standard::display-name,standard::type,standard::size,\
```

GIO only fetches the **attributes** you ask for, and asking for fewer is faster. `ATTRS` lists exactly the ones `FileItem` needs (it continues over a few lines; a `\` at the end of a line inside a string joins it to the next line).

```rust
pub fn list_dir(uri: &str) -> (Vec<FileItem>, Option<glib::Error>, Option<u64>) {
    let folder = gio::File::for_uri(uri);
    let mut items = vec![];
    let mut err = None;
    match folder.enumerate_children(ATTRS, gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE) {
        Ok(en) => {
            loop {
                match en.next_file(gio::Cancellable::NONE) {
                    Ok(Some(info)) => items.push(FileItem::from_info(&en.child(&info), &info)),
                    Ok(None) => break,
                    Err(_) => continue,
                }
            }
            let _ = en.close(gio::Cancellable::NONE);
        }
        Err(e) => err = Some(e),
    }
```

`list_dir` returns three things at once (a **tuple**): the items, the error if the folder couldn't be opened, and the free space on that drive. `match` on a `Result` handles both outcomes: `Ok(en)` gives the enumerator, `Err(e)` the error. Inside the loop, `next_file` returns `Ok(Some(info))` for each entry, `Ok(None)` at the end, and `Err` for one unreadable entry, which is skipped rather than failing the whole folder.

`let mut` marks a variable that will change. Variables are fixed by default in Rust, so `mut` tells the reader "watch this one".

### Kinds and tile colours

```rust
pub fn kind_for(ctype: &str, is_dir: bool) -> Kind {
    if is_dir {
        return Kind::Folder;
    }
    let mime = gio::content_type_get_mime_type(ctype)
        .map(|s| s.to_string())
        .unwrap_or_else(|| ctype.to_string());
    let m = mime.as_str();
    if m.starts_with("image/") { Kind::Image }
    else if m.starts_with("video/") { Kind::Video }
    else if m.starts_with("audio/") { Kind::Audio }
    else if m == "application/pdf" { Kind::Pdf }
    else if DOC.contains(&m) { Kind::Document }
    else if SHEET.contains(&m) { Kind::Spreadsheet }
    else if PRES.contains(&m) { Kind::Presentation }
    else if ARCHIVE.iter().any(|h| m.contains(h)) { Kind::Archive }
    else if CODE.iter().any(|h| m.contains(h)) { Kind::Code }
    else if m.starts_with("text/") { Kind::Text }
    else if EXEC.contains(&m) { Kind::Executable }
    else { Kind::Other }
}
```

The order matters: `text/csv` is a spreadsheet, not plain text, because the spreadsheet check comes first. `DOC`, `SHEET`, `ARCHIVE` and so on are short lists defined just above. In Rust an `if … else` is an expression that produces a value, so the whole chain *is* the return value.

Each `Kind` has a CSS class:

```rust
            Kind::Folder => "kind-folder",
```

and the stylesheet gives each class a colour (`.tile.kind-folder { background-color: @rusty_accent; }`). Folders use your accent colour; the other kinds have fixed colours chosen so white text stays readable on them.

### Friendly sizes and dates

```rust
pub fn human_size(n: u64) -> String {
    if n < 1000 {
        return if n == 1 { "1 byte".into() } else { format!("{n} bytes") };
    }
    let mut v = n as f64;
    for unit in ["KB", "MB", "GB", "TB"] {
        v /= 1000.0;
        if v < 1000.0 || unit == "TB" {
            return format!("{v:.1} {unit}");
        }
    }
    String::new()
}
```

Sizes use powers of 1000 (like XFCE and most disk makers), so 48,213 bytes shows as `48.2 KB`. `format!("{v:.1} {unit}")` builds a string, putting `v` with one decimal place where `{v:.1}` is. `n as f64` converts the whole number to a decimal one.

`human_time` turns a timestamp into "Today 14:02", "Yesterday 09:30", "Monday 18:12", "03 Dec 11:00" or "03 Dec 2025", depending on how long ago it was.

### Names: `split_ext`, `unique_child`

```rust
/// Split "photo.jpg" into ("photo", ".jpg"), keeping ".tar.gz"-style double
/// extensions together. Dotfiles and names without a dot have no extension.
pub fn split_ext(name: &str) -> (&str, &str) {
    let Some(i) = name.rfind('.').filter(|&i| i > 0) else {
        return (name, "");
    };
    let stem = &name[..i];
    match stem.strip_suffix(".tar") {
        Some(s) if !s.is_empty() => (s, &name[s.len()..]),
        _ => (stem, &name[i..]),
    }
}
```

This one small function is used in four places: the Rename dialog (it pre-selects `photo` so typing replaces the name but keeps `.jpg`), naming copies, naming archives, and naming extracted folders. `rfind('.')` finds the *last* dot; `.filter(|&i| i > 0)` ignores a dot at the very start, so `.bashrc` has no extension. `&name[..i]` is a **slice**: a view of part of the string without copying it.

The return type `(&str, &str)` is two slices of the input, which is why the function doesn't allocate anything.

```rust
/// A child of `folder` named like `name` that doesn't exist yet.
pub fn unique_child(folder: &gio::File, name: &str, copy_suffix: bool) -> gio::File {
    let cand = folder.child(name);
    if !cand.query_exists(gio::Cancellable::NONE) {
        return cand;
    }
    let (stem, ext) = split_ext(name);
    let mut i = 1;
    loop {
        let label = match (copy_suffix, i) {
            (true, 1) => " (copy)".to_string(),
            (true, n) => format!(" (copy {n})"),
            (false, n) => format!(" ({})", n + 1),
        };
```

`unique_child` never overwrites anything. Pasting `report.pdf` into its own folder gives `report (copy).pdf`, then `report (copy 2).pdf`; pasting into a folder that already has one gives `report (2).pdf`. The `match` on a pair `(copy_suffix, i)` picks the wording: matching on a tuple lets one `match` look at two values at once.

### Copy, move, trash, delete, restore

```rust
pub fn copy_tree(src: &gio::File, dst: &gio::File) -> Result<(), glib::Error> {
    if is_dir(src) {
        dst.make_directory(gio::Cancellable::NONE)?;
        for c in children(src)? {
            let name = c.basename().unwrap_or_default();
            copy_tree(&c, &dst.child(name))?;
        }
        Ok(())
    } else {
        src.copy(
            dst,
            gio::FileCopyFlags::NOFOLLOW_SYMLINKS | gio::FileCopyFlags::ALL_METADATA,
            gio::Cancellable::NONE,
            None,
        )
    }
}
```

`gio::File::copy` copies one file, so folders are copied **recursively**: make the folder, then copy each child (which may itself be a folder). `Result<(), glib::Error>` means "either success with nothing to report, or an error". The `?` after a call means "if this failed, stop and return the error to whoever called me". It replaces the try/catch of other languages and makes every place that can fail visible in the code.

`NOFOLLOW_SYMLINKS` copies a symbolic link as a link, rather than copying whatever it points to (which could be your whole home folder). `ALL_METADATA` keeps modification times and permissions.

```rust
fn move_tree(src: &gio::File, dst: &gio::File) -> Result<(), glib::Error> {
    match src.move_(
        dst,
        gio::FileCopyFlags::NOFOLLOW_SYMLINKS | gio::FileCopyFlags::ALL_METADATA,
        gio::Cancellable::NONE,
        None,
    ) {
        Ok(()) => Ok(()),
        Err(e) if e.matches(gio::IOErrorEnum::WouldRecurse) || e.matches(gio::IOErrorEnum::NotSupported) => {
            // Folder across filesystems: copy, then remove the original.
            copy_tree(src, dst)?;
            delete_tree(src)
        }
        Err(e) => Err(e),
    }
}
```

Moving within one drive is a cheap rename. Moving a *folder* to another drive (to a USB stick, say) can't be a rename, and GIO says so with `WouldRecurse`. Rusty then copies the whole folder and deletes the original only after the copy succeeded. `Err(e) if …` is a **match guard**: this arm only applies when the extra condition is true.

(The function is named `move_` with an underscore because `move` is a Rust keyword.)

`paste` ties it together for a list of sources:

```rust
/// Copy or move `sources` (URIs) into `dest` (URI). Returns error messages.
pub fn paste(sources: Vec<String>, dest: String, mv: bool) -> Vec<String> {
    let dest = gio::File::for_uri(&dest);
    let mut errors = vec![];
    for uri in sources {
        let src = gio::File::for_uri(&uri);
        let name = base(&src);
        let same_dir = src.parent().is_some_and(|p| p.equal(&dest));
        if mv && same_dir {
            continue;
        }
        if src.equal(&dest) || dest.has_prefix(&src) {
            errors.push(format!("Can't put “{name}” inside itself"));
            continue;
        }
```

Three guards come before any file is touched:

* Moving a file into the folder it's already in does nothing.
* Pasting a folder into itself, or into one of its own sub-folders (`dest.has_prefix(&src)`), would copy forever, so it's refused with a message.
* One failing file doesn't stop the rest. Each failure becomes a message such as `"photo.jpg: Permission denied"`, and the window shows the first one (plus "+3 more" if there were others).

Every operation in this file returns `Vec<String>` of error messages, empty on success. That one convention is what lets the window run any of them with the same `run_op` helper (see [§10](#background-work-run_op)).

`trash` asks GIO to move each item to the Trash (`~/.local/share/Trash`, the standard freedesktop.org Trash that Thunar uses too). `restore` moves Trash items back to `orig_path`, re-creating the parent folder if it was deleted and picking a new name if something now occupies the old one. `empty_trash` lists `trash:///` and deletes everything in it.

### Natural sorting

```rust
/// Natural sort key: "file2" < "file10".
pub fn natural_key(s: &str) -> Vec<(u8, u128, String)> {
```

Sorting names as plain text puts `file10` before `file2`, because `1` comes before `2`. `natural_key` splits a name into runs of digits and runs of other characters, turning `"file10"` into `[(1, 0, "file"), (0, 10, "")]`. Numbers compare as numbers, so `file2` < `file10`, and it lowercases first so `File1` sorts next to `file1`. Rust compares tuples and lists element by element, so the key can be handed straight to the standard sort.

---

## 8. `archive.rs`: compress and extract

Rusty builds and opens archives itself, in Rust, so it works even if no archive tool is installed.

### Formats

```rust
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Format {
    Zip,
    TarGz,
}
```

```rust
    /// Stable id used as the menu action target.
    pub fn id(self) -> &'static str {
        match self {
            Format::Zip => "zip",
            Format::TarGz => "tar.gz",
        }
    }
```

The Compress submenu is built from `Format::ALL`, and each item points at `win.compress::zip` or `win.compress::tar.gz`. Adding a format means adding one enum value and filling in its `match` arms; the compiler points at every arm that's missing.

### Naming the archive

```rust
/// Archive name for a selection: "Photos.zip" for one item, "Archive.zip" for several.
pub fn suggested_name(paths: &[PathBuf], fmt: Format) -> String {
    let stem = match paths {
        [one] => {
```

`match paths { [one] => …, _ => … }` is a **slice pattern**: the first arm matches only a list with exactly one element and names it `one`. One folder `Photos` becomes `Photos.zip`; one file `report.pdf` becomes `report.zip`; several items become `Archive.zip`. If that name is taken, `unique_child` turns it into `Archive (2).zip`.

### Writing a `.tar.gz`

```rust
fn compress_tar_gz(sources: &[PathBuf], dest: &Path) -> io::Result<()> {
    let file = File::create(dest)?;
    let mut tar = tar::Builder::new(GzEncoder::new(BufWriter::new(file), Compression::default()));
    tar.follow_symlinks(false);
```

The layers read inside out: a file on disk, wrapped in a `BufWriter` (collects small writes into big ones), wrapped in a `GzEncoder` (compresses whatever is written into it), wrapped in a `tar::Builder` (lays files out in tar format). Writing a file into the outer layer flows through all of them.

### Writing a `.zip`

Zip entries are added one by one, recursing into folders:

```rust
    if meta.file_type().is_symlink() {
        let target = fs::read_link(path)?;
        zip.add_symlink(name, target.to_string_lossy(), opts)?;
    } else if meta.is_dir() {
        zip.add_directory(format!("{name}/"), opts)?;
```

Symbolic links are stored as links (so zipping a folder that links to `/` doesn't try to zip your whole disk), file permissions are kept (so a script stays executable), and `large_file` is switched on for files over 4 GB, which the original zip format can't describe. One more guard:

```rust
    if path == archive {
        return Ok(()); // never put the archive inside itself
    }
```

Zipping the current folder writes the new `.zip` *into* that folder, and without this check the archive would try to include itself while it's being written.

### Extracting

```rust
const EXTRACTABLE: &[(&str, ArchiveKind)] = &[
    (".tar.gz", ArchiveKind::TarGz),
    (".tgz", ArchiveKind::TarGz),
    (".tar", ArchiveKind::Tar),
    (".zip", ArchiveKind::Zip),
];
```

One table decides what can be extracted. It is used both to decide whether to show **Extract Here** in the menu and to pick the reader. `.tar.gz` is listed before `.tar` so the longer, more specific ending wins.

```rust
/// Extract `archive` into the new folder `dest` (created here).
/// Entries that would escape `dest` (absolute paths, "..") are refused by
/// both the zip and tar readers.
pub fn extract(archive: &Path, dest: &Path) -> io::Result<()> {
```

Two safety properties:

* **Always into a new folder.** `Photos.zip` extracts into a new `Photos` folder (or `Photos (2)`), never spilling files into the current folder and never overwriting anything.
* **No escaping.** A malicious archive can contain an entry named `../../.bashrc`. Both the `zip` and `tar` crates refuse entries whose path would land outside the destination folder. If anything fails, the half-extracted folder is removed, so you never get a confusing partial result.

---

## 9. `integration.rs`: bookmarks, default file manager, terminal

### Bookmarks shared with Thunar

```rust
fn bookmarks_file() -> PathBuf {
    glib::user_config_dir().join("gtk-3.0").join("bookmarks")
}
```

GTK apps and Thunar keep "pinned" folders in `~/.config/gtk-3.0/bookmarks`, one per line: a URI, optionally followed by a space and a label.

```
file:///home/ben/Projects
file:///home/ben/Music Tunes
smb://nas/photos
```

Rusty reads and writes the same file, so folders you pin in Rusty also appear in Thunar and in GTK's file chooser (the Open/Save dialogs of other apps), and the other way round.

### Becoming the default file manager

There are two separate "defaults" on an XFCE desktop, and Rusty sets both:

1. **xdg-mime**: which app opens the content type `inode/directory` (a folder). Other apps, `xdg-open ~/Music`, and most "Open folder" links use this.
2. **XFCE's preferred applications**: *Settings › Default Applications › Utilities › File Manager*. The panel, the Whisker menu, `exo-open --launch FileManager` and XFCE's own dialogs use this. It's stored as a line `FileManager=…` in `~/.config/xfce4/helpers.rc`, naming a "helper" file.

```rust
pub fn make_default() -> Vec<String> {
    let mut problems = vec![];
    match app_by_id(DESKTOP_ID) {
        None => problems.push(format!("{DESKTOP_ID} is not installed; run install.sh first")),
        Some(info) => {
            for mime in FOLDER_TYPES {
                if let Err(e) = info.set_as_default_for_type(mime) {
                    problems.push(format!("{mime}: {}", e.message()));
                }
            }
        }
    }
    if let Err(e) = set_helpers_rc(HELPER_NAME) {
        problems.push(e);
    }
    problems
}
```

`app_by_id("rusty.desktop")` finds Rusty's installed menu entry, and `set_as_default_for_type` writes the xdg-mime association (into `~/.config/mimeapps.list`). `set_helpers_rc` rewrites `helpers.rc`, keeping every other line and replacing just the `FileManager=` one.

`make_default` is called from three places: the **Make Rusty my default file manager** button, `rusty --set-default`, and therefore `./install.sh --set-default`. There is exactly one copy of this logic.

`unset_default` is its mirror, used by `./install.sh --uninstall`. It only changes things **if Rusty is currently the default**, and then hands folders back to Thunar. If you've since picked a different file manager, uninstalling Rusty leaves your choice alone.

### Opening a terminal

```rust
    if glib::find_program_in_path("exo-open").is_some() {
        cmds.push(vec!["exo-open".into(), "--working-directory".into(), d.clone(), "--launch".into(), "TerminalEmulator".into()]);
    }
```

**Open Terminal Here** first asks XFCE (`exo-open --launch TerminalEmulator`) to start *your* preferred terminal, then falls back to `xfce4-terminal`, `x-terminal-emulator`, `gnome-terminal`, `konsole` and `xterm`, whichever exists.

```rust
            // Reap the child so it doesn't linger as a zombie.
            std::thread::spawn(move || child.wait());
```

On Linux, a finished child process stays in the process table as a "zombie" until its parent collects its exit status. A tiny thread waits for the terminal to exit and collects it, so long Rusty sessions don't pile up zombies.

---

## 10. `window/mod.rs`: one window

One window's code is spread over a few files in `src/window/`, each an `impl Win` block: `mod.rs` holds the struct and its constructor, `layout.rs` builds the widgets, `signals.rs` hooks them up, `navigation.rs` moves between folders, `listing.rs` loads and sorts them and `banner.rs` shows messages. The snippets below are from those files.

### The `Win` struct

Each window's state lives in one struct. A shortened view:

```rust
pub struct Win {
    pub window: gtk::ApplicationWindow,
    app: gtk::Application,
    cur: RefCell<gio::File>,
    heading: gtk::Label,
    crumbs: gtk::Box,
    crumb_stack: gtk::Stack,
    loc_entry: gtk::Entry,
    search_revealer: gtk::Revealer,
    search: gtk::SearchEntry,
```

It continues with the models (`store`, `filter`, `selection`), the two views (`grid`, `details`), the status bar labels, the pane, and:

```rust
    /// Typed per-cell data for the tile and list factories (see views.rs).
    cells: views::Cells,
    st: RefCell<State>,
}
```

`cur` is the folder being shown. `st` collects the state that changes during use:

```rust
#[derive(Default)]
struct State {
    back: Vec<gio::File>,
    fwd: Vec<gio::File>,
    /// Bumped on every load so late results from an older load are ignored.
    generation: u64,
    monitor: Option<gio::FileMonitor>,
    reload_src: Option<glib::SourceId>,
    thumbs: HashMap<String, Option<gdk::Texture>>,
    pane_buttons: Vec<(gtk::Button, Option<gio::File>)>,
}
```

| Field | What it's for |
| --- | --- |
| `back`, `fwd` | the Back and Forward history, as two stacks |
| `generation` | a counter that makes stale folder listings harmless (see below) |
| `monitor` | watches the folder so the view updates when files change |
| `reload_src` | the pending "reload in 250 ms" timer |
| `thumbs` | thumbnails already made for this folder, by URI |
| `pane_buttons` | each pane row and its folder, so the current one can be highlighted |

### Building a window

```rust
    pub fn new(app: &gtk::Application, folder: Option<gio::File>, select: Option<String>) -> Rc<Self> {
```

`Win::new` creates the `gtk::ApplicationWindow`, then:

```rust
        let win = Rc::new_cyclic(|weak: &Weak<Win>| Self::build(app, window, weak, folder.clone()));
        win.init_actions();
        win.install_view_shortcuts();
        win.connect_signals();
        win.apply_view(view);
        win.build_pane();
        win.navigate(folder, false, select.map(Select::one).unwrap_or_else(Select::none));
        win
    }
```

`Rc::new_cyclic` solves a chicken-and-egg problem. The list factories need a `Weak<Win>` to call back into the window, but the window doesn't exist until `build` has made those factories. `new_cyclic` hands `build` a `Weak` to the `Rc` that is *about to* be created; it can be stored straight away and starts working as soon as `build` returns.

`build` (in `layout.rs`) makes the widgets top to bottom: the header bar (Back, Forward, Up, Search, Tiles/Details, Personalize, ☰; built by `header_bar`), then a horizontal box with the pane on the left and the main area on the right (heading, breadcrumbs, search bar, the views from `file_views`, then the banner and status bar from `status_area`).

```rust
        if shared().settings.borrow().system_titlebar {
            // Let xfwm4 draw the frame so it matches the XFCE window theme;
            // the bar becomes a plain toolbar inside the window.
            hb.set_show_title_buttons(false);
            root.append(&hb);
        } else {
            window.set_titlebar(Some(&hb));
        }
```

By default the window keeps XFCE's own title bar (drawn by the window manager, xfwm4, in your window theme), and the header bar becomes a toolbar inside the window. With **Use XFCE window title bar** switched off in Personalize, the header bar *is* the title bar, GNOME-style.

### The models

```rust
        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
```

A `gio::ListStore` can only hold GObjects. `glib::BoxedAnyObject` is a small GObject that carries any Rust value inside it, here a `FileItem`. Getting it back out:

```rust
fn item_of(obj: &glib::Object) -> Option<FileItem> {
    obj.downcast_ref::<glib::BoxedAnyObject>()
        .map(|b| b.borrow::<FileItem>().clone())
}
```

The filter decides what's visible:

```rust
            gtk::CustomFilter::new(move |obj| {
                let Some(it) = obj.downcast_ref::<glib::BoxedAnyObject>() else { return false };
                let it = it.borrow::<FileItem>();
                if it.hidden && !shared().settings.borrow().show_hidden {
                    return false;
                }
                let Some(s) = weak.upgrade() else { return true };
                let q = s.search.text().trim().to_lowercase();
                q.is_empty() || it.display.to_lowercase().contains(&q)
            })
```

Hidden files are dropped unless **Show Hidden Files** is on; then, if you've typed in the search box, only names containing that text (ignoring case) stay. The last line has no `return` and no `;`, so its value is what the closure returns.

```rust
        let filtered = gtk::FilterListModel::new(Some(store.clone()), Some(filter.clone()));
        let selection = gtk::MultiSelection::new(Some(filtered));
```

Then the tile grid and the details list are both created on `selection`:

```rust
        let grid = gtk::GridView::builder()
            .model(&selection)
            .factory(&views::tile_factory(weak))
            .max_columns(40)
            .enable_rubberband(true)
            .build();
```

`enable_rubberband` lets you drag a box with the mouse to select several tiles. The two views sit in a `gtk::Stack` (a widget that shows one child at a time), with a third page for "This folder is empty".

The search entry gets one nice touch:

```rust
        search.set_key_capture_widget(Some(&window));
```

Typing anywhere in the window goes into the search box, so you can just start typing a name to filter the folder, the way Thunar does.

### Navigating

```rust
    pub fn navigate(self: &Rc<Self>, folder: gio::File, record: bool, select: Select) {
        let prev = self.cur.replace(folder.clone());
        {
            let mut st = self.st.borrow_mut();
            if record && !folder.equal(&prev) {
                st.back.push(prev);
                st.fwd.clear();
            }
            st.thumbs.clear();
        }
        self.search.set_text("");
        self.btn_search.set_active(false);
        self.crumb_stack.set_visible_child_name("crumbs");
        self.load(select);
        self.update_crumbs();
        self.update_nav_actions();
        self.mark_pane();
        self.watch(&folder);
    }
```

Every way of changing folder (double-click, pane, breadcrumb, Back, Up, typed location) ends here. `record` says whether to add to the Back history: Back and Forward themselves pass `false`. Going somewhere new clears the Forward stack, exactly like a web browser.

`self: &Rc<Self>` in the signature means "this method must be called on an `Rc<Win>`". Methods that need to hand a `Weak` to a callback take `self` this way, so they can call `self.weak()`.

`Select` says what to select once the folder has loaded:

```rust
/// Which items to select once a folder (re)loads.
pub enum Select {
    /// Keep whatever is selected now (by name).
    Keep,
    /// Select exactly these names (empty: nothing).
    Names(HashSet<String>),
}
```

Going **Up** from `~/Photos/2024` selects `2024` in `~/Photos`, so the keyboard focus lands where you came from:

```rust
    fn go_up(self: &Rc<Self>) {
        let cur = self.cur();
        if let Some(parent) = cur.parent() {
            let select = file_name(&cur).map(Select::one).unwrap_or_else(Select::none);
            self.navigate(parent, true, select);
        }
    }
```

Back and Forward share one function:

```rust
    /// Move one step through history: pop from one stack, push the current folder on the other.
    fn step(self: &Rc<Self>, forward: bool) {
        let target = {
            let mut st = self.st.borrow_mut();
            let st = &mut *st;
            let (from, to) = if forward { (&mut st.fwd, &mut st.back) } else { (&mut st.back, &mut st.fwd) };
            let t = from.pop();
            if t.is_some() {
                to.push(self.cur());
            }
            t
        };
        if let Some(t) = target {
            self.navigate(t, false, Select::none());
        }
    }
```

The block `let target = { … };` computes the folder to go to and ends the `borrow_mut` *before* `navigate` runs, because `navigate` borrows `st` again. Borrowing twice at once would stop the program (see `RefCell` in [§5](#shared-state)).

The extra mouse buttons on the side of many mice work too: button 8 is Back and 9 is Forward.

### Breadcrumbs

`update_crumbs` sets the big heading and the window title, then rebuilds the row of buttons under the heading:

```rust
        let mut f = Some(cur);
        while let Some(x) = f {
            let stop = x.equal(&home);
            chain.push(x.clone());
            if stop {
                break;
            }
            f = x.parent();
        }
        chain.reverse();
```

Walk up from the current folder to its parents, stopping at your home folder, then reverse the list. In `/home/ben/Photos/2024` you get **Home › Photos › 2024**, not **/ › home › ben › Photos › 2024**. Outside your home folder it goes all the way to **File System**. The pencil button at the end (or Ctrl+L) swaps the breadcrumbs for a text box where you can type `~/Music`, `/etc` or `smb://nas/share`.

### Loading a folder, and the generation counter

```rust
    fn load(self: &Rc<Self>, select: Select) {
        let want = match select {
            Select::Keep => self.selected_names(),
            Select::Names(n) => n,
        };
        let generation = {
            let mut st = self.st.borrow_mut();
            st.generation += 1;
            st.generation
        };
        let folder = self.cur();
        self.free.set_text("");
        let uri = folder.uri().to_string();
        let w = self.weak();
        glib::spawn_future_local(async move {
            let res = gio::spawn_blocking(move || fileops::list_dir(&uri)).await;
            let Some(s) = w.upgrade() else { return };
            if s.st.borrow().generation != generation {
                return;
            }
            let Ok((items, err, free)) = res else { return };
            s.load_done(folder, items, err, free, want);
        });
    }
```

This is the background-work pattern from [§3](#the-main-loop-threads-and-async) in practice:

1. Note what should be selected afterwards.
2. Bump `generation`, and remember the new number.
3. Send only the folder's URI (a `String`) to a worker thread, which runs `list_dir`.
4. When the result comes back on the main thread, check the window still exists **and** that `generation` hasn't changed.

Step 4 is what makes fast clicking safe. Say you click a slow network share, then immediately click Home. Both listings are running. Home finishes first and is shown. Then the slow share finishes. Without the counter, its files would replace Home's. With it, its generation number is out of date and the result is quietly dropped.

`load_done` shows an error banner if the folder couldn't be read. A network place that isn't connected yet (`NotMounted`) gets mounted, asking for a password if needed, and then loaded. Without gvfs, opening `trash://` gives a hint to install it.

### Putting items on screen

```rust
    /// Sort `items`, show them, and select the ones named in `select`.
    /// Returns whether anything was selected.
    fn set_items(&self, mut items: Vec<FileItem>, select: &HashSet<String>) -> bool {
        sort_items(&mut items);
        let objs: Vec<glib::BoxedAnyObject> = items.into_iter().map(glib::BoxedAnyObject::new).collect();
        self.store.splice(0, self.store.n_items(), &objs);
```

`splice` replaces everything in the store in one go, which is much faster than removing and adding items one at a time (each change would make the views update). Then each item whose name is in `select` is selected.

`sort_items` puts folders first, then files, each group sorted by the current sort key, using `natural_key` for names. Sorting by size or date also falls back to the name, so files of equal size keep a stable, sensible order.

### Watching for changes

```rust
        let Ok(m) = folder.monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE) else {
            return;
        };
```

A **file monitor** tells Rusty when anything in the folder changes, whether the change came from Rusty, Thunar, a terminal or a download finishing. Each change restarts a 250 ms timer, and only when it fires does the folder reload, keeping the current selection. Copying 1,000 files therefore triggers one reload at the end, not 1,000.

### Background work: `run_op`

```rust
    /// Run blocking file work off the UI thread, then report and reload.
    fn run_op(self: &Rc<Self>, work: impl FnOnce() -> Vec<String> + Send + 'static, done_msg: String, select: Select) {
```

Every file operation (paste, trash, delete, restore, compress, extract, empty trash) goes through `run_op`. The `work` closure must be `Send` (safe to run on another thread) and `'static` (holding no references to things that might disappear), and the compiler checks both. `run_op` runs it on a worker thread, then shows either the first error (with "+N more") or `done_msg` in the banner, then reloads the folder selecting `select`.

For example, Move to Trash is:

```rust
        self.run_op(move || fileops::trash(uris), msg, Select::none());
```

### The banner

`show_banner` slides a coloured strip up from the bottom with a message, accent-coloured for information and red for errors, and hides it after 2.5 or 5 seconds:

```rust
        // Only the newest banner's timer may hide it.
        let shown = self.banner_gen.get() + 1;
        self.banner_gen.set(shown);
```

Each banner gets a number. When its timer fires, it only hides the banner if no newer banner has appeared in the meantime. Without this, "Copied 3 items" could be hidden half a second after it appeared by the timer of an older message.

### Closing a window

```rust
        self.window.connect_close_request(glib::clone!(#[strong] w, move |win| {
```

When a window closes, Rusty saves its size (unless it was maximised), stops watching the folder, and removes the `Rc<Win>` from the shared list of windows. That last step lets the `Win` be freed. When the last window closes, `app.run()` returns and Rusty exits.

---

## 11. `window/views.rs`: tiles and the details list

### One tile

```rust
fn tile_widget(li: &gtk::ListItem, weak: &Weak<Win>) -> (gtk::Widget, Parts) {
    let ov = gtk::Overlay::new();
    ov.add_css_class("tile");
```

A tile is a `gtk::Overlay`, a widget that stacks children on top of each other. A 132×132 box underneath sets the size, and on top of it sit:

* a `gtk::Picture` for the thumbnail (hidden until there is one),
* a 46-pixel icon in the middle,
* the size in the top-right corner (`tile-meta`),
* the name at the bottom, up to two lines, cut off with "…" (`tile-name`).

The colour comes entirely from CSS: the tile gets the class for its kind (`kind-folder`, `kind-image` …).

### Remembering each cell's parts

When a tile is recycled for a different file, the `bind` step needs to find that tile's label, icon and picture again. Rusty keeps them in a small typed registry on the window:

```rust
/// Typed data for every cell widget the factories create, keyed by the cell's
/// root widget. Entries are added in `setup` and removed in `teardown`.
#[derive(Default)]
pub(super) struct Cells(RefCell<HashMap<gtk::Widget, CellInfo>>);
```

```rust
#[derive(Clone)]
enum Parts {
    Tile(TileParts),
    Name(NameParts),
    Text,
}
```

`setup` adds an entry, `teardown` removes it, and `bind` looks it up:

```rust
    fn tile_bind(self: &Rc<Self>, li: &gtk::ListItem) {
        let Some(ov) = li.child() else { return };
        let Some(it) = li.item().as_ref().and_then(item_of) else { return };
        let Some(Parts::Tile(p)) = self.cells.parts(&ov) else { return };
```

`let Some(Parts::Tile(p)) = … else { return };` is a pattern with two layers: "if there is an entry, and it is a tile's parts, call them `p`; otherwise stop". This is safer than storing untyped data on the widget: the compiler knows `p` is a `TileParts`, and nothing has to be cast.

The registry also lets right-click and drag-and-drop find *which* file is under the mouse. `list_item_at(x, y)` asks GTK for the widget at that point, then walks up its parents until it finds one in `cells`.

### Thumbnails

```rust
    /// Load a thumbnail (XFCE's tumbler cache, or the image itself) off-thread.
    fn request_thumb(self: &Rc<Self>, tile: &gtk::Widget, it: &FileItem) {
        let small_image = it.kind == fileops::Kind::Image && it.size < 30_000_000;
        let path: Option<PathBuf> = it.thumb_path.clone().or_else(|| it.local_path.clone().filter(|_| small_image));
```

Where to get a thumbnail, in order:

1. XFCE's thumbnailer, **tumbler**, keeps thumbnails in `~/.cache/thumbnails`, and GIO reports one in `thumbnail::path` if it exists. These cover videos, PDFs and documents too.
2. Otherwise, for images under 30 MB, Rusty loads the image itself and scales it down.

```rust
            // Pixbufs aren't Send, so hand raw pixels back to the main thread.
            let raw = gio::spawn_blocking(move || {
                let p = gdk_pixbuf::Pixbuf::from_file_at_scale(&path, TILE * 2, TILE * 2, true).ok()?;
                let p = p.apply_embedded_orientation().unwrap_or(p);
                Some((p.width(), p.height(), p.rowstride() as usize, p.has_alpha(), p.read_pixel_bytes()))
            })
```

Decoding a JPEG is slow, so it happens on a worker. The image is loaded at twice the tile size (sharp on high-DPI screens), turned the right way up using the camera's orientation tag, and sent back as raw pixel bytes. A `Pixbuf` can't cross threads, but bytes can; the main thread wraps them in a `gdk::MemoryTexture`.

```rust
            let Some(tile) = tile.upgrade() else { return };
            if s.cells.is_bound_to(&tile, &uri) {
```

By the time a thumbnail is ready you may have scrolled, and the tile it was meant for may now show a different file. Each tile remembers the URI it's currently showing (`bound_uri`), and the thumbnail is only put on the tile if that still matches. Finished thumbnails are kept in `thumbs`, so scrolling back doesn't decode them again.

### The details list

The details view is a `gtk::ColumnView` with four columns: **Name**, **Date Modified**, **Type**, **Size**. The three text columns are made from one table:

```rust
    type TextFn = fn(&FileItem) -> String;
    let text_cols: [(&str, TextFn, bool, i32); 3] = [
        ("DATE MODIFIED", |i| fileops::human_time(i.mtime), false, 170),
        ("TYPE", |i| i.type_desc.clone(), false, 180),
        ("SIZE", |i| if i.is_dir { String::new() } else { fileops::human_size(i.size) }, true, 100),
    ];
```

Each entry is a title, a function that turns a `FileItem` into the text to show, whether to right-align it, and a width. `fn(&FileItem) -> String` is the type of a plain function pointer; closures that capture nothing (like these) can be used as one. The Name column has a small coloured square with the file's icon, like a mini tile.

### Dragging files out

```rust
/// Lets tiles and rows be dragged to other folders or apps.
fn add_drag_source(widget: &impl IsA<gtk::Widget>, li: &gtk::ListItem, weak: &Weak<Win>) {
```

Each tile and row is a **drag source**. Starting a drag selects the item if it wasn't selected, then offers *all* selected files as a `gdk::FileList`. That is the standard format, so you can drop them onto a Rusty folder, another Rusty window, the desktop, Thunar, or an app such as a browser's upload box. The drag shows a picture of the tile under the pointer.

---

## 12. `window/pane.rs`: Places, Pinned and Devices

### Every place once

```rust
/// Every place appears once: compare canonical paths (or URIs when not local).
fn place_key(f: &gio::File) -> String {
    match f.path() {
        Some(p) => std::fs::canonicalize(&p).unwrap_or(p).to_string_lossy().into_owned(),
        None => f.uri().trim_end_matches('/').to_string(),
    }
}
```

The pane has three sections, and the same folder can easily turn up in more than one: your Documents folder is a "Place", and it is often a GTK bookmark too. `build_pane` keeps a set of keys it has already shown:

```rust
        let mut seen = HashSet::new();
        let mut first_time = |f: &gio::File| seen.insert(place_key(f));
```

`HashSet::insert` returns `true` only if the key wasn't already there, so `first_time(f)` is true exactly once per folder. `canonicalize` resolves symbolic links and `..`, so `~/Documents` and a link pointing at it count as the same place.

### What each row does

```rust
/// What a pane row does when clicked.
enum PaneTarget {
    /// Open a folder. `pinned` rows can be unpinned with a right-click.
    Folder { file: gio::File, pinned: bool },
    /// Mount a volume that isn't mounted yet, then open it.
    Volume(gio::Volume),
}
```

* **Places**: Home, then Desktop, Documents, Downloads, Pictures, Music and Videos (the XDG user folders, so they follow your language, and they're skipped if they don't exist), then Trash.
* **Pinned**: your bookmarks, minus any already shown above, minus local folders that no longer exist.
* **Devices**: File System, every mounted drive and network share, and every drive that could be mounted but isn't yet (a USB stick just plugged in).

Mounted removable drives get an eject button. Unmounted volumes mount when clicked, and then open. A `gio::VolumeMonitor` reports drives appearing and disappearing, and the pane rebuilds itself.

Every folder row is also a **drop target**: drag files onto **Pictures** in the pane to move them there without opening it.

### Pinning and unpinning

Ctrl+D (or **Pin Folder to Pane**) adds the current folder to the bookmarks file. Right-click a pinned row for **Remove from pane**. Either way, `Win::rebuild_all_panes()` rebuilds the pane in every open window, so they stay in step.

```rust
            // Rebuilding destroys this button; do it after the click is handled.
            glib::idle_add_local_once(Win::rebuild_all_panes);
```

Unpinning is clicked *on* the pane, and rebuilding the pane destroys the button being clicked. `idle_add_local_once` waits until GTK has finished handling the click before rebuilding, rather than pulling the button out from under its own click handler.

---

## 13. `window/actions.rs` and `menus.rs`: everything you can do

Window actions live in `window/actions.rs`, app-wide actions and keyboard accelerators in `window/app_actions.rs`.

### Window actions

Every command is an action, registered with a small helper:

```rust
    fn add_act(self: &Rc<Self>, name: &str, f: impl Fn(&Rc<Win>) + 'static) {
        let a = gio::SimpleAction::new(name, None);
        let w = self.weak();
        a.connect_activate(move |_, _| {
            if let Some(s) = w.upgrade() {
                f(&s);
            }
        });
        self.window.add_action(&a);
    }
```

`add_act` does the weak-reference dance once, so the list of actions can be short and readable:

```rust example
self.add_act("rename", |s| s.act_rename());
self.add_act("trash", |s| s.act_trash());
self.add_act("view-tiles", |s| s.apply_view(View::Tiles));
```

There are 33 window actions. A few with a story:

| Action | What it does |
| --- | --- |
| `win.new-folder` | asks for a name (suggesting `New Folder`, or `New Folder (2)` if taken), creates it and selects it |
| `win.rename` | opens the Rename dialog with the name selected up to the extension; selects the renamed file afterwards |
| `win.trash` | moves the selection to the Trash. In the Trash itself, Delete means delete permanently, so it asks first. |
| `win.delete` | asks "Delete permanently?" with **Cancel** focused, so pressing Enter by accident is safe |
| `win.compress::zip` | builds `Photos.zip` (or `Archive.zip`) next to the selection, then selects it |
| `win.extract` | extracts each selected archive into its own new folder, then selects the new folders |
| `win.open-with::<app id>` | opens the selection with a specific app from the **Open With** submenu |
| `win.check-updates` | see [§17](#17-updatesrs-check-for-updates) |

`win.compress` and `win.open-with` take a string parameter, registered with `add_string_act`. Its handler unpacks both the window and the parameter in one go:

```rust
            let (Some(s), Some(v)) = (w.upgrade(), p.and_then(|p| p.get::<String>())) else { return };
```

Some actions are switched off when they make no sense: Back with no history, Up at `/`, New Folder in the Trash, Empty Trash anywhere except the Trash. `update_nav_actions` sets these after each navigation, and every button, menu item and shortcut that names them greys out at once.

### Keyboard shortcuts

Most shortcuts are **accelerators** set on the application, so they work anywhere in the window:

```rust
        ("win.new-folder", &["<Control><Shift>n"]),
        ("app.show-hidden", &["<Control>h"]),
        ("win.reload", &["F5", "<Control>r"]),
```

A few must only work when the **file view** has focus. Ctrl+C in the location box should copy *text*, and Backspace in the search box should delete a letter, not go to the parent folder. Those live in a table handed to a `gtk::ShortcutController` attached to the views:

```rust
const VIEW_SHORTCUTS: &[(&str, &str)] = &[
    ("<Control>c", "win.copy"),
    ("<Control>x", "win.cut"),
    ("<Control>v", "win.paste"),
    ("Delete", "win.trash"),
    ("KP_Delete", "win.trash"),
    ("<Shift>Delete", "win.delete"),
    ("<Shift>KP_Delete", "win.delete"),
    ("BackSpace", "win.up"),
];
```

`KP_Delete` is the Delete key on the number pad.

### App actions that every window follows

**Show Hidden Files** and the **Sort by** choices belong to the app, not to one window. Change them in one window and every window updates, and the choice is saved. They are **stateful** actions (`app.show-hidden` holds `true`/`false`; `app.sort` holds `"name"`, `"modified"` …), which is what makes GTK draw a tick or a radio dot next to the menu item.

```rust
/// A stateful app action whose state lives in the shared settings. Changing
/// it saves the settings and refreshes every window.
fn settings_action(
    app: &gtk::Application,
    name: &str,
    param: Option<&glib::VariantTy>,
    state: glib::Variant,
    apply: impl Fn(&glib::Variant) -> bool + 'static,
    refresh: fn(&Win),
) {
```

A `glib::Variant` is GLib's container for a value of any simple type (a bool, a string …), used for action parameters and states. `settings_action` takes the action's name, its starting state, a closure that writes the new value into the settings, and which window method to call afterwards. Show Hidden Files is then:

```rust
    settings_action(
        app,
        "show-hidden",
        None,
        hidden.to_variant(),
        |v| {
            let Some(b) = v.get::<bool>() else { return false };
            shared().settings.borrow_mut().show_hidden = b;
            true
        },
        Win::refilter,
    );
```

`Win::refilter` is passed as a plain function: Rust lets you name a method as `Type::method` and use it like any other function.

### Menus

Menus are described as data (`gio::Menu`), not built from widgets. GTK turns them into popovers and wires each item to its action:

```rust
/// A menu section from (label, detailed action) pairs.
fn section(entries: &[(&str, &str)]) -> gio::Menu {
    let s = gio::Menu::new();
    for (label, action) in entries {
        s.append(Some(label), Some(action));
    }
    s
}
```

Sections are separated by thin lines. The right-click menu is built fresh each time from what's selected:

* **one folder**: Open, Open in New Window, Open With ▸, Cut, Copy, Paste Into Folder, Copy Path, Rename…, Pin to Pane, Open Terminal Here, Compress ▸, Move to Trash, Delete Permanently…
* **one file**: the same minus the folder-only items, plus **Extract Here** for archives
* **several items**: no Rename, no Open With
* **in the Trash**: just Restore and Delete Permanently…
* **empty space**: New Folder…, Paste, Open Terminal Here, the sort options, Select All, Show Hidden Files, Pin Folder to Pane

```rust
        if items.iter().all(|i| i.local_path.is_some()) {
```

Compress only appears when every selected item is a local file, because the archive code works with ordinary paths, not network locations.

**Open With** lists up to 12 apps, the recommended ones for that file type first, and never Rusty itself:

```rust
    let candidates = gio::AppInfo::recommended_for_type(ctype).into_iter().chain(gio::AppInfo::all_for_type(ctype));
```

`.chain(…)` joins two lists end to end without copying them. A `HashSet` of ids already added skips apps that appear in both.

---

## 14. `window/clipboard.rs`: copy, cut, paste, drag and drop

### Copying in Thunar's format

```rust
const GNOME_COPIED: &str = "x-special/gnome-copied-files";
const URI_LIST: &str = "text/uri-list";
```

When you copy files, Rusty puts them on the system clipboard in three formats at once:

| Format | Content | Who reads it |
| --- | --- | --- |
| `x-special/gnome-copied-files` | `copy` or `cut`, then one URI per line | Thunar, Nautilus, Caja, Nemo, Rusty |
| `text/uri-list` | URIs separated by `\r\n` | most other apps |
| plain text | the paths, one per line | text editors, terminals |

```rust
        let provider = gdk::ContentProvider::new_union(&[
            gdk::ContentProvider::for_bytes(GNOME_COPIED, &bytes(gnome)),
            gdk::ContentProvider::for_bytes(URI_LIST, &bytes(urilist)),
            gdk::ContentProvider::for_value(&plain.join("\n").to_value()),
        ]);
```

A `ContentProvider` is "something that can be pasted"; a union of three lets each pasting app pick the format it understands. So you can copy in Rusty and paste in Thunar, copy in Thunar and paste in Rusty, or copy a file in Rusty and paste its path into a terminal.

Rusty also keeps the copied URIs in `shared().clip`, its own internal clipboard, which is used as a fallback.

### Pasting

```rust
    pub(super) fn act_paste(self: &Rc<Self>, dest: gio::File) {
        let clip = self.window.clipboard();
        let formats = clip.formats();
        let external = !clip.is_local() && (formats.contain_mime_type(GNOME_COPIED) || formats.contain_mime_type(URI_LIST));
        let w = self.weak();
        glib::spawn_future_local(async move {
            let from_system = if external { read_clipboard(&clip).await } else { None };
            let Some(s) = w.upgrade() else { return };
            let Some((uris, cut)) = from_system.or_else(|| shared().clip.borrow().clone()) else { return };
            s.paste_uris(uris, cut, dest);
        });
    }
```

If the clipboard was filled by **another** app (`!clip.is_local()`) and holds files, Rusty reads it. Reading another app's clipboard means asking that app for the data, so it's `async`. Otherwise it uses its own copy. Then `paste_uris` runs `fileops::paste` through `run_op`, and selects the pasted names once the folder reloads. After a **cut** is pasted, the internal clipboard is cleared, so pasting again doesn't try to move files that are no longer there.

The text that comes back is parsed by a small, separately tested function:

```rust
fn parse_clipboard(text: &str, gnome: bool) -> (Vec<String>, bool) {
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty()).peekable();
    let mut cut = false;
    if gnome {
        cut = lines.next_if(|l| *l == "cut" || *l == "copy") == Some("cut");
    }
    let uris = lines.filter(|l| !l.starts_with('#')).map(String::from).collect();
    (uris, cut)
}
```

`.lines()` splits on line endings (and drops a trailing `\r`), `.trim()` cleans each line, empty lines are dropped. In the GNOME format the first line says `copy` or `cut`: `next_if` takes it only if it is one of those. Lines starting with `#` are comments in the `text/uri-list` format and are skipped.

### Drag and drop: move or copy?

```rust
    /// Files dropped onto `dest`: moved when on the same filesystem (like
    /// Thunar), otherwise copied.
    pub(super) fn drop_files(self: &Rc<Self>, files: Vec<gio::File>, dest: gio::File) -> bool {
```

Dropping files follows Thunar's rule. Within the same drive, a drop **moves**, because that's what tidying up folders means. Onto a different drive (a USB stick), it **copies**, because you almost always want to keep the originals. GIO reports a `id::filesystem` value for each location, and the two are compared.

You can drop onto the empty part of the view (into the current folder), onto a folder tile or row (into that folder), or onto a pane row.

---

## 15. `dialog.rs` and `window/personalize.rs`: dialogs and Personalize

### Flat dialogs

Rusty draws its own small dialogs (New Folder, Rename, Delete permanently?, Empty the Trash?, Keyboard shortcuts, Check for Updates) so they match the tile look: a coloured strip on top, a big light title, square buttons.

```rust
pub struct DialogSpec<'a> {
    pub title: &'a str,
    pub body: Option<&'a str>,
    pub entry_text: Option<&'a str>,
    pub ok_label: &'a str,
    pub ok_style: &'a str,
    pub select_stem: bool,
    pub show_cancel: bool,
}
```

The `'a` is a **lifetime**: it says the struct borrows its strings from somewhere else, and must not outlive them. Since a `DialogSpec` is built, used and thrown away in one call, it can borrow text without copying it. `Default` is implemented for it, so callers fill in only what they need:

```rust
            DialogSpec {
                title: "Delete permanently?",
                body: Some(&body),
                ok_label: "Delete",
                ok_style: "destructive",
                ..Default::default()
            },
```

`..Default::default()` fills every field not written out with its default value.

```rust
pub fn show(parent: &impl IsA<gtk::Window>, spec: DialogSpec, on_ok: impl FnOnce(String) + 'static) {
```

`show` builds the dialog and calls `on_ok` with the text from the entry, if there is one, when you press OK or Enter. Escape or Cancel close it without calling `on_ok`.

```rust
/// The OK callback, taken (once) by whichever button closes the dialog.
type PendingCallback = Rc<RefCell<Option<Box<dyn FnOnce(String)>>>>;
```

That type looks dense, but each layer has a job. `on_ok` may only run once (`FnOnce`), yet three things could trigger it: the OK button, Enter in the entry, and Escape (which cancels). So it's stored in a shared slot (`Rc<RefCell<…>>`) holding `Option<Box<…>>`. Whichever fires first `take()`s it out of the slot, leaving `None` behind, so nothing can run it twice. `Box<dyn FnOnce(String)>` is "some closure, stored on the heap, whose exact type doesn't matter".

Three small kindnesses:

* **Rename selects the name without the extension**, using `split_ext`, so typing replaces `holiday` in `holiday.jpg` and keeps `.jpg`.
* **Dangerous confirmations focus Cancel**, so pressing Enter by reflex doesn't delete anything:

```rust
            // Destructive confirmations default to the safe choice.
            if spec.ok_style == "destructive" && spec.show_cancel {
                cancel.grab_focus();
```

* **Focus goes back where it was** when the dialog closes, so after renaming a file you can keep moving around with the arrow keys.

The AI results and the AI Settings use `ScrollDialog`, a larger scrollable dialog with a Close button. It is built from the same private parts as `show` (`frame`, `title_label`, `body_label`, `button_row`, `on_escape`), so both kinds look and close alike.

### Personalize

The button with four little squares opens the Personalize popover:

* **Accent colour**: the XFCE theme's own selection colour, or one of ten fixed colours (Cobalt, Teal, Emerald, Lime, Amber, Ember, Crimson, Magenta, Violet, Steel).
* **Mode**: XFCE theme, Light, Dark, Aero, Blocks.
* **Use XFCE window title bar** (applies to new windows).
* **Make Rusty my default file manager**, which calls `integration::make_default` and shows the result in the banner.

```rust
        for mode in Mode::ALL {
            let t = gtk::ToggleButton::with_label(mode.label());
            t.set_group(group.as_ref());
            group.get_or_insert_with(|| t.clone());
            t.set_active(current == mode);
            t.connect_toggled(move |b| {
                if b.is_active() {
                    crate::set_mode(mode);
                }
            });
            row.append(&t);
        }
```

Toggle buttons in the same **group** behave like radio buttons: pressing one releases the others. `group.get_or_insert_with(|| t.clone())` makes the first button the group leader, and every later button joins it. Adding a mode to `Mode::ALL` is all it takes to give it a button here.

---

## 16. `style.rs`, the CSS, and `blocks.rs`: the look

### GTK CSS

GTK widgets are styled with **CSS**, the same language web pages use, with GTK's own element names (`button`, `headerbar`, `gridview`, `popover`) and the CSS classes Rusty adds (`.tile`, `.kind-folder`, `.pane`, `.banner`). For example:

```css
.tile.kind-folder { background-color: @rusty_accent; }
```

"A widget with both the `tile` and `kind-folder` classes gets the accent colour as its background."

### One template, many palettes

`data/style.css` is written with placeholders instead of colours:

```css
window.rusty, window.rusty-dialog {
  background-color: @@bg@@;
  color: @@fg@@;
}
```

Each mode supplies a **palette**:

```rust
            // Standard named colours every GTK theme defines, so this follows
            // whatever theme XFCE has selected (via XSettings).
            Mode::System => Palette {
                bg: "@theme_bg_color",
                fg: "@theme_fg_color",
                fg_dim: "alpha(@theme_fg_color, 0.6)",
```

In **XFCE theme** mode, the "colours" are references to the colours every GTK theme defines (`@theme_bg_color`, `@theme_selected_bg_color` …). So Rusty takes on your XFCE theme's background, text and selection colours, whether that's Greybird, Adwaita-dark or a Halloween theme, and follows along when you switch themes in *Settings › Appearance*. Light and Dark use fixed colours.

```rust
pub fn build_css(accent: &Accent, mode: Mode) -> String {
    let p = mode.palette();
    let accent = match accent {
        Accent::Theme => p.theme_accent,
        Accent::Hex(h) => h.as_str(), // validated when the settings were read
    };
    let css = match mode {
        Mode::Aero => format!("{TEMPLATE}\n{AERO}"),
        Mode::Blocks => format!("{TEMPLATE}\n{BLOCKS}"),
        _ => TEMPLATE.to_string(),
    };
    css.replace("@@accent@@", accent)
        .replace("@@bg@@", p.bg)
```

Aero and Blocks add a second stylesheet *after* the main one. In CSS, a later rule wins over an earlier one with the same selector, so these files only need to describe what's different. Then every `@@token@@` is replaced with the palette's value. A test (`no_tokens_left`) builds the CSS for every mode and both kinds of accent, and fails if any `@@` is left over.

The accent also becomes a named colour that the CSS can use and modify:

```css
@define-color rusty_accent @@accent@@;
```

### Applying it

```rust
pub fn apply(provider: &CssProvider, accent: &Accent, mode: Mode) {
    #[allow(deprecated)]
    provider.load_from_data(&build_css(accent, mode));
```

There's one `CssProvider` for the whole app, attached to the screen at `APPLICATION` priority, which outranks the theme. Reloading it restyles every widget in every window instantly.

`apply` also tells GTK whether to use the dark variant of your theme (for scroll bars, text boxes and other widgets Rusty doesn't style itself). It remembers what your theme wanted before Rusty first changed anything, so switching back to **XFCE theme** mode restores your own preference instead of leaving dark mode stuck on.

`#[allow(deprecated)]`: `load_from_data` has a newer replacement in GTK 4.12, but Rusty supports GTK 4.8, so it keeps using the older function and silences the warning about it.

### Aero mode

`data/aero.css` is a glossy, glassy look: a sky-blue backdrop with soft light, glass toolbars with a shine line across the middle, round orb-shaped navigation buttons, and tiles with a glassy highlight. It is drawn entirely with CSS gradients, with no images. The selection and button glow are computed from your accent colour with GTK's colour functions:

```css
  box-shadow: inset 0 0 0 1px alpha(@rusty_accent, 0.55), 0 0 6px alpha(@rusty_accent, 0.6);
```

`mix(@rusty_accent, white, 0.85)` blends the accent with white; `shade(@rusty_accent, 0.75)` darkens it; `alpha(@rusty_accent, 0.55)` makes it see-through. Pick Crimson as your accent and the Aero glow turns red.

### Blocks mode: `blocks.rs` and `blocks.css`

Blocks is a chunky, voxel-style look: bevelled block tiles with a speckled texture, folders as loam blocks with a moss cap, archives as timber crates, a timber toolbar and pane, stone buttons that sink in when pressed, a dark rock backdrop, and a pixel font.

**The textures are drawn by the program.** Nothing is copied from anywhere. `blocks.rs` generates five small PNGs when Rusty starts:

```rust
const TEXTURES: &[(&str, Draw)] = &[
    ("speckle", speckle),
    ("turf", turf),
    ("planks", planks),
    ("stone", stone),
    ("bedrock", bedrock),
];
```

Each texture is a function from a voxel's position to a colour. Each "voxel" is a 4×4-pixel square, and a texture is 16×16 voxels:

```rust
/// Horizontal timber boards with staggered joints.
fn planks(x: usize, y: usize) -> Rgba {
    let wood = [122, 86, 52];
    let board = y / 4;
    let row = y % 4;
    let joint = (x + board * 5) % 16 == 0;
    if row == 3 || joint {
        return shade(wood, -44);
    }
    let grain = (noise(x, board, 3) as i32 - 128) / 10;
    shade(wood, grain + if row == 0 { 10 } else { 0 })
}
```

Every fourth row of voxels is a dark gap between boards; each board has one dark joint, shifted along by five voxels per board so the joints are staggered like real flooring; the top row of each board is a little lighter; and the rest gets a small random variation for the grain. `%` is the remainder after division, which is what makes patterns repeat.

The randomness has to be the same on every start (otherwise the textures would change each time), so `noise` is a **hash** rather than a random number generator: it mixes `x`, `y` and a seed number with multiplications and bit shifts into something that *looks* random but always gives the same answer for the same input.

```rust
/// Write `bytes` to `path` unless it already holds them. False on failure.
fn write_if_changed(path: &Path, bytes: &[u8]) -> bool {
```

The PNGs go to `~/.cache/rusty/blocks/` and are only rewritten if they changed. `blocks.css` refers to them through the `@@tex@@` token:

```css
.tile {
  background-image: url("file://@@tex@@/speckle.png");
  box-shadow: inset 6px 6px @block_hi, inset -6px -6px @block_lo;
  border: 2px solid rgba(0,0,0,0.7);
  transition: none;
}
```

The bevel is two **inset shadows**: a light one offset to the top-left and a dark one to the bottom-right. That draws a light top and left edge and a dark bottom and right edge, which reads as a raised block. Pressed buttons swap the two, and appear pushed in.

```css
.tile.kind-folder {
  background-color: #7a5233;
  background-image: url("file://@@tex@@/turf.png"), url("file://@@tex@@/speckle.png");
  background-repeat: repeat-x, repeat;
```

A folder tile layers two images on a loam-brown background: the moss cap (repeated only sideways, along the top) over the speckle (repeated everywhere).

**The pixel font** is Pixelify Sans, released under the SIL Open Font License, which allows bundling it (the licence is in `data/fonts/OFL.txt`). It's built into the program with `include_bytes!`, written to `~/.cache/rusty/fonts/`, and registered with **fontconfig**, the library Linux uses to find fonts:

```rust
#[link(name = "fontconfig")]
unsafe extern "C" {
    fn FcConfigAppFontAddFile(config: *mut std::ffi::c_void, file: *const u8) -> i32;
}
```

This declares a C function so Rust can call it. fontconfig is already loaded by GTK, so this adds no dependency. `FcConfigAppFontAddFile` adds a font for **this program only**: nothing is installed in your fonts folder, and other apps never see it. The call is wrapped in `unsafe { … }`, Rust's marker for "the compiler can't check this; the programmer has". The comment above it says why it's fine: the path is a valid, NUL-terminated C string that lives longer than the call.

---

## 17. `updates.rs`: Check for Updates

`updates.rs` talks to GitHub and installs; `window/updates.rs` is the window's side (the banner, the dialogs and the restart).

**Check for Updates…** in the ☰ menu compares the version you're running with the newest release on GitHub.

```rust
/// Blocking: run off the UI thread.
pub fn check() -> Check {
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let out = Command::new("curl")
        .args(["-sSL", "--max-time", "15", "-H", "Accept: application/vnd.github+json"])
        .args(["-w", "\n%{http_code}", &url])
        .output();
```

Rather than building a whole HTTPS client into Rusty, it runs the `curl` program, which every XFCE system already has. `-w "\n%{http_code}"` makes curl print the HTTP status code on one extra line after the reply, so one call gets both the body and the status. `--max-time 15` gives up after 15 seconds on a bad connection.

```rust
#[derive(Debug, PartialEq)]
pub enum Check {
    /// A newer release exists: (version, release page URL).
    Newer(String, String),
    UpToDate,
    NoReleases,
    Failed(String),
}
```

The answer is one of four outcomes, and the window shows a dialog for each: "Rusty 0.1.3 is available" (with **Open Release Page** and the `git pull && ./install.sh` command), "You're up to date", "No releases yet", or a red banner explaining what went wrong.

```rust
/// "0.1.10" → [0, 1, 10]; anything after a '-' or '+' is ignored.
fn version_key(v: &str) -> Vec<u64> {
    v.split(['-', '+']).next().unwrap_or("").split('.').map(|p| p.parse().unwrap_or(0)).collect()
}
```

Versions are compared as lists of numbers, so `0.1.10` is correctly newer than `0.1.9`, which a plain text comparison would get wrong. The test checks exactly that case.

The check only runs when you ask for it. Rusty never contacts the internet on its own.

---

## 18. Following one paste all the way through

You copy `holiday.jpg` and `notes.txt` in Thunar, open `~/Documents` in Rusty, and press **Ctrl+V** with the tile view focused.

1. The `gtk::ShortcutController` on the views matches `<Control>v` from `VIEW_SHORTCUTS` and activates `win.paste`.
2. `add_act`'s closure upgrades its `Weak<Win>` and calls `s.act_paste(s.cur())`, with `~/Documents` as the destination.
3. `act_paste` sees the clipboard belongs to another app (Thunar) and offers `x-special/gnome-copied-files`, so it starts an `async` read and returns at once. The window carries on drawing.
4. Thunar sends back `copy\nfile:///home/ben/Pictures/holiday.jpg\nfile:///home/ben/notes.txt`. `parse_clipboard` turns that into the two URIs and `cut = false`.
5. `paste_uris` collects the names to select afterwards (`holiday.jpg`, `notes.txt`), builds the message "Pasted 2 items", and calls `run_op` with a closure that will run `fileops::paste(uris, "file:///home/ben/Documents", false)`.
6. `run_op` hands the closure to `gio::spawn_blocking`. On a worker thread, `paste` checks that neither item is being pasted into itself, picks `unique_child` names (`holiday.jpg`, or `holiday (2).jpg` if one is already there), and calls `copy_tree` for each, which calls GIO's `copy`. It returns an empty list: no errors.
7. Meanwhile the folder monitor on `~/Documents` notices the new files and starts its 250 ms reload timer.
8. Back on the main thread, `run_op` shows "Pasted 2 items" in the banner and calls `load(Select::Names({"holiday.jpg", "notes.txt"}))`.
9. `load` bumps `generation` and lists the folder on a worker. `load_done` → `set_items` sorts the items (folders first, natural order), `splice`s them into the store in one go, and selects the two new files.
10. The filter model and selection model pass the change on; the grid asks its factory to `bind` the tiles now on screen. `tile_bind` sets each tile's name, size, kind class (`kind-image`, `kind-text`) and icon, and calls `request_thumb` for `holiday.jpg`.
11. A worker decodes and scales the photo; back on the main thread it becomes a texture. `is_bound_to` confirms the tile still shows `holiday.jpg`, and the photo appears on its tile.
12. The monitor's timer fires and reloads with `Select::Keep`. The listing is the same, the selection is kept, nothing visible changes.

---

## 19. Safety choices

| Risk | What Rusty does |
| --- | --- |
| Overwriting a file by pasting or extracting | Never overwrites. `unique_child` picks a free name (`report (2).pdf`, `report (copy).pdf`); archives always extract into a new folder. |
| Deleting by accident | Delete moves to the Trash. Permanent delete always asks, with **Cancel** focused. Empty Trash asks. |
| Pasting a folder into itself | Refused with a message before any copying starts. |
| Moving a folder to another drive failing half-way | The original is only deleted after the copy fully succeeds. |
| A malicious archive writing outside its folder (`../../.bashrc`) | The zip and tar readers refuse such entries; a failed extraction removes its half-made folder. |
| Zipping a folder with a link to `/` | Links are stored as links, never followed. |
| Copying or moving symbolic links | Links are copied as links (`NOFOLLOW_SYMLINKS`), never as the thing they point to. |
| A hand-edited settings file injecting CSS | The accent is validated as `#` plus hex digits; anything else becomes the theme colour. |
| A corrupt or half-written settings file | Saving writes a temporary file and renames it into place; a broken file loads as defaults. |
| A slow folder listing overwriting a newer one | The generation counter drops stale results. |
| The window freezing on big copies or slow network shares | All file work runs on worker threads; the compiler prevents worker code from touching widgets. |
| Uninstalling and losing your choice of file manager | `--unset-default` only changes the default if Rusty is the current default. |
| Rusty "phoning home" | It doesn't. The only network request is Check for Updates, and only when you click it. |
| Memory bugs | Safe Rust throughout. The one `unsafe` block is the fontconfig call, with a comment explaining why it's sound. |

---

## 20. Tests, installing, and releases

### Tests

```sh example
cargo test
```

Rust tests live next to the code they test, in a `tests` module that's only compiled for `cargo test`:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_ext_cases() {
        assert_eq!(split_ext("photo.jpg"), ("photo", ".jpg"));
        assert_eq!(split_ext("backup.tar.gz"), ("backup", ".tar.gz"));
        assert_eq!(split_ext(".bashrc"), (".bashrc", ""));
        assert_eq!(split_ext("README"), ("README", ""));
        assert_eq!(split_ext(".tar.gz"), (".tar", ".gz"));
    }
```

`#[cfg(test)]` means "only include this when testing", `use super::*` brings in everything from the file being tested, and `assert_eq!` fails the test if its two sides differ, printing both.

| Test | File | What it checks |
| --- | --- | --- |
| `split_ext_cases` | `fileops.rs` | extensions, double extensions, dotfiles |
| `natural_order` | `fileops.rs` | `File1`, `file2`, `file10` in that order |
| `zip_roundtrip`, `tar_gz_roundtrip` | `archive.rs` | compress a folder tree and a file, extract it, compare every file's contents |
| `names` | `archive.rs` | archive names for one or several items; what counts as extractable |
| `reads_old_and_partial_files` | `settings.rs` | old and partial settings files load; bad accents are rejected |
| `roundtrip` | `settings.rs` | settings survive saving and loading |
| `no_tokens_left` | `style.rs` | every mode's CSS has all its `@@tokens@@` filled in |
| `theme_swatch_previews_the_applied_accent` | `style.rs` | the "Theme" accent swatch shows the colour picking it applies, in every mode |
| `parses_clipboard_formats` | `window/clipboard.rs` | both clipboard formats, `cut` vs `copy`, comments |
| `textures_have_the_right_size` | `blocks.rs` | every generated texture has the right number of pixels |
| `compares_versions` | `updates.rs` | `0.1.10` is newer than `0.1.9`; bad replies are failures |

The archive tests write real files into a temporary folder and delete it afterwards. Nothing else touches your disk.

`cargo clippy --all-targets` runs **Clippy**, Rust's linter, which points out code that works but could be simpler or is a common source of bugs. The code is kept Clippy-clean.

### Running a development build

```sh example
cargo run -- ~/Pictures
```

`--` separates Cargo's own options from the ones passed to Rusty. Because of the single-instance behaviour in [§5](#main-and-the-gtkapplication), if an installed Rusty is already running, the development build will just ask *it* to open the folder and exit. Quit the installed one first (Ctrl+Q).

### Installing

```sh example
./install.sh --set-default
```

`install.sh` is a Bash script. In order, it:

1. checks that `cargo` and GTK 4.8+ development files are present, and prints the install command for your distribution if not;
2. builds a release (`cargo build --release --locked`);
3. installs the program to `~/.local/bin/rusty`, the icon to `~/.local/share/icons/hicolor/scalable/apps/rusty.svg`, the menu entry to `~/.local/share/applications/rusty.desktop`, and the XFCE helper to `~/.local/share/xfce4/helpers/rusty.desktop`;
4. refreshes the icon cache (below);
5. with `--set-default`, runs `rusty --set-default`.

Use `sudo PREFIX=/usr/local ./install.sh` for a system-wide install, and `./install.sh --uninstall` to remove it (folders go back to Thunar if Rusty was the default; your settings stay in `~/.config/rusty`).

**The two `.desktop` files.** `rusty.desktop` is an ordinary menu entry: it puts Rusty in the Whisker menu, says it can open folders (`MimeType=inode/directory;`), and gives the icon (`Icon=rusty`). `rusty-helper.desktop` is special to XFCE:

```ini
Type=X-XFCE-Helper
X-XFCE-Category=FileManager
X-XFCE-Binaries=@BIN@;
X-XFCE-Commands=%B;
X-XFCE-CommandsWithParameter=%B "%s";
```

It's what makes Rusty appear in *Settings › Default Applications › Utilities › File Manager*. `%B` is replaced by the program and `%s` by the folder to open. `@BIN@` is filled in by `install.sh` with the real path, using `sed`.

**The icon cache.** GTK speeds up icon lookups with a cache file, `icon-theme.cache`, in each icon folder. It trusts that file as long as it isn't older than the folder. If you already had a cache in `~/.local/share/icons/hicolor` from another app, a newly added `rusty.svg` would be invisible to the menu and panel, even though the window icon worked. So `install.sh` rebuilds an existing cache:

```sh
refresh_icon_cache() {
  # GTK trusts an existing icon-theme.cache, even an old one, so an icon added
  # after the cache was built can't be found by name (menus, panel launchers).
  # Rebuild a cache that is already there; don't create one where there's none.
  if [ -f "$ICONS/icon-theme.cache" ] && command -v gtk-update-icon-cache >/dev/null; then
    gtk-update-icon-cache -q -f -t "$ICONS" 2>/dev/null || rm -f "$ICONS/icon-theme.cache"
  fi
}
```

`-f` forces a rebuild and `-t` allows it in a folder without an `index.theme`. If rebuilding fails, deleting the stale cache is the next best thing, because GTK then just looks at the files directly. After installing, restart the panel (`xfce4-panel -r`) or log out and back in for the Whisker menu to pick up a new icon.

### Releases

Releases are made on GitHub from a version tag such as `v0.1.2`, matching the `version` in `Cargo.toml`. That's what **Check for Updates** compares against, so the steps are:

1. bump `version` in `Cargo.toml` (and let Cargo update `Cargo.lock` by building once);
2. merge to `main`;
3. publish a release from `main` with a new tag `vX.Y.Z` and release notes.

People update with `git pull && ./install.sh`.

---

## 21. Rust syntax cheat sheet

Everything below appears somewhere in this codebase.

| Syntax | Meaning | Example from the code |
| --- | --- | --- |
| `let x = …;` / `let mut x = …;` | a variable that can't / can change | `let mut items = vec![];` |
| `fn name(a: T) -> R { … }` | a function taking `a` of type `T`, returning `R` | `pub fn human_size(n: u64) -> String` |
| last expression without `;` | the function's (or block's) value | `(items, err, free)` at the end of `list_dir` |
| `&x` / `&mut x` | borrow `x` to read / to change, without taking it | `copy_tree(&c, &dst.child(name))` |
| `&str` / `String` | borrowed text / owned text | `name: &str`, `pub uri: String` |
| `&'static str` | text that lives for the whole program | `fn label(self) -> &'static str` |
| `'a` | a lifetime: "borrowed from something that lives at least this long" | `pub struct DialogSpec<'a>` |
| `pub` / `pub(super)` | visible everywhere / only to the parent module | `pub(super) fn tile_factory` |
| `mod x;` | module `x`, from `x.rs` or `x/mod.rs` | `mod window;` |
| `use a::b;` | bring `b` into scope | `use crate::settings::{SortKey, View};` |
| `crate::` / `super::` | from the crate root / from the parent module | `crate::fileops::split_ext`, `use super::*;` |
| `struct S { a: T }` | a type with named fields | `pub struct FileItem { … }` |
| `struct S(T);` | a "tuple struct": a type wrapping one value | `pub(super) struct Cells(RefCell<…>);` |
| `enum E { A, B(T), C { x: T } }` | a value that is one of several variants, some carrying data | `enum PaneTarget { Folder { … }, Volume(gio::Volume) }` |
| `impl S { fn m(&self) }` | methods on `S` | `impl Win { fn cur(&self) -> gio::File }` |
| `self: &Rc<Self>` | a method callable only on an `Rc<S>` | `fn load(self: &Rc<Self>, select: Select)` |
| `Self` | the type the `impl` is for | `pub fn new(…) -> Rc<Self>` |
| `#[derive(…)]` | generate standard code for a type | `#[derive(Clone, Debug)]` |
| `#[serde(default)]` | serde option: missing fields use the default | on `Settings` |
| `#[cfg(test)]` | only compile this when testing | the `tests` modules |
| `Option<T>`: `Some(x)` / `None` | maybe a value | `pub thumb_path: Option<PathBuf>` |
| `Result<T, E>`: `Ok(x)` / `Err(e)` | success with `x`, or failure with `e` | `fn copy_tree(…) -> Result<(), glib::Error>` |
| `?` | if this failed, return the error now | `dst.make_directory(gio::Cancellable::NONE)?;` |
| `match x { A => …, B(y) => … }` | do something different for each case | `match self { Format::Zip => "zip", … }` |
| `A \| B =>` | match either | `Mode::Dark \| Mode::Blocks => Some(true)` |
| `Err(e) if cond =>` | a match arm with an extra condition | in `move_tree` |
| `[one] =>` | a slice pattern: a list of exactly one | in `suggested_name` |
| `_ =>` | match anything else | `_ => TEMPLATE.to_string()` |
| `if let Some(x) = y { … }` | run the block only if `y` is `Some` | `if let Some(dir) = path.parent()` |
| `let Some(x) = y else { return };` | unpack or leave early | `let Some(s) = w.upgrade() else { return };` |
| `while let Some(x) = …` | loop while there's something | walking up the breadcrumbs |
| `\|a\| expr` / `move \|a\| …` | a closure / one that takes ownership of what it uses | `.map(\|s\| s.to_string())` |
| `impl Fn(T)`, `impl FnOnce(T)` | "any closure with this shape" | `on_ok: impl FnOnce(String) + 'static` |
| `Box<dyn FnOnce(String)>` | a closure of any type, stored on the heap | `PendingCallback` |
| `fn(&T) -> R` | a plain function pointer | `type TextFn = fn(&FileItem) -> String;` |
| `type A = B;` | a short name for a long type | `type PendingCallback = …;` |
| `Rc<T>` / `Weak<T>` | shared ownership / a handle that doesn't keep it alive | `Rc<Win>`, `Weak<Win>` |
| `RefCell<T>`: `.borrow()` / `.borrow_mut()` | read / change, checked while running | `shared().settings.borrow()` |
| `Cell<T>`: `.get()` / `.set()` | a small copyable value that callbacks can change | `banner_gen: Rc<Cell<u64>>` |
| `thread_local! { static X … }` | one value per thread | `SHARED` |
| `const X: T = …;` | a constant | `const TILE: i32 = 132;` |
| `vec![…]` | make a `Vec` (growable list) | `let mut problems = vec![];` |
| `format!("{x} {y:.1}")` | build a string; `:.1` means one decimal place | `format!("{v:.1} {unit}")` |
| `println!` / `eprintln!` | print to the terminal / to standard error | `eprintln!("rusty: {p}");` |
| `include_bytes!` / `include_str!` | put a file inside the program at compile time | `include_str!("../data/style.css")` |
| `env!("…")` | read a value at compile time | `env!("CARGO_PKG_VERSION")` |
| `x.iter().map(…).filter(…).collect()` | transform / keep / gather into a collection | throughout |
| `.find(…)`, `.any(…)`, `.all(…)` | first match / any match / all match | `items.iter().all(\|i\| i.local_path.is_some())` |
| `.chain(…)` | one list followed by another | in `open_with_menu` |
| `.unwrap_or(x)`, `.unwrap_or_default()` | the value, or `x` / the default if missing | `.unwrap_or_default()` in `Settings::load` |
| `.ok()` | turn `Result` into `Option`, dropping the error | `fs::read_to_string(config_file()).ok()` |
| `.and_then(f)`, `.map(f)` | continue only if there's a value | `.and_then(\|s\| serde_json::from_str(&s).ok())` |
| `.is_some_and(f)` | `Some` and the condition holds | `src.parent().is_some_and(\|p\| p.equal(&dest))` |
| `&s[a..b]` | a slice: part of a string or list, no copy | `&name[..i]` |
| `x as T` | convert a number to another number type | `n as f64` |
| `0o7777`, `0xFFFF_FFFF`, `30_000_000` | octal, hex, and `_` as a digit separator | `meta.len() >= 0xFFFF_FFFF` |
| `async move { … }` / `.await` | code that can pause for a result without blocking | `glib::spawn_future_local(async move { … })` |
| `let _ = x;` | deliberately ignore a result | `let _ = fs::rename(tmp, path);` |
| `unsafe { … }` | code the compiler can't check | the fontconfig call |
| `extern "C" { fn … }` | declare a C function | `FcConfigAppFontAddFile` |
| `glib::clone!(#[strong] w, move \|…\| …)` | gtk-rs macro: clone `w` into the closure | signal handlers in `window/` |
