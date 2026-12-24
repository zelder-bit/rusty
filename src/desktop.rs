//! Which desktop Rusty runs on (XFCE, GNOME, KDE, Cinnamon, MATE, LXQt …),
//! and the file manager and terminal that belong to it.

use gtk::{gio, glib, prelude::*};
use std::path::Path;
use std::process::{Command, Stdio};

/// `XDG_CURRENT_DESKTOP` in lower case, most specific name first: Ubuntu's
/// GNOME is `["ubuntu", "gnome"]`. Empty outside a desktop session.
pub fn names() -> Vec<String> {
    let var = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    var.split(':').filter(|d| !d.is_empty()).map(str::to_lowercase).collect()
}

/// What a desktop comes with.
pub struct Desktop {
    /// As in `names`.
    name: &'static str,
    /// Its file manager's desktop entry.
    pub file_manager: &'static str,
    terminal: &'static str,
    /// The terminal picked in its settings, where Rusty has to read that itself.
    chosen_terminal: fn() -> Option<String>,
}

#[rustfmt::skip]
const DESKTOPS: &[Desktop] = &[
    // XFCE has exo-open and GNOME xdg-terminal-exec to start the chosen one.
    Desktop { name: "xfce", file_manager: "thunar.desktop", terminal: "xfce4-terminal", chosen_terminal: || None },
    Desktop { name: "gnome", file_manager: "org.gnome.Nautilus.desktop", terminal: "ptyxis", chosen_terminal: || None },
    Desktop { name: "kde", file_manager: "org.kde.dolphin.desktop", terminal: "konsole", chosen_terminal: kde_terminal },
    Desktop { name: "x-cinnamon", file_manager: "nemo.desktop", terminal: "gnome-terminal",
              chosen_terminal: || exec_setting("org.cinnamon.desktop.default-applications.terminal") },
    Desktop { name: "mate", file_manager: "caja-folder-handler.desktop", terminal: "mate-terminal",
              chosen_terminal: || exec_setting("org.mate.applications-terminal") },
    Desktop { name: "lxqt", file_manager: "pcmanfm-qt.desktop", terminal: "qterminal", chosen_terminal: || None },
];

/// The desktop that's running, if it's one Rusty knows.
pub fn current() -> Option<&'static Desktop> {
    names().iter().find_map(|n| DESKTOPS.iter().find(|d| d.name == n))
}

/// Whether XFCE's own settings apply. Assumed when there's no telling, such
/// as over SSH: they do nothing on other desktops.
pub fn is_xfce() -> bool {
    names().is_empty() || current().is_some_and(|d| d.name == "xfce")
}

// ---------- terminals ----------

struct Terminal {
    program: &'static str,
    /// Options to open a window in the folder `{}`.
    folder: &'static [&'static str],
    /// What goes before a program to run in it.
    run: &'static [&'static str],
}

const fn terminal(program: &'static str, folder: &'static [&'static str], run: &'static [&'static str]) -> Terminal {
    Terminal { program, folder, run }
}

/// Every terminal is also started in the folder, for the ones without an option.
const TERMINALS: &[Terminal] = &[
    // Debian's and Ubuntu's own "whichever terminal was chosen".
    terminal("x-terminal-emulator", &[], &["-e"]),
    terminal("ptyxis", &["--new-window", "-d", "{}"], &["--"]),
    terminal("kgx", &["--working-directory={}"], &["--"]),
    terminal("gnome-terminal", &["--working-directory={}"], &["--"]),
    terminal("konsole", &["--workdir", "{}"], &["-e"]),
    terminal("xfce4-terminal", &["--working-directory={}"], &["-x"]),
    terminal("mate-terminal", &["--working-directory={}"], &["-x"]),
    terminal("qterminal", &["-w", "{}"], &["-e"]),
    terminal("kitty", &["--directory", "{}"], &[]),
    terminal("alacritty", &["--working-directory", "{}"], &["-e"]),
    terminal("ghostty", &["--working-directory={}"], &["-e"]),
    terminal("foot", &["--working-directory={}"], &[]),
    terminal("xterm", &[], &["-e"]),
];

fn kde_terminal() -> Option<String> {
    let kf = glib::KeyFile::new();
    kf.load_from_file(glib::user_config_dir().join("kdeglobals"), glib::KeyFileFlags::NONE).ok()?;
    kf.string("General", "TerminalApplication").ok().map(String::from)
}

/// The `exec` value of a GSettings schema that may not be installed.
fn exec_setting(schema: &str) -> Option<String> {
    let schema = gio::SettingsSchemaSource::default()?.lookup(schema, true)?;
    schema.has_key("exec").then(|| gio::Settings::new_full(&schema, gio::SettingsBackend::NONE, None).string("exec").to_string())
}

/// The commands to try, best first, for a terminal window in `folder`,
/// running `program` if it isn't empty. `chosen` is a program or its path.
fn terminal_commands(folder: &str, program: &[String], xfce: bool, chosen: Option<&str>, own: Option<&str>) -> Vec<Vec<String>> {
    let mut commands: Vec<Vec<String>> = vec![];
    let command = |t: &Terminal| {
        let mut c = vec![t.program.to_string()];
        c.extend(t.folder.iter().map(|a| a.replace("{}", folder)));
        if !program.is_empty() {
            c.extend(t.run.iter().map(|a| a.to_string()));
            c.extend(program.iter().cloned());
        }
        c
    };
    let known = |name: &str| TERMINALS.iter().find(|t| t.program == name);

    // XFCE's preferred terminal. Its launcher takes a program as one string to
    // split up again, so that goes to a terminal directly.
    if xfce && program.is_empty() {
        commands.push(["exo-open", "--working-directory", folder, "--launch", "TerminalEmulator"].map(String::from).to_vec());
    }
    if let Some(chosen) = chosen {
        match known(chosen.rsplit('/').next().unwrap_or(chosen)) {
            Some(t) => commands.push(command(t)),
            // Not in the table: it still opens in the folder it's started in,
            // but there's no telling how to have it run a program.
            None if program.is_empty() => commands.push(vec![chosen.to_string()]),
            None => {}
        }
    }
    // The freedesktop.org way to start the user's terminal, which GNOME uses.
    // Without options: older versions take those for the program to run.
    commands.push(std::iter::once("xdg-terminal-exec".to_string()).chain(program.iter().cloned()).collect());
    commands.extend(own.and_then(known).map(command));
    commands.extend(TERMINALS.iter().map(command));
    commands
}

/// Open the user's terminal in `folder`, running `program` if it isn't empty.
/// Returns whether one could be started.
pub fn open_terminal(folder: &Path, program: &[String]) -> bool {
    let desktop = current();
    // Sometimes with options: only the program matters here.
    let chosen = desktop.and_then(|d| (d.chosen_terminal)()).and_then(|c| c.split_whitespace().next().map(String::from));
    let commands =
        terminal_commands(&folder.to_string_lossy(), program, is_xfce(), chosen.as_deref(), desktop.map(|d| d.terminal));
    for c in commands.into_iter().filter(|c| glib::find_program_in_path(&c[0]).is_some()) {
        if let Ok(mut child) = Command::new(&c[0]).args(&c[1..]).current_dir(folder).stdin(Stdio::null()).spawn() {
            // Reap the child so it doesn't linger as a zombie.
            std::thread::spawn(move || child.wait());
            return true;
        }
    }
    false
}

/// Run `argv` in a new terminal window, starting in `dir`. When the program
/// ends the terminal keeps a shell open there, so its output stays readable.
pub fn run_in_terminal(dir: &Path, argv: &[String]) -> Result<(), String> {
    // sh -c '"$@"; exec "${SHELL:-sh}"' sh PROGRAM ARGS…  (no quoting needed)
    let mut program: Vec<String> = vec!["sh".into(), "-c".into(), r#""$@"; exec "${SHELL:-sh}""#.into(), "sh".into()];
    program.extend(argv.iter().cloned());
    if open_terminal(dir, &program) { Ok(()) } else { Err("Couldn't find a terminal to open".into()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminals_in_order() {
        let programs = |xfce, run: &[String], chosen, own| -> Vec<String> {
            terminal_commands("/a b", run, xfce, chosen, own).into_iter().map(|mut c| c.remove(0)).collect()
        };
        assert_eq!(programs(true, &[], None, Some("xfce4-terminal"))[..3], ["exo-open", "xdg-terminal-exec", "xfce4-terminal"]);
        assert_eq!(programs(false, &[], Some("kitty"), Some("konsole"))[..3], ["kitty", "xdg-terminal-exec", "konsole"]);
        assert_eq!(programs(false, &[], Some("/opt/tilix"), None)[..2], ["/opt/tilix", "xdg-terminal-exec"]);
        assert_eq!(programs(false, &[], Some("/usr/bin/kitty"), None)[0], "kitty");

        let run = ["claude".to_string(), "--resume".to_string()];
        assert_ne!(programs(true, &run, None, None)[0], "exo-open");
        assert_eq!(programs(false, &run, Some("tilix"), None)[0], "xdg-terminal-exec");
        let konsole = &terminal_commands("/a b", &run, false, Some("konsole"), None)[0];
        assert_eq!(konsole, &["konsole", "--workdir", "/a b", "-e", "claude", "--resume"]);
        let mate = &terminal_commands("/a b", &[], false, Some("mate-terminal"), None)[0];
        assert_eq!(mate, &["mate-terminal", "--working-directory=/a b"]);
    }

    #[test]
    fn own_terminals_are_known() {
        for d in DESKTOPS {
            assert!(TERMINALS.iter().any(|t| t.program == d.terminal), "{}: {}", d.name, d.terminal);
        }
    }
}
