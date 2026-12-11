//! One reviewable OpenUI proposal for a theme, an installed app, and a widget.

use alloc::{format, string::String};

use crate::apps::{AppCommand, MAX_APP_SOURCE};
use crate::parser::{parse_bounded_statement, starts_root_call};
use crate::themes::{ThemeDefinition, MAX_THEME_SOURCE};
use crate::widgets::{WidgetCommand, MAX_WIDGET_SOURCE};
use crate::Expr;

pub const MAX_SETUP_SOURCE: usize = 128 + MAX_THEME_SOURCE + MAX_APP_SOURCE + MAX_WIDGET_SOURCE;
pub const MAX_SETUP_NAME: usize = 32;

pub struct DesktopSetup {
    pub name: String,
    pub theme: ThemeDefinition,
    pub app: AppCommand,
    pub widget: WidgetCommand,
}

impl DesktopSetup {
    pub fn starts(line: &str) -> bool {
        starts_root_call(line, &["DesktopSetup"])
    }

    pub fn parse(source: &str) -> Result<Self, String> {
        if source.len() > MAX_SETUP_SOURCE {
            return Err("Desktop setup is too long".into());
        }
        let mut lines = source
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with("//") && !line.starts_with('#'));
        let head = lines
            .next()
            .filter(|line| Self::starts(line))
            .ok_or("Start with a DesktopSetup root")?;
        let Expr::Call { args, .. } = parse_bounded_statement(head)?.expr else {
            return Err("Expected a setup name".into());
        };
        let [Expr::Str(name)] = args.as_slice() else {
            return Err("Expected a setup name".into());
        };
        let name = name.trim();
        if name.is_empty()
            || name.len() > MAX_SETUP_NAME
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_graphic() || byte == b' ')
        {
            return Err("Use a plain ASCII setup name up to 32 characters".into());
        }
        let theme = ThemeDefinition::parse(&component(lines.next(), "theme", "DesktopTheme")?)?;
        let app = AppCommand::parse(&component(lines.next(), "app", "DesktopApp")?)?;
        let mut widget = component(lines.next(), "widget", "TaskbarWidget")?;
        for line in lines {
            widget.push('\n');
            widget.push_str(line);
        }
        Ok(Self {
            name: name.into(),
            theme,
            app,
            widget: WidgetCommand::parse(&widget)?,
        })
    }
}

fn component(line: Option<&str>, binding: &str, call: &str) -> Result<String, String> {
    if let Some((target, expr)) = line.and_then(|line| line.split_once('=')) {
        if target.trim() == binding {
            let root = format!("root = {}", expr.trim());
            if starts_root_call(&root, &[call]) {
                return Ok(root);
            }
        }
    }
    Err(format!("Expected {binding} = {call}(...)"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SETUP: &str = r##"root = DesktopSetup("Audio Workspace")
theme = DesktopTheme("Dusk", "#292740", "#38364D", "#644779", "#F3EFF5")
app = DesktopApp("room-mixer", 0, Mixer("Room Mixer", [Fader("level", "Level", 0, 100, 25)]))
widget = TaskbarWidget("activity", 0, "RX", net.rx)
net = Query("sys.net", {}, {rx: 0})"##;

    #[test]
    fn accepts_all_three_components_and_only_read_only_bindings() {
        let setup = DesktopSetup::parse(SETUP).unwrap();
        assert_eq!(setup.theme.name, "Dusk");
        assert_eq!(setup.app.id(), "room-mixer");
        assert_eq!(setup.widget.id(), "activity");
        assert!(DesktopSetup::parse(SETUP.split("\nwidget").next().unwrap()).is_err());
        assert!(DesktopSetup::parse(&SETUP.replace("TaskbarWidget", "UndoWidget")).is_err());
        assert!(
            DesktopSetup::parse(&format!("{SETUP}\nextra = KernelPatch([], \"Extra\")")).is_err()
        );
    }
}
