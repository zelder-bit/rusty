# Rusty

A flat, tile-based file manager for the XFCE desktop, written in Rust with GTK 4.
Bold headings, square coloured tiles, one accent colour, no gradients or rounded corners.

![Rusty in tile view](docs/screenshot.png)

![Rusty in Aero mode](docs/screenshot-aero.png)

## Features

- **Tile view** (coloured by file type, image thumbnails) and **details view** (name, date, type, size)
- **Navigation pane**: Home, your XDG folders, Trash, pinned folders (shared with Thunar's bookmarks), drives with mount/eject
- Back / forward / up (also mouse side buttons), clickable breadcrumbs, typed locations (`Ctrl+L`, `~/…`, `smb://…`, `sftp://…`)
- **Filter as you type** in the current folder
- **File operations**: open, open with, new folder, rename, cut/copy/paste (clipboard compatible with Thunar), drag and drop, move to Trash, restore, delete, empty Trash, open terminal here, copy path
- **Compress** to .zip or .tar.gz and **Extract Here** for .zip, .tar, .tar.gz (built in, no extra tools needed)
- Sort by name (natural order), date, size or type; show/hide hidden files
- Live refresh when the folder changes
- **Personalize**: accent colour (or the XFCE theme's own), XFCE theme / Light / Dark / **Aero** (glossy sky-and-glass look) modes, XFCE or built-in title bar

## XFCE integration

- Installs an XFCE helper, so Rusty shows up in **Settings › Default Applications › Utilities › File Manager**
- `--set-default` (or *Personalize › Make Rusty my default file manager*) sets it for `inode/directory` via xdg-mime and as XFCE's preferred file manager, so folders opened from the panel, menus, `exo-open` and other apps open in Rusty
- **Theming**: by default Rusty follows your XFCE appearance settings: GTK theme colours, icon theme, font, and light/dark. It uses xfwm4's window title bar so the frame matches your window manager theme.

### Theming limits

GTK 4 apps can only use your GTK theme's colours if the theme ships a `gtk-4.0` folder (Arc, Materia, Qogir, Orchis, Adwaita and others do; Greybird does not yet). With a GTK3-only theme, GTK falls back to its default palette; pick *Light* or *Dark* plus an accent in Personalize if that looks off. Icon theme, font and the window frame always follow XFCE.

## Install

Needs Rust 1.85+ ([rustup](https://rustup.rs)) and GTK 4.8+ development files:

```sh
# Debian / Ubuntu / Mint / Xubuntu
sudo apt install libgtk-4-dev build-essential pkg-config
# Fedora
sudo dnf install gtk4-devel gcc pkg-config
# Arch / Manjaro
sudo pacman -S gtk4 base-devel
```

Then:

```sh
git clone https://github.com/zelder-bit/rusty.git
cd rusty
./install.sh --set-default     # installs to ~/.local; drop the flag to just install
```

System-wide: `sudo PREFIX=/usr/local ./install.sh`. Remove with `./install.sh --uninstall` (puts Thunar back as default).
Trash and network locations need `gvfs`, which XFCE normally already has.

Once installed, `rusty --set-default` and `rusty --unset-default` switch the default file manager without reinstalling, and `rusty --version` prints the version.

## Keyboard shortcuts

| Keys | Action |
| --- | --- |
| Enter / double-click | Open |
| Backspace, Alt+Up | Parent folder |
| Alt+Left / Alt+Right | Back / forward |
| Ctrl+L | Type a location |
| Ctrl+F or just type | Filter |
| Ctrl+C / Ctrl+X / Ctrl+V | Copy / cut / paste |
| F2 | Rename |
| Delete / Shift+Delete | Trash / delete permanently |
| Ctrl+Shift+N | New folder |
| Ctrl+N / Ctrl+W | New window / close |
| Ctrl+H | Hidden files |
| Ctrl+1 / Ctrl+2 | Tiles / details |
| Ctrl+D | Pin folder to pane |
| F4 | Terminal here |
| F5 | Reload |

## Development

```sh
cargo run -- ~/Pictures
```

Code layout: `src/window.rs` (UI), `src/fileops.rs` (file model and operations, run off the UI thread), `src/integration.rs` (settings, bookmarks, default-app wiring), `src/style.rs` + `data/style.css` (the look). Settings live in `~/.config/rusty/settings.json`.
