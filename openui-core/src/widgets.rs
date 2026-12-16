//! Read-only OpenUI definitions that can be installed in the taskbar.

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::parser::{parse_bounded_statement, starts_root_call};
use crate::{Expr, KernelHost, Program, Runtime, Value};

mod snapshot;

pub use snapshot::MAX_WIDGET_SNAPSHOT;

pub const MAX_WIDGET_SOURCE: usize = 2048;
const MAX_WIDGETS: usize = 3;
const MAX_UNDO: usize = 4;

pub fn starts_widget_command(line: &str) -> bool {
    starts_root_call(line, &["TaskbarWidget", "UndoWidget"])
}

#[derive(Clone)]
struct Definition {
    source: String,
    label: String,
    value: Expr,
    bindings: Program,
    fields: Vec<(String, String)>,
}

impl Definition {
    fn validate_and_sample(&self, host: &mut dyn KernelHost) -> Result<String, String> {
        let runtime = Runtime::sampled();
        for (alias, field) in &self.fields {
            let binding = self.bindings.find(alias).expect("validated widget binding");
            let object = runtime.evaluate_value(&binding.expr, &self.bindings, host).map_err(|e| format!("{e}"))?;
            if !is_scalar(&object.get_field(field)) {
                return Err(format!("No scalar field {}.{}", alias, field));
            }
        }
        self.sample(host)
    }

    fn sample(&self, host: &mut dyn KernelHost) -> Result<String, String> {
        let value = Runtime::sampled().evaluate_value(&self.value, &self.bindings, host).map_err(|e| format!("{e}"))?;
        if !is_scalar(&value) {
            return Err("Widget value needs text, a number, or a boolean".into());
        }
        Ok(value
            .to_display_string()
            .chars()
            .filter(|c| !c.is_control())
            .take(36)
            .collect())
    }
}

pub struct WidgetCommand {
    id: String,
    expected: u32,
    definition: Option<Definition>,
}

impl WidgetCommand {
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn parse(source: &str) -> Result<Self, String> {
        if source.len() > MAX_WIDGET_SOURCE {
            return Err("Widget definition is too long".into());
        }
        let mut lines = source
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with("//") && !line.starts_with('#'));
        let line = lines.next().ok_or("Missing widget command")?;
        if !starts_widget_command(line) {
            return Err("Start with a TaskbarWidget or UndoWidget root".into());
        }
        let root = parse_bounded_statement(line)?;
        let Expr::Call { name, args } = root.expr else {
            return Err("Expected a widget command".into());
        };
        let (id, expected, content) = match (name.as_str(), args.as_slice()) {
            ("TaskbarWidget", [Expr::Str(id), Expr::Num(revision), Expr::Str(label), value]) => {
                (id, *revision, Some((label, value)))
            }
            ("UndoWidget", [Expr::Str(id), Expr::Num(revision)]) => (id, *revision, None),
            _ => return Err("Check the widget command arguments".into()),
        };
        if !valid_id(id) {
            return Err("Use a widget ID such as network-meter".into());
        }
        if expected != f64::from(expected as u32) {
            return Err("Use a non-negative integer revision".into());
        }
        let mut bindings = Program::default();
        for line in lines {
            let binding = parse_bounded_statement(line)?;
            if content.is_none()
                || bindings.statements.len() == 4
                || binding.is_var
                || binding.name == "root"
                || bindings.find(&binding.name).is_some()
                || !is_read_only_query(&binding.expr)
            {
                return Err("Widget definitions allow up to four read-only Query bindings".into());
            }
            bindings.statements.push(binding);
        }
        let definition = if let Some((label, value)) = content {
            if label.trim().is_empty()
                || label.chars().count() > 18
                || label.chars().any(char::is_control)
            {
                return Err("Use a widget label between 1 and 18 characters".into());
            }
            let mut fields = Vec::new();
            if !collect_fields(value, &bindings, &mut fields, 0) {
                return Err("Use a scalar value or a field from a read-only query".into());
            }
            Some(Definition {
                source: source.into(),
                label: label.clone(),
                value: value.clone(),
                bindings,
                fields,
            })
        } else {
            None
        };
        Ok(Self {
            id: id.clone(),
            expected: expected as u32,
            definition,
        })
    }

    pub fn preview(&self, host: &mut dyn KernelHost) -> Result<String, String> {
        match &self.definition {
            Some(definition) => Ok(format!(
                "{}: {}",
                definition.label,
                definition.validate_and_sample(host)?
            )),
            None => Ok(format!("Undo last change to {}", self.id)),
        }
    }
}

fn valid_id(id: &str) -> bool {
    (1..=24).contains(&id.len())
        && id.as_bytes()[0].is_ascii_lowercase()
        && id
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

fn is_read_only_query(expr: &Expr) -> bool {
    let Expr::Call { name, args } = expr else {
        return false;
    };
    let [Expr::Str(source), Expr::Object(params), Expr::Object(fallback)] = args.as_slice() else {
        return false;
    };
    name == "Query"
        && matches!(
            source.as_str(),
            "sys.mem" | "sys.net" | "sys.info" | "sys.rtc" | "sys.hw"
        )
        && params.is_empty()
        && fallback
            .iter()
            .all(|(_, value)| matches!(value, Expr::Str(_) | Expr::Num(_) | Expr::Bool(_)))
}

fn is_scalar(value: &Value) -> bool {
    matches!(value, Value::Str(_) | Value::Num(_) | Value::Bool(_))
}

fn collect_fields(
    expr: &Expr,
    bindings: &Program,
    fields: &mut Vec<(String, String)>,
    depth: usize,
) -> bool {
    if depth == 8 {
        return false;
    }
    let mut nested = |expr| collect_fields(expr, bindings, fields, depth + 1);
    match expr {
        Expr::Str(_) | Expr::Num(_) | Expr::Bool(_) => true,
        Expr::Member { object, field } => match object.as_ref() {
            Expr::Ident(name) if bindings.find(name).is_some() => {
                fields.push((name.clone(), field.clone()));
                true
            }
            _ => false,
        },
        Expr::Unary { expr, .. } => nested(expr.as_ref()),
        Expr::Binary { left, right, .. } => nested(left.as_ref()) && nested(right.as_ref()),
        Expr::Ternary {
            cond,
            then_expr,
            else_expr,
        } => nested(cond.as_ref()) && nested(then_expr.as_ref()) && nested(else_expr.as_ref()),
        _ => false,
    }
}

#[derive(Clone)]
pub struct InstalledWidget {
    pub id: String,
    pub revision: u32,
    pub value: String,
    definition: Definition,
    history: Vec<Option<Definition>>,
}

impl InstalledWidget {
    pub fn label(&self) -> &str {
        &self.definition.label
    }
}

#[derive(Clone, Default)]
pub struct WidgetRegistry {
    entries: Vec<InstalledWidget>,
    last_revision: u32,
}

impl WidgetRegistry {
    pub fn entries(&self) -> &[InstalledWidget] {
        &self.entries
    }

    pub fn generation(&self) -> u32 {
        self.last_revision
    }

    pub fn undo_command(&self, id: &str) -> Result<WidgetCommand, String> {
        let widget = self
            .entries
            .iter()
            .find(|widget| widget.id == id)
            .ok_or_else(|| format!("No installed widget named {}", id))?;
        Ok(WidgetCommand {
            id: widget.id.clone(),
            expected: widget.revision,
            definition: None,
        })
    }

    pub fn refresh(&mut self, host: &mut dyn KernelHost) {
        for widget in &mut self.entries {
            widget.value = widget
                .definition
                .sample(host)
                .unwrap_or_else(|_| "--".into());
        }
    }

    pub fn apply(
        &mut self,
        command: WidgetCommand,
        host: &mut dyn KernelHost,
    ) -> Result<String, String> {
        let index = self.check(&command)?;
        let WidgetCommand {
            id,
            definition,
            ..
        } = command;
        let revision = self
            .last_revision
            .checked_add(1)
            .ok_or("Widget revision limit reached")?;
        let status = match (index, definition) {
            (None, Some(definition)) => {
                let value = definition.validate_and_sample(host)?;
                let status = format!("Installed {} (r{})", id, revision);
                self.entries.push(InstalledWidget {
                    id,
                    revision,
                    value,
                    definition,
                    history: vec![None],
                });
                status
            }
            (Some(index), Some(definition)) => {
                let value = definition.validate_and_sample(host)?;
                let widget = &mut self.entries[index];
                if widget.history.len() == MAX_UNDO {
                    widget.history.remove(0);
                }
                widget
                    .history
                    .push(Some(core::mem::replace(&mut widget.definition, definition)));
                widget.value = value;
                widget.revision = revision;
                format!("Updated {} (r{})", id, revision)
            }
            (Some(index), None) => {
                let widget = &mut self.entries[index];
                match widget.history.last().ok_or("No earlier widget revision")? {
                    Some(previous) => {
                        widget.value = previous.sample(host)?;
                        widget.definition = widget.history.pop().flatten().unwrap();
                        widget.revision = revision;
                        format!("Restored {} (r{})", id, revision)
                    }
                    None => {
                        self.entries.remove(index);
                        format!("Removed {}", id)
                    }
                }
            }
            (None, None) => return Err(format!("No installed widget named {}", id)),
        };
        self.last_revision = revision;
        Ok(status)
    }

    pub fn check_install(&self, command: &WidgetCommand) -> Result<bool, String> {
        if command.definition.is_none() {
            return Err("Expected a widget install or update".into());
        }
        self.check(command).map(|index| index.is_some())
    }

    fn check(&self, command: &WidgetCommand) -> Result<Option<usize>, String> {
        let index = self.entries.iter().position(|widget| widget.id == command.id);
        let current = index.map_or(0, |i| self.entries[i].revision);
        if command.expected != current {
            return Err(format!(
                "{} is at revision {}, expected {}",
                command.id, current, command.expected
            ));
        }
        if index.is_none() && command.definition.is_some() && self.entries.len() == MAX_WIDGETS {
            return Err("Taskbar already has three widgets".into());
        }
        Ok(index)
    }
}
