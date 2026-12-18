//! Bounded, declarative desktop apps. App definitions and user data have separate histories.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use crate::ast::UnaryOp;
use crate::parser::{parse_bounded_statement, starts_root_call};
use crate::themes::ThemeDefinition;
use crate::Expr;

mod files;
mod snapshot;
pub use files::{FileApp, FILTER_BYTES};

pub const WATCH_ID: &str = "network-watch";
pub const MIXER_ID: &str = "room-mixer";
pub const STOPWATCH_ID: &str = "stopwatch";
pub const LINUX_TOOL_ID: &str = "linux-tool";
pub const MAX_APP_SOURCE: usize = 1024;
const MAX_APPS: usize = 4;
const MAX_UNDO: usize = 4;
const MAX_FADERS: usize = 3;
pub const MAX_LINK_EVENTS: usize = 10;
pub const MAX_APP_SNAPSHOT: usize = 28 * 1024;

pub fn starts_app_command(line: &str) -> bool {
    starts_root_call(line, &["DesktopApp"])
}

#[derive(Clone, Debug)]
pub struct Fader {
    pub key: String,
    pub label: String,
    pub min: i32,
    pub max: i32,
    pub default: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinuxMode {
    Words,
    Uppercase,
    Reverse,
    Program,
}

impl LinuxMode {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "words" => Some(Self::Words),
            "uppercase" => Some(Self::Uppercase),
            "reverse" => Some(Self::Reverse),
            "program" => Some(Self::Program),
            _ => None,
        }
    }

    pub fn arg(self) -> &'static str {
        match self {
            Self::Words => "words",
            Self::Uppercase => "uppercase",
            Self::Reverse => "reverse",
            Self::Program => "program",
        }
    }
}

#[derive(Clone, Debug)]
pub enum AppLayout {
    Mixer {
        title: String,
        faders: Vec<Fader>,
    },
    NetworkWatch {
        title: String,
        downtime: bool,
        offline: Option<ThemeDefinition>,
    },
    Stopwatch {
        title: String,
        elapsed: String,
        buttons: [String; 3],
        recover: bool,
    },
    LinuxTool {
        title: String,
        actions: Vec<(String, LinuxMode)>,
    },
}

impl AppLayout {
    pub fn title(&self) -> &str {
        match self {
            Self::Mixer { title, .. }
            | Self::NetworkWatch { title, .. }
            | Self::Stopwatch { title, .. }
            | Self::LinuxTool { title, .. } => title,
        }
    }

    pub fn faders(&self) -> &[Fader] {
        match self {
            Self::Mixer { faders, .. } => faders,
            Self::NetworkWatch { .. } | Self::Stopwatch { .. } | Self::LinuxTool { .. } => &[],
        }
    }

    pub fn recovers_stopwatch(&self) -> bool {
        matches!(self, Self::Stopwatch { recover: true, .. })
    }

    pub fn offline_theme(&self) -> Option<&ThemeDefinition> {
        match self {
            Self::NetworkWatch { offline, .. } => offline.as_ref(),
            _ => None,
        }
    }

    /// Render only built-in controls and local actions. The model describes the layout.
    pub fn window_source(&self) -> String {
        match self {
            Self::LinuxTool { title, actions } => {
                let buttons = actions.iter().map(|(label, mode)| {
                    format!("Button({label:?}, @RunLinuxText({:?}, $input))", mode.arg())
                }).collect::<Vec<_>>().join(", ");
                format!(
                    "root = Window({title:?}, 550, 374, [input, buttons, status, log])\n\
                     $input = \"\"\n\
                     input = TextField(\"Standard input\", $input)\n\
                     buttons = Buttons([{buttons}, Button(\"Clear input\", @Reset($input))], \"row\")\n\
                     app = Query(\"sys.linux-text\", {{}}, {{}})\n\
                     status = Row([Stat(\"Input length\", @Len($input) + \" characters\"), Stat(\"Linux x86-64\", app.status, app.command)])\n\
                     log = LogView(app.lines, \"Program output\")\n"
                )
            }
            Self::Mixer { title, faders } => {
                let mut source =
                    format!("root = Window({:?}, 476, 288, [device, controls, footer])\n", title);
                let mut controls = Vec::new();
                let mut variables = Vec::new();
                for (i, fader) in faders.iter().enumerate() {
                    let var = format!("${}", fader.key);
                    source.push_str(&format!(
                        "{var} = {}\nfader{i} = Slider({:?}, {}, {}, {var})\n",
                        fader.default, fader.label, fader.min, fader.max
                    ));
                    controls.push(format!("fader{i}"));
                    variables.push(var);
                }
                source.push_str(&format!(
                    "hw = Query(\"sys.hw\", {{}})\n\
                     device = Stat(\"Audio output\", hw.audio_name, hw.ac97 || hw.hda ? \"PCM mixer\" : \"Settings only. PC speaker has no mixer.\")\n\
                     controls = GroupBox(\"Playback\", [{}])\n\
                     footer = Buttons([hw.ac97 || hw.hda ? Button(\"Test tone\", @Syscall(\"audio.play\", {{hz: 440, ms: 250, wave: 0}}), \"primary\") : null, Button(\"Reset faders\", @Reset({}))])\n",
                    controls.join(", "), variables.join(", ")
                ));
                source
            }
            Self::NetworkWatch { title, downtime, offline } => {
                let heading = if *downtime {
                    "Time                 Link     Downtime"
                } else {
                    "Time                 Link"
                };
                let (width, height, rule, trigger) = if let Some(theme) = offline {
                    (
                        578,
                        406,
                        ", rule",
                        format!(
                            "rule = GroupBox(\"Local rule\", [Text({:?})])\n",
                            format!("A link drop opens {}. Reconnecting restores the desktop.", theme.name)
                        ),
                    )
                } else {
                    (526, 332, "", String::new())
                };
                format!(
                    "root = Window({title:?}, {width}, {height}, [current{rule}, history])\n\
                     watch = Query(\"sys.network-watch\", {{downtime: {downtime}}}, {{}})\n\
                     net = Query(\"sys.net\", {{}})\n\
                     current = Row([Stat(\"Link\", watch.status, net.adapter), Stat(\"Received\", net.rx, \"Packets\"), Stat(\"Sent\", net.tx, \"Packets\")])\n\
                     {trigger}\
                     history = GroupBox(\"Last ten transitions\", [LogView(watch.lines, {heading:?})])\n"
                )
            }
            Self::Stopwatch { title, elapsed, buttons: [start, pause, reset], recover } => {
                let (width, height, guard) = if *recover {
                    (506, 260, r#", GroupBox("Process recovery", [Text("Restart from the last checkpoint after a fault."), Text(clock.recovery, "accent"), Button("Test crash", @TestStopwatchFault(), "danger")])"#)
                } else {
                    (412, 170, "")
                };
                format!(
                    "root = Window({title:?}, {width}, {height}, [display, controls{guard}])\n\
                     clock = Query(\"sys.stopwatch\", {{}})\n\
                     display = Row([Stat({elapsed:?}, clock.elapsed, \"min : sec . hundredths\"), Stat(\"Process\", clock.state)])\n\
                     controls = Buttons([Button({start:?}, @NativeStopwatch(1), \"primary\"), Button({pause:?}, @NativeStopwatch(2)), Button({reset:?}, @NativeStopwatch(3))], \"row\")\n"
                )
            }
        }
    }
}

#[derive(Clone, Debug)]
struct Definition {
    layout: AppLayout,
    source: String,
}

#[derive(Debug)]
pub struct AppCommand {
    id: String,
    expected: u32,
    definition: Definition,
}

impl AppCommand {
    pub fn parse(source: &str) -> Result<Self, String> {
        if source.len() > MAX_APP_SOURCE {
            return Err("App definition is too long".into());
        }
        let mut lines = source
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with("//") && !line.starts_with('#'));
        let root = lines.next().ok_or("Missing desktop app")?;
        if !starts_app_command(root) || lines.next().is_some() {
            return Err("Use one DesktopApp command".into());
        }
        let statement = parse_bounded_statement(root)?;
        let Expr::Call { args, .. } = statement.expr else {
            return Err("Expected DesktopApp".into());
        };
        let [Expr::Str(id), Expr::Num(expected), Expr::Call { name, args }] = args.as_slice()
        else {
            return Err("Provide an app ID, revision, and layout".into());
        };
        if !valid_name(id, b'-')
            || matches!(id.as_str(), "system" | "events" | "linux-demo")
            || *expected != f64::from(*expected as u32)
        {
            return Err("Use a lowercase app ID and a non-negative revision".into());
        }
        let layout = match (id.as_str(), name.as_str(), args.as_slice()) {
            (LINUX_TOOL_ID, "LinuxTool", [Expr::Str(title), Expr::Array(items)])
                if valid_label(title) && (1..=3).contains(&items.len()) =>
            {
                let mut actions = Vec::new();
                for item in items {
                    let Expr::Call { name, args } = item else {
                        return Err("Use Tool(label, mode) for each Linux control".into());
                    };
                    let [Expr::Str(label), Expr::Str(mode)] = args.as_slice() else {
                        return Err("Use Tool(label, mode) for each Linux control".into());
                    };
                    let mode = LinuxMode::parse(mode)
                        .ok_or("Choose words, uppercase, reverse, or program")?;
                    if name != "Tool" || !valid_label(label)
                        || actions.iter().any(|(_, existing)| *existing == mode)
                    {
                        return Err("Use unique Linux controls with short labels".into());
                    }
                    actions.push((label.clone(), mode));
                }
                AppLayout::LinuxTool { title: title.clone(), actions }
            }
            (WATCH_ID, "NetworkWatch", [Expr::Str(title), Expr::Bool(downtime), rest @ ..])
                if valid_label(title) =>
            {
                let offline = match rest {
                    [] => None,
                    [Expr::Call { name, args }] if name == "DesktopTheme" => {
                        Some(ThemeDefinition::from_args(args)?)
                    }
                    _ => return Err("An offline workspace needs one DesktopTheme".into()),
                };
                AppLayout::NetworkWatch {
                    title: title.clone(),
                    downtime: *downtime,
                    offline,
                }
            }
            (
                STOPWATCH_ID,
                "Stopwatch",
                [Expr::Str(title), Expr::Str(elapsed), Expr::Str(start), Expr::Str(pause), Expr::Str(reset), rest @ ..],
            ) if [title, elapsed, start, pause, reset]
                .iter()
                .all(|label| valid_label(label)) =>
            {
                let recover = match rest {
                    [] => false,
                    [Expr::Bool(recover)] => *recover,
                    _ => return Err("Stopwatch recovery must be true or false".into()),
                };
                AppLayout::Stopwatch {
                    title: title.clone(),
                    elapsed: elapsed.clone(),
                    buttons: [start.clone(), pause.clone(), reset.clone()],
                    recover,
                }
            }
            (id, "Mixer", [Expr::Str(title), Expr::Array(items)])
                if !matches!(id, WATCH_ID | STOPWATCH_ID | LINUX_TOOL_ID) && valid_label(title) =>
            {
                if !(1..=MAX_FADERS).contains(&items.len()) {
                    return Err("Use one to three faders".into());
                }
                let mut faders = Vec::<Fader>::new();
                for item in items {
                    let fader = parse_fader(item)?;
                    if faders.iter().any(|old| old.key == fader.key) {
                        return Err("Fader keys must be unique".into());
                    }
                    faders.push(fader);
                }
                AppLayout::Mixer {
                    title: title.clone(),
                    faders,
                }
            }
            _ => {
                return Err(
                    "Use Mixer, NetworkWatch, Stopwatch, or LinuxTool with the documented arguments".into(),
                )
            }
        };
        Ok(Self {
            id: id.clone(),
            expected: *expected as u32,
            definition: Definition {
                layout,
                source: root.into(),
            },
        })
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn layout(&self) -> &AppLayout {
        &self.definition.layout
    }
}

fn parse_fader(expr: &Expr) -> Result<Fader, &'static str> {
    let Expr::Call { name, args } = expr else {
        return Err("Use Fader for mixer controls");
    };
    let [Expr::Str(key), Expr::Str(label), min, max, default] = args.as_slice() else {
        return Err("Fader needs a key, label, minimum, maximum, and default");
    };
    if name != "Fader" || key.len() > 16 || !valid_name(key, b'_') || !valid_label(label) {
        return Err("Check the fader key and label");
    }
    let min = small_integer(min)?;
    let max = small_integer(max)?;
    let default = small_integer(default)?;
    if min >= max || !(min..=max).contains(&default) {
        return Err("Fader default is outside its range");
    }
    Ok(Fader {
        key: key.clone(),
        label: label.clone(),
        min,
        max,
        default,
    })
}

fn small_integer(expr: &Expr) -> Result<i32, &'static str> {
    let value = match expr {
        Expr::Num(value) => *value,
        Expr::Unary {
            op: UnaryOp::Neg,
            expr,
        } => match expr.as_ref() {
            Expr::Num(value) => -*value,
            _ => return Err("Use integer fader values"),
        },
        _ => return Err("Use integer fader values"),
    };
    if !(-1000.0..=1000.0).contains(&value) || value != f64::from(value as i32) {
        return Err("Fader values must be integers from -1000 to 1000");
    }
    Ok(value as i32)
}

fn valid_name(name: &str, separator: u8) -> bool {
    (1..=24).contains(&name.len())
        && name.as_bytes()[0].is_ascii_lowercase()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == separator)
}

fn valid_label(label: &str) -> bool {
    !label.trim().is_empty()
        && label.len() <= 32
        && label.bytes().all(|b| b == b' ' || b.is_ascii_graphic())
}

#[derive(Clone)]
pub struct InstalledApp {
    pub id: String,
    pub revision: u32,
    definition: Definition,
    history: Vec<Definition>,
    settings: BTreeMap<String, f64>,
}

impl InstalledApp {
    pub fn layout(&self) -> &AppLayout {
        &self.definition.layout
    }

    pub fn source(&self) -> &str {
        &self.definition.source
    }

    pub fn setting(&self, fader: &Fader) -> f64 {
        self.settings
            .get(&fader.key)
            .copied()
            .unwrap_or(f64::from(fader.default))
            .clamp(f64::from(fader.min), f64::from(fader.max))
    }

    pub fn setting_by_key(&self, key: &str) -> Option<f64> {
        self.layout()
            .faders()
            .iter()
            .find(|fader| fader.key == key)
            .map(|fader| self.setting(fader))
    }

    fn prune_settings(&mut self) {
        let faders = core::iter::once(&self.definition).chain(&self.history);
        self.settings.retain(|key, _| {
            faders
                .clone()
                .any(|d| d.layout.faders().iter().any(|f| f.key == *key))
        });
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkEvent {
    pub time: String,
    pub up: bool,
    pub downtime_seconds: Option<u32>,
}

#[derive(Clone, Default)]
pub struct AppRegistry {
    apps: Vec<InstalledApp>,
    viewers: Vec<FileApp>,
    events: Vec<LinkEvent>,
    generation: u32,
}

impl AppRegistry {
    pub fn entries(&self) -> &[InstalledApp] {
        &self.apps
    }
    pub fn events(&self) -> &[LinkEvent] {
        &self.events
    }
    pub fn generation(&self) -> u32 {
        self.generation
    }

    pub fn get(&self, id: &str) -> Option<&InstalledApp> {
        self.apps.iter().find(|app| app.id == id)
    }

    pub fn check(&self, command: &AppCommand) -> Result<(), String> {
        let revision = self.get(command.id()).map_or(0, |app| app.revision);
        if revision != command.expected {
            return Err(format!(
                "{} is at revision {}, expected {}",
                command.id(),
                revision,
                command.expected
            ));
        }
        if revision == 0 && self.apps.len() == MAX_APPS {
            return Err("Desktop app limit reached".into());
        }
        Ok(())
    }

    fn next_generation(&self) -> Result<u32, &'static str> {
        self.generation
            .checked_add(1)
            .ok_or("App storage revision limit reached")
    }

    pub fn apply(&mut self, command: AppCommand) -> Result<u32, String> {
        self.check(&command)?;
        let revision = self.next_generation()?;
        if let Some(app) = self.apps.iter_mut().find(|app| app.id == command.id) {
            if app.history.len() == MAX_UNDO {
                app.history.remove(0);
            }
            app.history
                .push(core::mem::replace(&mut app.definition, command.definition));
            app.revision = revision;
            app.prune_settings();
        } else {
            self.apps.push(InstalledApp {
                id: command.id,
                revision,
                definition: command.definition,
                history: Vec::new(),
                settings: BTreeMap::new(),
            });
        }
        self.generation = revision;
        Ok(revision)
    }

    pub fn undo(&mut self, id: &str) -> Result<u32, &'static str> {
        let revision = self.next_generation()?;
        let app = self
            .apps
            .iter_mut()
            .find(|app| app.id == id)
            .ok_or("App is not installed")?;
        app.definition = app.history.pop().ok_or("No earlier app layout")?;
        app.revision = revision;
        app.prune_settings();
        self.generation = revision;
        Ok(revision)
    }

    pub fn remove(&mut self, id: &str) -> Result<(), &'static str> {
        let index = self
            .apps
            .iter()
            .position(|app| app.id == id)
            .ok_or("App is not installed")?;
        self.generation = self.next_generation()?;
        self.apps.remove(index);
        if id == WATCH_ID {
            self.events.clear();
        }
        Ok(())
    }

    pub fn set_settings(&mut self, id: &str, values: &[(String, f64)]) -> Result<(), &'static str> {
        let generation = self.next_generation()?;
        let app = self
            .apps
            .iter_mut()
            .find(|app| app.id == id)
            .ok_or("App is not installed")?;
        let mut changed = false;
        for (key, value) in values {
            if let Some(fader) = app.layout().faders().iter().find(|fader| fader.key == *key) {
                if value.is_finite() {
                    let value = value.clamp(f64::from(fader.min), f64::from(fader.max));
                    if app.setting(fader) != value {
                        app.settings.insert(key.clone(), value);
                        changed = true;
                    }
                }
            }
        }
        if changed {
            self.generation = generation;
        }
        Ok(())
    }

    pub fn record(&mut self, event: LinkEvent) -> Result<(), &'static str> {
        if self.get(WATCH_ID).is_none() {
            return Err("Network Watch is not installed");
        }
        if !valid_label(&event.time) || (event.downtime_seconds.is_some() && !event.up) {
            return Err("Invalid link event");
        }
        self.generation = self.next_generation()?;
        if self.events.len() == MAX_LINK_EVENTS {
            self.events.remove(0);
        }
        self.events.push(event);
        Ok(())
    }
}

/// Debounce link polling. The first stable reading of each boot is a baseline.
#[derive(Clone, Default)]
pub struct LinkTracker {
    candidate: Option<bool>,
    stable: Option<bool>,
    down_since: Option<u64>,
}

impl LinkTracker {
    pub fn status(&self) -> Option<bool> {
        self.stable
    }

    pub fn observe(&mut self, link: Option<bool>, seconds: u64) -> Option<(bool, Option<u32>)> {
        let Some(up) = link else {
            *self = Self::default();
            return None;
        };
        if self.candidate.replace(up) != Some(up) {
            return None;
        }
        let before = self.stable.replace(up)?;
        if before == up {
            return None;
        }
        if up {
            let duration = self
                .down_since
                .take()
                .map(|before| seconds.saturating_sub(before).min(u64::from(u32::MAX)) as u32);
            Some((true, duration))
        } else {
            self.down_since = Some(seconds);
            Some((false, None))
        }
    }
}
