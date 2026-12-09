# Rusty

A flat, tile-based file manager for the XFCE desktop, written in Rust with GTK 4.
Bold headings, square coloured tiles, one accent colour, no gradients or rounded corners.

![Rusty in tile view](docs/screenshot.png)

![Rusty in Aero mode](docs/screenshot-aero.png)

![Rusty in Blocks mode](docs/screenshot-blocks.png)

![Rusty in Retro mode](docs/screenshot-retro.png)

## Features

- **Tile view** (coloured by file type, image thumbnails) and **details view** (name, date, type, size)
- **Navigation pane**: Home, your XDG folders, Trash, pinned folders (shared with Thunar's bookmarks), drives with mount/eject
- Back / forward / up / home (also mouse side buttons), clickable breadcrumbs, typed locations (`Ctrl+L`, `~/…`, `smb://…`, `sftp://…`)
- Toolbar buttons beside them for reload, new folder, terminal here and an *Ask AI* menu
- **Filter as you type** in the current folder
- **File operations**: open, open with, new folder, rename, cut/copy/paste (clipboard compatible with Thunar), drag and drop, move to Trash, restore, delete, empty Trash, open terminal here, copy path
- **Compress** to .zip or .tar.gz and **Extract Here** for .zip, .tar, .tar.gz (built in, no extra tools needed)
- Sort by name (natural order), date, size or type: click a column header in details view (first click sorts descending, click again for ascending) or use the menu; show/hide hidden files
- Live refresh when the folder changes
- **Recent chats** (pane › Agents, `Ctrl+Shift+A`): a panel beside the pane listing the files and folders your coding agents read or edited in their recent sessions (last 30 days), grouped by chat. Click a file to show it in Rusty, right-click to open it or copy its path, and **Resume** a chat in a terminal (`claude --resume …` or `opencode --session …`, started in the chat's folder). Reads Claude Code's logs in `~/.claude/projects` and OpenCode's database in `~/.local/share/opencode`; nothing is read until you open the panel, and the row only appears once one of them is installed
- **AI actions** with the AI tool you already use (Claude Code, OpenCode, Codex or Gemini CLI, auto-detected; pick the tool and model in *Menu › AI Settings*):
  - *Ask AI › Summarize / Explain Folder* (right-click a folder or the background)
  - *Ask AI › Tidy Up Folder…*: a plan for sorting loose files into subfolders, shown as a checklist before anything moves
  - *Ask AI › Smart Rename…*: new names from content and dates, editable in a preview
  - *Search with AI*: describe what you want ("PDFs from last week about invoices") in the filter bar and press *Ask AI* or Ctrl+Enter; only your words are sent
  - *Built-in search* (offline, optional): *AI Settings › Search › Download* fetches a small multilingual model (IBM Granite Embedding 97M, ~98 MB) and ONNX Runtime (~13 MB) into `~/.local/share/rusty/search`, each checked against a pinned SHA-256. Searches then run entirely on your computer: file types and dates ("PDFs", "last week", "in March") are read locally and the rest is matched by meaning against file names, folder names and the start of small text files. Vectors are cached in `~/.cache/rusty/search-index.sqlite` (about 400 bytes per file), so only the first search of a big folder is slow (roughly 3 ms per name; *Stop* in the banner keeps what was read). *Remove* deletes both

  The AI only suggests; Rusty checks every suggestion and does the file work itself. The tool runs from a private temp folder with its own tools switched off, never in the folder you're browsing.
- **Personalize**: accent colour (or the XFCE theme's own), XFCE theme / Light / Dark / **Aero** (Frutiger Aero: glossy aqua glass and juicy tiles over a sunny sky-and-hills painting), **Blocks** (chunky voxel blocks, earthy textures and a pixel font) and **Retro** (a mid-90s desktop: teal backdrop, grey bevelled blocks, navy title strips) modes, XFCE or built-in title bar

## XFCE integration

- Installs an XFCE helper, so Rusty shows up in **Settings › Default Applications › Utilities › File Manager**
- `--set-default` (or *Personalize › Make Rusty my default file manager*) sets it for `inode/directory` via xdg-mime and as XFCE's preferred file manager, so folders opened from the panel, menus, `exo-open` and other apps open in Rusty
- **Show in folder**: Rusty implements `org.freedesktop.FileManager1`, the D-Bus interface Firefox, Chromium and the desktop portal (snap/Flatpak apps) use for "Show in folder" / "Open containing folder". Making Rusty the default adds a D-Bus activation file in `~/.local/share/dbus-1/services` (it overrides Thunar's) and a login item, `rusty --daemon`, that keeps Rusty running in the background and asks XFCE's idle Thunar daemon to step aside. Delete `~/.config/autostart/rusty-daemon.desktop` if you'd rather not run the daemon; `--unset-default` removes both
- **Theming**: by default Rusty follows your XFCE appearance settings: GTK theme colours, icon theme, font, and light/dark. It uses xfwm4's window title bar so the frame matches your window manager theme.

### Theming limits

GTK 4 apps can only use your GTK theme's colours if the theme ships a `gtk-4.0` folder (Arc, Materia, Qogir, Orchis, Adwaita and others do; Greybird does not yet). With a GTK3-only theme, GTK falls back to its default palette; pick *Light* or *Dark* plus an accent in Personalize if that looks off. Icon theme, font and the window frame always follow XFCE.

## Install

One command, no clone needed (installs to `~/.local`):

```sh
curl -fsSL https://raw.githubusercontent.com/zelder-bit/rusty/main/install.sh | bash -s -- --set-default
```

It downloads the latest release's prebuilt binary (x86_64 and aarch64; needs GTK 4.8+, which any current XFCE distro has). Drop `--set-default` to install without making Rusty the default file manager. Where there's no prebuilt binary, it builds from source instead, which needs Rust 1.85+ ([rustup](https://rustup.rs)) and GTK 4.8+ development files:

```sh
# Debian / Ubuntu / Mint / Xubuntu
sudo apt install libgtk-4-dev build-essential pkg-config
# Fedora
sudo dnf install gtk4-devel gcc pkg-config
# Arch / Manjaro
sudo pacman -S gtk4 base-devel
```

From a clone, `./install.sh` builds and installs that checkout. System-wide: `sudo PREFIX=/usr/local ./install.sh`. Remove with `./install.sh --uninstall` (puts Thunar back as default).
Trash and network locations need `gvfs`, which XFCE normally already has.

Once installed, `rusty --set-default` and `rusty --unset-default` switch the default file manager without reinstalling, and `rusty --version` prints the version.

## Updates

Rusty checks GitHub for a new release once a day when it starts, and offers to install it. *Menu › Check for Updates…* checks right away; untick *Check for Updates Automatically* to stop the daily check. **Update Now** downloads the release, verifies its checksum, installs it where Rusty is already installed and offers to restart. From a terminal, `rusty --update` does the same.

### Publishing a release

1. Bump `version` in `Cargo.toml` (the release workflow refuses a tag that doesn't match it).
2. Publish a GitHub release tagged `vX.Y.Z`.
3. The **Release binaries** workflow builds Rusty in Debian 12 for x86_64 and aarch64 and attaches `rusty-X.Y.Z-<arch>-linux.tar.gz` and its `.sha256` to the release, usually within ten minutes. To rebuild an existing release, run the workflow from the Actions tab with its tag.

## Keyboard shortcuts

| Keys | Action |
| --- | --- |
| Enter / double-click | Open |
| Backspace, Alt+Up | Parent folder |
| Alt+Left / Alt+Right | Back / forward |
| Alt+Home | Home folder |
| Ctrl+L | Type a location |
| Ctrl+F or just type | Filter |
| Ctrl+Enter in the filter | Search with AI |
| Ctrl+C / Ctrl+X / Ctrl+V | Copy / cut / paste |
| F2 | Rename |
| Delete / Shift+Delete | Trash / delete permanently |
| Ctrl+Shift+N | New folder |
| Ctrl+N / Ctrl+W | New window / close |
| Ctrl+H | Hidden files |
| Ctrl+1 / Ctrl+2 | Tiles / details |
| Ctrl+D | Pin folder to pane |
| F4 | Terminal here |
| Ctrl+Shift+A | Recent chats |
| F5 | Reload |

## Development

```sh
cargo run -- ~/Pictures
```

[WALKTHROUGH.md](WALKTHROUGH.md) explains how Rusty works, file by file.

Code layout: `src/window/` (UI), `src/fileops.rs` (file model and operations, run off the UI thread), `src/settings.rs`, `src/integration.rs` (bookmarks, default-app wiring), `src/style.rs` + `data/*.css` (the look), `src/blocks.rs` (Blocks mode textures and font). Settings live in `~/.config/rusty/settings.json`.

## Credits

The built-in search downloads [IBM Granite Embedding 97M Multilingual R2](https://huggingface.co/ibm-granite/granite-embedding-97m-multilingual-r2) (Apache-2.0) and [ONNX Runtime](https://github.com/microsoft/onnxruntime) (MIT) on request; neither is bundled.

Blocks mode uses [Pixelify Sans](https://github.com/eifetx/Pixelify-Sans), licensed under the SIL Open Font License 1.1 (`data/fonts/OFL.txt`). Its textures are generated by `src/blocks.rs`.

Aero mode's background is the painting from [Aqua Fetch](https://github.com/zelder-bit/aqua-fetch) (`data/aero/background.jpg`), by the same author and under the same MIT licence.
