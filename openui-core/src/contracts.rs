//! Positional contracts for kui's built-in library. Restricted proposal
//! dialects have their own validators. The prefix of each signature is required.
use crate::{eval::UiProp, Diagnostic, ErrorCode, Expr, Value};

#[derive(Clone, Copy)]
pub(crate) enum Slot {
    Text,
    Display,
    Number,
    Boolean,
    Numbers,
    Cells,
    Children,
    Child,
    Action,
    Any,
}

pub(crate) struct Contract {
    required: usize,
    pub slots: &'static [Slot],
}

pub(crate) fn component(name: &str) -> Result<Contract, Diagnostic> {
    use Slot::*;
    let (required, slots): (_, &'static [Slot]) = match name {
        "Window" => (4, &[Text, Number, Number, Children]),
        "Stack" | "Column" | "Row" | "Card" | "Buttons" | "Tabs" => (1, &[Children, Text]),
        "GroupBox" => (2, &[Display, Children]),
        "Header" | "CardHeader" => (1, &[Display, Display]),
        "Text" | "TextContent" | "Badge" => (1, &[Display, Text]),
        "Stat" => (2, &[Display, Display, Display]),
        "Callout" => (3, &[Text, Display, Display]),
        "Divider" => (0, &[]),
        "Progress" => (3, &[Display, Number, Number]),
        "TextField" => (2, &[Display, Display]),
        "Button" => (2, &[Display, Action, Text]),
        "Slider" => (4, &[Display, Number, Number, Number]),
        "Toggle" | "Switch" => (2, &[Display, Boolean]),
        "BarChart" => (2, &[Cells, Numbers, Any, Any, Any, Number]),
        "Sparkline" => (1, &[Numbers]),
        "Table" => (1, &[Children]),
        "Col" => (2, &[Display, Cells]),
        "TabItem" => (3, &[Display, Display, Children]),
        "Canvas" => (3, &[Text, Number, Number, Number]),
        "LogView" => (1, &[Cells, Text, Cells]),
        "Form" => (2, &[Text, Child, Children]),
        "FormControl" => (2, &[Display, Child, Any]),
        "Input" => (1, &[Text, Text, Any, Any, Display]),
        "KernelPatch" => (1, &[Children, Text]),
        "HardwareDriver" => (1, &[Text, Any]),
        "KernelModule" => (3, &[Text, Text, Text]),
        "SyscallDef" => (2, &[Text, Text, Text]),
        "KernelTask" => (1, &[Text, Number, Text]),
        "FsWrite" => (2, &[Text, Text]),
        "Theme" => (1, &[Text, Text, Text, Text]),
        "Query" => (1, &[Text, Any, Any, Number]),
        "Mutation" => (1, &[Text, Any, Any]),
        "Action" => (1, &[Any]),
        _ => {
            return Err(Diagnostic::new(
                ErrorCode::UnknownComponent,
                "unsupported component",
            ))
        }
    };
    Ok(Contract { required, slots })
}

impl Contract {
    pub fn check_args(&self, args: &[Expr]) -> Result<(), Diagnostic> {
        if !(self.required..=self.slots.len()).contains(&args.len())
            || args
                .iter()
                .take(self.required)
                .any(|arg| matches!(arg, Expr::Null))
        {
            return Err(Diagnostic::new(
                ErrorCode::WrongArity,
                "missing or extra component argument",
            ));
        }
        Ok(())
    }

    pub fn check_prop(&self, index: usize, prop: &UiProp) -> Result<(), Diagnostic> {
        use Slot::*;
        let value = match prop {
            UiProp::Val(value) | UiProp::VarBinding(_, value) => Some(value),
            _ => None,
        };
        if index >= self.required && matches!(value, Some(Value::Null)) {
            return Ok(());
        }
        // Preflight already checked arity. Display slots intentionally include
        // numbers and booleans, as in the built-in live hardware dashboard.
        let scalar = |v: &Value| matches!(v, Value::Str(_) | Value::Bool(_) | Value::Num(_));
        let number = |v: &Value| matches!(v, Value::Num(n) if n.is_finite());
        let message = match self.slots.get(index) {
            Some(Text) if !matches!(value, Some(Value::Str(_))) => "expected text",
            Some(Display) if !value.is_some_and(scalar) => "expected a display scalar",
            Some(Number) if !value.is_some_and(number) => "expected a finite number",
            Some(Boolean) if !matches!(value, Some(Value::Bool(_))) => "expected a boolean",
            Some(Numbers) if !matches!(value, Some(Value::Array(a)) if a.iter().all(number)) => {
                "expected a numeric list"
            }
            Some(Cells) if !matches!(value, Some(Value::Array(a)) if a.iter().all(scalar)) => {
                "expected a list of display scalars"
            }
            Some(Children) if !matches!(prop, UiProp::Node(_) | UiProp::Nodes(_)) => {
                "expected child components"
            }
            Some(Child) if !matches!(prop, UiProp::Node(_)) => "expected one component",
            Some(Action) if !matches!(prop, UiProp::Action(a) if !a.is_empty()) => {
                "expected an action"
            }
            _ => return Ok(()),
        };
        Err(Diagnostic::syntax(message))
    }
}
