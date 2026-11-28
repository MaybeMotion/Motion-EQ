//! Things MotionEQ can be asked to do: from the command line (MotionLaunch
//! uses this), a second launch, the tray menu and the global hotkeys.
//!
//! Command line:
//!   MotionEQ.exe --preset "Bass Boost"   switch preset
//!   MotionEQ.exe --toggle | --on | --off EQ on/off
//!   MotionEQ.exe --next-preset | --prev-preset
//!   MotionEQ.exe --import "file.txt"      import an EQ file or preset
//!   MotionEQ.exe --settings               open Settings
//!   MotionEQ.exe --background             start in the tray (sign-in)
//! If MotionEQ is already running, the command goes to that copy.

use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Show,
    Settings,
    Toggle,
    On,
    Off,
    Preset(String),
    NextPreset,
    PrevPreset,
    Import(PathBuf),
    /// Make a playback device Windows' default (full device ID).
    SetDevice(String),
}

impl Command {
    /// One line for the command pipe.
    pub fn to_line(&self) -> String {
        match self {
            Command::Show => "show".into(),
            Command::Settings => "settings".into(),
            Command::Toggle => "toggle".into(),
            Command::On => "on".into(),
            Command::Off => "off".into(),
            Command::Preset(n) => format!("preset\t{n}"),
            Command::NextPreset => "next".into(),
            Command::PrevPreset => "prev".into(),
            Command::Import(p) => format!("import\t{}", p.display()),
            Command::SetDevice(id) => format!("device\t{id}"),
        }
    }

    pub fn from_line(line: &str) -> Option<Command> {
        let (word, arg) = line.trim_end_matches(['\r', '\n']).split_once('\t').unwrap_or((line.trim(), ""));
        Some(match word {
            "show" => Command::Show,
            "settings" => Command::Settings,
            "toggle" => Command::Toggle,
            "on" => Command::On,
            "off" => Command::Off,
            "preset" if !arg.is_empty() => Command::Preset(arg.to_string()),
            "next" => Command::NextPreset,
            "prev" => Command::PrevPreset,
            "import" if !arg.is_empty() => Command::Import(PathBuf::from(arg)),
            "device" if !arg.is_empty() => Command::SetDevice(arg.to_string()),
            _ => return None,
        })
    }
}

/// What the command line asks for.
#[derive(Debug, Default, PartialEq)]
pub struct Launch {
    pub commands: Vec<Command>,
    /// Start in the tray without showing the window.
    pub background: bool,
}

pub fn parse_args(args: &[String]) -> Launch {
    let mut out = Launch::default();
    let mut i = 0;
    while i < args.len() {
        let next = args.get(i + 1).cloned();
        match args[i].as_str() {
            "--background" => out.background = true,
            "--settings" => out.commands.push(Command::Settings),
            "--toggle" => out.commands.push(Command::Toggle),
            "--on" => out.commands.push(Command::On),
            "--off" => out.commands.push(Command::Off),
            "--next-preset" => out.commands.push(Command::NextPreset),
            "--prev-preset" => out.commands.push(Command::PrevPreset),
            "--preset" => {
                if let Some(n) = next {
                    out.commands.push(Command::Preset(n));
                    i += 1;
                }
            }
            "--import" => {
                if let Some(p) = next {
                    out.commands.push(Command::Import(PathBuf::from(p)));
                    i += 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    out
}

/// Commands that are quick actions: run them without showing the window
/// when MotionEQ has to start for them.
pub fn is_quiet(c: &Command) -> bool {
    matches!(c, Command::Toggle | Command::On | Command::Off | Command::Preset(_) | Command::NextPreset | Command::PrevPreset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_round_trip() {
        for c in [
            Command::Show,
            Command::Toggle,
            Command::Preset("Bass Boost".into()),
            Command::Import(PathBuf::from(r"C:\x\HD 650 ParametricEQ.txt")),
            Command::SetDevice("{0.0.0.00000000}.{abc}".into()),
        ] {
            assert_eq!(Command::from_line(&c.to_line()), Some(c));
        }
        assert_eq!(Command::from_line("nonsense"), None);
        assert_eq!(Command::from_line("preset\t"), None);
    }

    #[test]
    fn parses_the_command_line() {
        let a: Vec<String> = ["--preset", "Bass Boost", "--toggle", "--background", "--whatever"].iter().map(|s| s.to_string()).collect();
        let l = parse_args(&a);
        assert_eq!(l.commands, vec![Command::Preset("Bass Boost".into()), Command::Toggle]);
        assert!(l.background);
        assert!(parse_args(&["--preset".to_string()]).commands.is_empty());
    }
}
