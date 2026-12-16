//! Limits apply to the whole response, including replacements of a statement.
use crate::{Expr, Program, Runtime, Value};
use core::fmt;

pub const MAX_SOURCE_BYTES: usize = 32 * 1024;
pub const MAX_STATEMENTS: usize = 256;
pub const MAX_DEPTH: usize = 24;
pub const MAX_NODES: usize = 2048;
pub const MAX_TOKENS_PER_STATEMENT: usize = 512;
pub const MAX_EXPANDED_BYTES: usize = 128 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorCode {
    UnterminatedStatement,
    UnexpectedToken,
    UnknownComponent,
    WrongArity,
    UnknownAction,
    BudgetExceeded,
    NoRoot,
}

impl ErrorCode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UnterminatedStatement => "unterminated-statement",
            Self::UnexpectedToken => "unexpected-token",
            Self::UnknownComponent => "unknown-component",
            Self::WrongArity => "wrong-arity",
            Self::UnknownAction => "unknown-action",
            Self::BudgetExceeded => "budget-exceeded",
            Self::NoRoot => "no-root",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub code: ErrorCode,
    /// Zero-based byte offset of the statement, or the first byte over budget.
    pub offset: usize,
    pub message: &'static str,
}

impl Diagnostic {
    pub fn new(code: ErrorCode, message: &'static str) -> Self {
        Self {
            code,
            offset: 0,
            message,
        }
    }
    pub fn at(self, offset: usize) -> Self {
        Self { offset, ..self }
    }
    pub fn budget(message: &'static str) -> Self {
        Self::new(ErrorCode::BudgetExceeded, message)
    }
    pub(crate) fn syntax(message: &'static str) -> Self {
        Self::new(ErrorCode::UnexpectedToken, message)
    }
}
impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} @byte {}: {}",
            self.code.as_str(),
            self.offset,
            self.message
        )
    }
}

// Positional contracts for the built-in renderer, host queries and actions.
// Restricted proposal dialects use their own validators, not this library.
fn check_call(name: &str, argc: usize, action: bool) -> Result<(), Diagnostic> {
    let range = if action {
        match name {
            "Set" | "RunLinuxText" => 2..=2,
            "PinApp" | "InstallApp" => 0..=1,
            "Reset" => 1..=MAX_NODES,
            "NativeStopwatch" | "Run" | "ToAssistant" => 1..=1,
            "Syscall" => 1..=2,
            "TestStopwatchFault" | "CloseWindow" => 0..=0,
            _ => {
                return Err(Diagnostic::new(
                    ErrorCode::UnknownAction,
                    "unsupported action",
                ))
            }
        }
    } else {
        match name {
            "Divider" => 0..=0,
            "Window" | "Slider" => 4..=4,
            "GroupBox" | "TextField" | "Toggle" | "Switch" | "Col" | "FsWrite" => 2..=2,
            "Callout" | "Progress" | "TabItem" | "KernelModule" => 3..=3,
            "Sparkline" | "Table" | "Action" => 1..=1,
            "Stat" | "Button" | "SyscallDef" => 2..=3,
            "BarChart" => 2..=6,
            "Canvas" => 3..=4,
            "Input" => 1..=5,
            "Theme" => 1..=4,
            "Query" => 1..=4,
            "LogView" | "Mutation" | "KernelTask" | "Form" | "FormControl" => 1..=3,
            "KernelPatch" | "HardwareDriver" | "Header" | "CardHeader" | "Text" | "TextContent"
            | "Badge" | "Stack" | "Row" | "Column" | "Card" | "Buttons" | "Tabs" => 1..=2,
            _ => {
                return Err(Diagnostic::new(
                    ErrorCode::UnknownComponent,
                    "unsupported component",
                ))
            }
        }
    };
    if !range.contains(&argc) {
        return Err(Diagnostic::new(
            ErrorCode::WrongArity,
            "wrong argument count",
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Budget {
    nodes: usize,
    bytes: usize,
}

impl Budget {
    fn charge(&mut self, depth: usize) -> Result<(), Diagnostic> {
        if depth > MAX_DEPTH {
            return Err(Diagnostic::budget("expression too deep"));
        }
        self.nodes += 1;
        if self.nodes > MAX_NODES {
            return Err(Diagnostic::budget("too many expression nodes"));
        }
        Ok(())
    }

    pub(crate) fn text(&mut self, s: &str) -> Result<(), Diagnostic> {
        self.bytes = self.bytes.saturating_add(s.len());
        if self.bytes > MAX_EXPANDED_BYTES {
            return Err(Diagnostic::budget("expanded text too large"));
        }
        Ok(())
    }

    // Variables can grow through actions even when the source never changes.
    pub(crate) fn value(&mut self, value: &Value, depth: usize) -> Result<(), Diagnostic> {
        self.charge(depth)?;
        match value {
            Value::Str(s) => self.text(s)?,
            Value::Object(items) => {
                for (key, item) in items {
                    self.text(key)?;
                    self.value(item, depth + 1)?;
                }
            }
            Value::Array(items) => {
                for item in items {
                    self.value(item, depth + 1)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    // Without a program, count syntax once. Before evaluating, walk references
    // per occurrence so shared subtrees and cycles cannot bypass the limits.
    pub fn visit(
        &mut self,
        expr: &Expr,
        depth: usize,
        program: Option<(&Program, &Runtime)>,
    ) -> Result<(), Diagnostic> {
        self.charge(depth)?;
        let children = match expr {
            Expr::Call { name, args } => {
                check_call(name, args.len(), false)?;
                args
            }
            Expr::Action(a) => {
                check_call(&a.name, a.args.len(), true)?;
                &a.args
            }
            Expr::Array(items) => items,
            Expr::Ident(name) | Expr::Var(name) => {
                if let Some((p, runtime)) = program {
                    let var = matches!(expr, Expr::Var(_));
                    if !var {
                        // A reference can expand a cached snapshot on each occurrence.
                        if let Some(state) = runtime.tool_state(name) {
                            if let Some(data) = &state.data {
                                self.value(data, depth + 1)?;
                            }
                            if let Some(error) = &state.error {
                                self.text(error)?;
                            }
                        }
                    }
                    if var {
                        if let Some(value) = runtime.vars.get(name) {
                            return self.value(value, depth);
                        }
                    }
                    if let Some(s) = p
                        .statements
                        .iter()
                        .find(|s| s.is_var == var && s.name == *name)
                    {
                        self.visit(&s.expr, depth + 1, program)?;
                    }
                }
                return Ok(());
            }
            Expr::Str(s) => return self.text(s),
            Expr::Object(fields) => {
                for (key, e) in fields {
                    self.text(key)?;
                    self.visit(e, depth + 1, program)?;
                }
                return Ok(());
            }
            Expr::Unary { expr, .. } | Expr::Member { object: expr, .. } => {
                return self.visit(expr, depth + 1, program)
            }
            Expr::Index {
                object: left,
                index: right,
            }
            | Expr::Binary { left, right, .. } => {
                self.visit(left, depth + 1, program)?;
                return self.visit(right, depth + 1, program);
            }
            Expr::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                self.visit(cond, depth + 1, program)?;
                self.visit(then_expr, depth + 1, program)?;
                return self.visit(else_expr, depth + 1, program);
            }
            Expr::Null | Expr::Num(_) | Expr::Bool(_) => return Ok(()),
        };
        for child in children {
            self.visit(child, depth + 1, program)?;
        }
        Ok(())
    }
}

pub(crate) fn preflight(p: &Program, runtime: &Runtime) -> Result<Budget, Diagnostic> {
    let mut budget = Budget::default();
    // A default with no references still occupies memory across frames.
    // Bound retained values separately from per-expression expansion.
    let mut retained = Budget::default();
    let mut bytes = 0usize;
    for (index, stmt) in p.statements.iter().enumerate() {
        bytes = bytes.saturating_add(stmt.source_len);
        if index >= MAX_STATEMENTS || bytes > MAX_SOURCE_BYTES {
            return Err(Diagnostic::budget("program too large").at(stmt.offset));
        }
        if let Some(state) = runtime.tool_state(&stmt.name).filter(|_| !stmt.is_var) {
            if let Some(value) = &state.data {
                retained.value(value, 1).map_err(|e| e.at(stmt.offset))?;
            }
            if let Some(error) = &state.error {
                retained.text(error).map_err(|e| e.at(stmt.offset))?;
            }
        }
        if stmt.is_var {
            if let Some(value) = runtime.defaults.get(&stmt.name) {
                retained.value(value, 1).map_err(|e| e.at(stmt.offset))?;
            }
        }
        budget
            .visit(&stmt.expr, 1, Some((p, runtime)))
            .map_err(|e| e.at(stmt.offset))?;
    }
    Ok(budget)
}
