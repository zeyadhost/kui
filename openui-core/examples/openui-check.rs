use openui_core::apps::{starts_app_command, AppCommand};
use openui_core::desktop_setup::DesktopSetup;
use openui_core::system_change::SystemChange;
use openui_core::themes::{starts_theme_command, ThemeDefinition};
use openui_core::viewer::Viewer;
use openui_core::widgets::{starts_widget_command, WidgetCommand};
use openui_core::StreamingParser;
use std::env;
use std::fs;
use std::process;

struct Validation {
    kind: &'static str,
}

fn first_code_line(source: &str) -> Option<&str> {
    source
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with("//") && !line.starts_with('#'))
}

fn starts_root_call(line: &str, name: &str) -> bool {
    let Some((target, expr)) = line.split_once('=') else {
        return false;
    };
    target.trim() == "root"
        && expr
            .trim_start()
            .split(|c: char| c == '(' || c.is_whitespace())
            .next()
            == Some(name)
}

fn validate_program(source: &str) -> Result<Validation, String> {
    let mut parser = StreamingParser::new();
    parser
        .push_chunk(source)
        .and_then(|_| parser.finish())
        .map_err(|error| error.to_string())?;
    Ok(Validation { kind: "program" })
}

fn validate(source: &str) -> Result<Validation, String> {
    let Some(line) = first_code_line(source) else {
        return Err("missing an OpenUI statement".into());
    };
    if DesktopSetup::starts(line) {
        return DesktopSetup::parse(source).map(|_| Validation {
            kind: "desktop setup",
        });
    }
    if starts_app_command(line) {
        return AppCommand::parse(source).map(|_| Validation {
            kind: "desktop app",
        });
    }
    if starts_widget_command(line) {
        return WidgetCommand::parse(source).map(|_| Validation {
            kind: "taskbar widget",
        });
    }
    if starts_theme_command(line) {
        return ThemeDefinition::parse(source).map(|_| Validation {
            kind: "desktop theme",
        });
    }
    if SystemChange::starts(line) {
        return SystemChange::parse(source).map(|_| Validation {
            kind: "system change",
        });
    }
    if starts_root_call(line, "FileViewer") {
        return Viewer::parse(source).map(|_| Validation {
            kind: "file viewer",
        });
    }
    validate_program(source)
}

fn usage(program: &str) {
    eprintln!("usage: {program} FILE.oui [FILE.oui ...]");
    eprintln!("validate complete kui OpenUI programs and restricted desktop commands");
}

fn main() {
    let mut args = env::args().skip(1);
    let Some(first) = args.next() else {
        usage(&env::args().next().unwrap_or_else(|| "openui-check".into()));
        process::exit(2);
    };
    if args.len() == 0 && matches!(first.as_str(), "--help" | "-h") {
        usage("openui-check");
        return;
    }
    let paths = std::iter::once(first).chain(args);
    let mut validation_failed = false;
    let mut io_failed = false;
    for name in paths {
        match fs::read_to_string(&name) {
            Ok(source) => match validate(&source) {
                Ok(validation) => println!("{name}: ok ({})", validation.kind),
                Err(error) => {
                    validation_failed = true;
                    eprintln!("{name}: error: {error}");
                }
            },
            Err(error) => {
                io_failed = true;
                eprintln!("{name}: error: {error}");
            }
        }
    }
    process::exit(if io_failed {
        2
    } else if validation_failed {
        1
    } else {
        0
    });
}

#[cfg(test)]
mod tests {
    use super::validate;

    #[test]
    fn accepts_complete_programs() {
        assert_eq!(validate(r#"root = Text("ok")"#).unwrap().kind, "program");
        let patch = r#"root = KernelPatch([win], "Install a small window")
win = Window("Small", 120, 80, [])"#;
        assert_eq!(validate(patch).unwrap().kind, "program");
    }

    #[test]
    fn accepts_restricted_desktop_dialects() {
        let widget = r#"root = TaskbarWidget("clock", 0, "Clock", clock.time)
clock = Query("sys.rtc", {}, {time: "--"})"#;
        assert_eq!(validate(widget).unwrap().kind, "taskbar widget");

        let theme = r##"root = DesktopTheme("Pine", "#547180", "#D5D1C8", "#254F3E", "#151815")"##;
        assert_eq!(validate(theme).unwrap().kind, "desktop theme");

        let viewer = r#"root = FileViewer("Log search", Lines(), [Search(), ErrorsOnly()])"#;
        assert_eq!(validate(viewer).unwrap().kind, "file viewer");

        let app = r#"root = DesktopApp("stopwatch", 0, Stopwatch("Stopwatch", "Elapsed", "Start", "Pause", "Reset"))"#;
        assert_eq!(validate(app).unwrap().kind, "desktop app");

        let change = r#"root = SystemChange("timer", 100)"#;
        assert_eq!(validate(change).unwrap().kind, "system change");
    }

    #[test]
    fn accepts_a_desktop_setup() {
        let setup = r##"root = DesktopSetup("Audio Workspace")
theme = DesktopTheme("Dusk", "#292740", "#38364D", "#644779", "#F3EFF5")
app = DesktopApp("room-mixer", 0, Mixer("Room Mixer", [Fader("level", "Level", 0, 100, 25)]))
widget = TaskbarWidget("activity", 0, "RX", net.rx)
net = Query("sys.net", {}, {rx: 0})"##;
        assert_eq!(validate(setup).unwrap().kind, "desktop setup");
    }

    #[test]
    fn rejects_invalid_input() {
        assert!(validate("").is_err());
        assert!(validate(r#"root = Invented()"#).is_err());
        assert!(validate(r#"x = Text("helper")"#).is_err());
        assert!(validate(r#"root = Text("cut"#).is_err());
        assert!(validate(r#"root = FileViewer("Bad", Wrong(), [])"#).is_err());
    }
}
