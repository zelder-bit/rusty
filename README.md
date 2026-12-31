# Rusty

A flat, tile-based file manager for the XFCE desktop, written in Rust with GTK 4.

![Rusty in tile view](docs/screenshot.png)

<p>
<img src="docs/screenshot-dark.png" width="49%" alt="Dark mode, details view">
<img src="docs/screenshot-aero.png" width="49%" alt="Aero mode">
<img src="docs/screenshot-blocks.png" width="49%" alt="Blocks mode">
<img src="docs/screenshot-retro.png" width="49%" alt="Retro mode">
<img src="docs/screenshot-pinball.png" width="49%" alt="Pinball mode">
<img src="docs/screenshot-doughnut.png" width="49%" alt="Doughnut mode">
</p>

## Features

- **Tiles and details**: tiles coloured by file type with image thumbnails; a details list you sort by clicking its headers
- **Pane**: your folders, Trash, pinned folders (shared with Thunar), drives with mount and eject
- **Header bar**: back, forward, up, home, reload, new folder, terminal here and **Ask AI**
- **File work**: copy, cut and paste (Thunar-compatible clipboard), drag and drop, rename, new files, links, Trash and restore, compress to .zip or .tar.gz, and extract .zip, .7z, .tar (plain, .gz, .xz, .bz2, .zst) and single .gz, .xz, .bz2 or .zst files, with Extract Here or Extract To… in the right-click menu
- **Properties** (Alt+Enter): size, dates, what a folder holds, the app a type opens with, and permissions, including **Allow running this file as a program**
- **Run AppImages and programs** by opening them. Rusty asks before allowing a new download to run, and AppImages start even without FUSE set up. Scripts open as text, with **Run** and **Run in Terminal** in the right-click menu
- **Filter as you type**, live refresh, typed locations (`~/…`, `smb://…`, `sftp://…`) with autocomplete for folders
- **Personalize**: an accent colour and nine modes: System theme, Light, Dark, Aero, Blocks, Retro, Bubble Wrap, Pinball and Doughnut. **Full-colour icons** draws files, folders and drives in your icon theme's own colours
- **XFCE integration**: shows up in *Default Applications*, and opens for "Show in folder" from Firefox, Chromium and Flatpak apps
- **Open and save dialogs** (optional): choose files for other apps in Rusty, with your tiles, pane and mode
- **Updates itself** from GitHub releases (daily check, can be turned off)

### Recent chats

![Recent chats](docs/screenshot-chats.png)

Files your coding agents (Claude Code, OpenCode, and any agent you run in T3 Code) read or changed in the last 30 days, by chat. Click a file to show it; **Resume** reopens the chat in a terminal, or in T3 Code. Pane › Agents, or `Ctrl+Shift+A`.

### AI actions

<p>
<img src="docs/screenshot-ask-ai.png" width="32%" alt="The Ask AI menu">
<img src="docs/screenshot-tidy.png" width="32%" alt="A Tidy Up plan">
<img src="docs/screenshot-search.png" width="32%" alt="Search with AI results">
</p>

Uses the AI tool you already have (Claude Code, OpenCode, Codex or Gemini CLI):

- **Summarize** or **Explain** a folder
- **Tidy Up**: a plan for sorting files into subfolders, ticked through before anything moves
- **Smart Rename**: names from content and dates, editable before they apply
- **Smart drop**: drag files onto the small **Smart drop** corner that appears while you drag, and the AI picks the folder each one belongs in, with a reason. Confirm or correct every pick before anything moves; Rusty learns from your corrections. Dropping anywhere else still drops straight into the folder.
- **Search with AI**: "PDFs from last week about invoices". Only your words are sent. Or download the **built-in search** (about 140 MB) and nothing leaves your computer.

The AI only suggests. Rusty checks every suggestion and does the file work itself.

## Install

```sh
curl -fsSL https://raw.githubusercontent.com/zelder-bit/rusty/main/install.sh | bash -s -- --set-default
```

Installs the latest release to `~/.local` (x86_64 and aarch64, needs GTK 4.8+). Drop `--set-default` to keep your current file manager. Without a prebuilt binary it builds from source, which needs Rust 1.85+ and the GTK 4 development files (`libgtk-4-dev` on Debian and Ubuntu, `gtk4-devel` on Fedora, `gtk4` on Arch).

From a clone: `./install.sh`. System-wide: `sudo PREFIX=/usr/local ./install.sh`. Remove: `./install.sh --uninstall`.

`rusty --set-default` / `--unset-default` switch the default file manager and back to the one you had, and `rusty --update` updates from a terminal.

### Other apps' open and save dialogs

Off by default. Turn it on with Personalize › **Use Rusty for other apps' file dialogs**, or `rusty --set-file-dialogs`; `--unset-file-dialogs` turns it off again. It needs xdg-desktop-portal 1.20.1 or newer (Debian 13, Ubuntu 26.04).

It covers apps that ask the desktop for their dialogs (xdg-desktop-portal): most Flatpak apps, Chromium, and newer GTK 4 apps. Some GTK 3 apps only do so when started with `GTK_USE_PORTAL=1`, and apps that draw their own dialog keep it.

If Rusty itself won't start, this gives the usual dialogs back:

```sh
rm ~/.config/xdg-desktop-portal/xfce-portals.conf
systemctl --user restart xdg-desktop-portal
```

Your GTK theme's colours only apply if it ships a `gtk-4.0` folder (Greybird doesn't yet); otherwise pick Light or Dark in Personalize.

## Keyboard shortcuts

| Keys | Action |
| --- | --- |
| Enter | Open |
| Alt+Enter | Properties |
| Backspace, Alt+Up | Parent folder |
| Alt+Left / Alt+Right | Back / forward |
| Alt+Home | Home folder |
| Ctrl+L | Type a location: Tab completes it, Up / Down pick a folder from the list |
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

[WALKTHROUGH.md](WALKTHROUGH.md) explains how Rusty works, file by file, including how releases are published.

## Credits

The built-in search downloads [IBM Granite Embedding 97M Multilingual R2](https://huggingface.co/ibm-granite/granite-embedding-97m-multilingual-r2) (Apache-2.0) and [ONNX Runtime](https://github.com/microsoft/onnxruntime) (MIT) on request; neither is bundled.

Blocks mode uses [Pixelify Sans](https://github.com/eifetx/Pixelify-Sans) (SIL Open Font License 1.1, `data/fonts/OFL.txt`), and Pinball mode's dot-matrix font is made from it under the same licence. Aero mode's background is the painting from [Aqua Fetch](https://github.com/zelder-bit/aqua-fetch), by the same author and under the same MIT licence.
