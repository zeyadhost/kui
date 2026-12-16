use alloc::collections::BTreeMap;
use alloc::collections::BTreeSet;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::ast::{ActionExpr, BinaryOp, Expr, Program, UnaryOp};
use crate::diagnostic::{preflight, Budget, Diagnostic};
use crate::value::Value;

// Host values do not exist during AST preflight. Charge them against the
// remaining allowance before returning them to any expression. Latch the
// first error so even a Query fallback cannot turn it into a successful UI.
pub(crate) struct CheckedHost<'a> {
    pub(crate) inner: &'a mut dyn KernelHost,
    pub(crate) budget: Budget,
    pub(crate) error: Option<Diagnostic>,
}

impl CheckedHost<'_> {
    pub(crate) fn check(&self, offset: usize) -> Result<(), Diagnostic> {
        self.error.map_or(Ok(()), |e| Err(e.at(offset)))
    }
}

impl KernelHost for CheckedHost<'_> {
    fn query(&mut self, name: &str, args: &Value) -> Option<Value> {
        if self.error.is_some() {
            return None;
        }
        let value = self.inner.query(name, args)?;
        if let Err(e) = self.budget.value(&value, 1) {
            self.error = Some(e);
            return None;
        }
        Some(value)
    }

    fn syscall(&mut self, name: &str, args: &Value) -> Value {
        self.inner.syscall(name, args)
    }
}

/// Steps before the failing one have already run. Deliver their external
/// actions exactly once and never automatically replay a completed syscall.
#[derive(Debug)]
pub struct ActionFailure {
    pub diagnostic: Diagnostic,
    pub completed: usize,
    pub external: Vec<ResolvedAction>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedAction {
    pub name: String,
    pub args: Vec<Value>,
    pub raw_expr: ActionExpr,
}

#[derive(Debug, Clone, PartialEq)]
pub enum UiProp {
    Val(Value),
    Node(UiNode),
    Nodes(Vec<UiNode>),
    Action(Vec<ResolvedAction>),
    VarBinding(String, Value),
}

#[derive(Debug, Clone, PartialEq)]
pub struct UiNode {
    pub kind: String,
    pub id: String,
    pub args: Vec<UiProp>,
}

impl UiNode {
    pub fn str_arg(&self, idx: usize) -> Option<&str> {
        match self.args.get(idx) {
            Some(UiProp::Val(Value::Str(s))) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn num_arg(&self, idx: usize) -> Option<f64> {
        match self.args.get(idx) {
            Some(UiProp::Val(v)) => Some(v.as_f64()),
            Some(UiProp::VarBinding(_, v)) => Some(v.as_f64()),
            _ => None,
        }
    }

    pub fn bool_arg(&self, idx: usize) -> Option<bool> {
        match self.args.get(idx) {
            Some(UiProp::Val(v)) => Some(v.is_truthy()),
            Some(UiProp::VarBinding(_, v)) => Some(v.is_truthy()),
            _ => None,
        }
    }

    pub fn display_arg(&self, idx: usize) -> String {
        match self.args.get(idx) {
            Some(UiProp::Val(v)) => v.to_display_string(),
            Some(UiProp::VarBinding(_, v)) => v.to_display_string(),
            _ => String::new(),
        }
    }

    pub fn var_name_arg(&self, idx: usize) -> Option<&str> {
        match self.args.get(idx) {
            Some(UiProp::VarBinding(name, _)) => Some(name.as_str()),
            _ => None,
        }
    }

    pub fn children_arg(&self, idx: usize) -> &[UiNode] {
        match self.args.get(idx) {
            Some(UiProp::Nodes(nodes)) => nodes.as_slice(),
            Some(UiProp::Node(n)) => core::slice::from_ref(n),
            _ => &[],
        }
    }

    pub fn action_arg(&self, idx: usize) -> Option<&[ResolvedAction]> {
        match self.args.get(idx) {
            Some(UiProp::Action(steps)) => Some(steps.as_slice()),
            _ => None,
        }
    }
}

/// Kernel-level side-effect declarations streamed via OpenUI Lang!
#[derive(Debug, Clone, PartialEq)]
pub enum KernelMutation {
    HardwareDriver {
        device: String,
        config: Value,
    },
    KernelModule {
        name: String,
        kind: String,
        code: String,
    },
    SyscallDef {
        name: String,
        code: String,
        description: String,
    },
    KernelTask {
        name: String,
        hz: u32,
        module: String,
    },
    FsWrite {
        path: String,
        content: String,
    },
    Theme {
        bg: u32,
        surface: u32,
        accent: u32,
        text: u32,
    },
    Summary(String),
}

pub trait KernelHost {
    fn query(&mut self, name: &str, args: &Value) -> Option<Value>;
    fn syscall(&mut self, name: &str, args: &Value) -> Value;
    fn fetch(&mut self, name: &str, args: &Value) -> Result<Value, String> {
        self.query(name, args).ok_or_else(|| alloc::format!("tool-not-found: {name}"))
    }
    fn mutate(&mut self, name: &str, args: &Value) -> Result<Value, String> {
        match self.syscall(name, args) {
            Value::Null => Err(alloc::format!("tool-not-found: {name}")),
            value => Ok(value),
        }
    }
}

#[derive(Debug, Clone)]
pub struct EvalResult {
    pub root: Option<UiNode>,
    pub new_mutations: Vec<KernelMutation>,
    pub summary: Option<String>,
}

/// Reactive OpenUI Lang 1.0 Runtime living in Ring 0.
#[derive(Debug, Clone, Default)]
pub struct Runtime {
    pub(crate) tools: crate::tools::Tools,
    pub(crate) sampled: bool,
    pub vars: BTreeMap<String, Value>,
    pub defaults: BTreeMap<String, Value>,
    applied_mutations: BTreeSet<String>,
    streaming: bool,
}

impl Runtime {
    /// The built-in system dashboards and taskbar widgets sample on paint.
    pub fn sampled() -> Self {
        Self { sampled: true, ..Self::default() }
    }

    pub fn new() -> Self {
        Self::default()
    }

    /// A transcript is display state, never permission to replay a declaration.
    pub fn hydrate(&mut self, program: &Program, vars: BTreeMap<String, Value>) {
        self.reset();
        self.vars = vars;
        self.applied_mutations
            .extend(program.statements.iter().map(|s| s.name.clone()));
    }

    pub fn reset(&mut self) {
        self.tools = crate::tools::Tools::default();
        self.vars.clear();
        self.defaults.clear();
        self.applied_mutations.clear();
        self.streaming = false;
    }

    /// A later statement can replace a definition or supply a forward
    /// reference. Resolve privileged effects only from the completed program.
    pub fn set_streaming(&mut self, streaming: bool) {
        self.streaming = streaming;
    }

    pub fn set_var(&mut self, name: &str, val: Value) {
        self.vars.insert(name.to_string(), val);
    }

    pub fn get_var(&self, name: &str) -> Value {
        self.vars.get(name).cloned().unwrap_or(Value::Null)
    }

    /// Synchronizes `$var = default` statements and evaluates both newly-arrived
    /// KernelMutations and the live UI tree.
    pub fn evaluate(
        &mut self,
        program: &Program,
        host: &mut dyn KernelHost,
    ) -> Result<EvalResult, crate::Diagnostic> {
        let budget = preflight(program, self)?;
        let host = &mut CheckedHost {
            inner: host,
            budget,
            error: None,
        };
        // Only copy the runtime on frames that introduce defaults. A failed
        // host value must not leave defaults or applied mutation markers behind.
        if program
            .statements
            .iter()
            .any(|s| s.is_var && !self.defaults.contains_key(&s.name))
        {
            let mut staged = self.clone();
            let result = staged.evaluate_checked(program, host)?;
            *self = staged;
            Ok(result)
        } else {
            self.evaluate_checked(program, host)
        }
    }

    fn evaluate_checked(
        &mut self,
        program: &Program,
        host: &mut CheckedHost<'_>,
    ) -> Result<EvalResult, Diagnostic> {
        // 1. Register any new $var defaults without overwriting live user state
        for stmt in &program.statements {
            if stmt.is_var && !self.defaults.contains_key(&stmt.name) {
                let val = self.eval_value(&stmt.expr, program, host, 0);
                host.check(stmt.offset)?;
                self.defaults.insert(stmt.name.clone(), val.clone());
                self.vars.entry(stmt.name.clone()).or_insert(val);
                // A new value may be referenced many times by the next default.
                host.budget = preflight(program, self)?;
            }
        }

        // 2. Apply any newly-arrived kernel mutation statements exactly once
        let mut new_mutations = Vec::new();
        let mut summary = None;
        let mut applied = Vec::new();
        for stmt in &program.statements {
            if stmt.is_var {
                continue;
            }
            if let Expr::Call { name, args } = &stmt.expr {
                if name == "KernelPatch" && args.len() >= 2 {
                    let s = self
                        .eval_value(&args[1], program, host, 0)
                        .to_display_string();
                    if !s.is_empty() {
                        summary = Some(s);
                    }
                }
                if !self.applied_mutations.contains(&stmt.name) {
                    if let Some(m) = self.try_extract_mutation(name, args, program, host) {
                        if self.streaming && m.needs_approval() {
                            continue;
                        }
                        applied.push(stmt.name.clone());
                        new_mutations.push(m);
                    }
                }
            }
            host.check(stmt.offset)?;
        }

        // 3. Resolve root UI tree (handles both root = Window(...) and root = KernelPatch([...], ...))
        let entry = program.root_name().and_then(|name| program.find(name));
        let root = entry.and_then(|s| self.resolve_root_ui(&s.name, program, host));
        host.check(entry.map_or(0, |s| s.offset))?;
        self.applied_mutations.extend(applied);
        Ok(EvalResult {
            root,
            new_mutations,
            summary,
        })
    }

    /// Executes an action sequence locally in Ring 0 (`@Set`, `@Reset`, `@Run`, `@Syscall`),
    /// returning any host/external actions (`@InstallApp`, `@ToAssistant`, `@CloseWindow`, etc.).
    pub fn run_actions(
        &mut self,
        steps: &[ResolvedAction],
        program: &Program,
        host: &mut dyn KernelHost,
    ) -> Result<Vec<ResolvedAction>, ActionFailure> {
        let mut external = Vec::new();
        for (completed, step) in steps.iter().enumerate() {
            match self.run_step(step, program, host, &mut external, &steps[completed + 1..]) {
                Ok(true) => break, // the pending mutation owns the continuation
                Ok(false) => {}
                Err(diagnostic) => return Err(ActionFailure {
                    diagnostic,
                    completed,
                    external,
                }),
            }
        }
        Ok(external)
    }

    fn run_step(
        &mut self,
        step: &ResolvedAction,
        program: &Program,
        inner: &mut dyn KernelHost,
        external: &mut Vec<ResolvedAction>,
        rest: &[ResolvedAction],
    ) -> Result<bool, Diagnostic> {
        let host = &mut CheckedHost {
            inner,
            budget: preflight(program, self)?,
            error: None,
        };
        let offset = program
            .root_name()
            .and_then(|n| program.find(n))
            .map_or(0, |s| s.offset);
        match step.name.as_str() {
            "Set" => {
                if let Some(Expr::Var(var_name)) = step.raw_expr.args.first() {
                    let val = step
                        .raw_expr
                        .args
                        .get(1)
                        .map(|e| self.eval_value(e, program, host, 0))
                        .unwrap_or(Value::Null);
                    host.check(offset)?;
                    let mut candidate = self.clone();
                    candidate.vars.insert(var_name.clone(), val);
                    preflight(program, &candidate)?;
                    self.vars = candidate.vars;
                }
            }
            "Reset" => {
                let mut candidate = self.clone();
                for arg in &step.raw_expr.args {
                    if let Expr::Var(var_name) = arg {
                        if let Some(def) = self.defaults.get(var_name).cloned() {
                            candidate.vars.insert(var_name.clone(), def);
                        }
                    }
                }
                preflight(program, &candidate)?;
                self.vars = candidate.vars;
            }
            "Run" => {
                if let Some(Expr::Ident(ref_name)) = step.raw_expr.args.first() {
                    if let Some(stmt) = program.find(ref_name) {
                        if let Expr::Call { name, args } = &stmt.expr {
                            if name == "Mutation" || name == "Query" {
                                let qname = args
                                    .first()
                                    .map(|e| {
                                        self.eval_value(e, program, host, 0).to_display_string()
                                    })
                                    .unwrap_or_default();
                                let qargs = args
                                    .get(1)
                                    .map(|e| self.eval_value(e, program, host, 0))
                                    .unwrap_or(Value::Null);
                                host.check(stmt.offset)?;
                                if !self.sampled {
                                    return Ok(self.schedule(ref_name, program, (qname, qargs), rest));
                                }
                                if name == "Mutation" {
                                    host.syscall(&qname, &qargs);
                                } else {
                                    host.query(&qname, &qargs);
                                    host.check(stmt.offset)?;
                                }
                            }
                        }
                    }
                }
            }
            "Syscall" => {
                let sname = step
                    .args
                    .first()
                    .map(|v| v.to_display_string())
                    .unwrap_or_default();
                let sargs = step.args.get(1).cloned().unwrap_or(Value::Null);
                host.syscall(&sname, &sargs);
                self.tools.invalidate();
            }
            _ => external.push(step.clone()),
        }
        Ok(false)
    }

    fn try_extract_mutation(
        &self,
        name: &str,
        args: &[Expr],
        program: &Program,
        host: &mut dyn KernelHost,
    ) -> Option<KernelMutation> {
        match name {
            "HardwareDriver" => {
                let device = args.first().map(|e| self.eval_value(e, program, host, 0).to_display_string())?;
                let config = args
                    .get(1)
                    .map(|e| self.eval_value(e, program, host, 0))
                    .unwrap_or(Value::Null);
                Some(KernelMutation::HardwareDriver { device, config })
            }
            "KernelModule" => {
                let mname = args.first().map(|e| self.eval_value(e, program, host, 0).to_display_string())?;
                let kind = args
                    .get(1)
                    .map(|e| self.eval_value(e, program, host, 0).to_display_string())
                    .unwrap_or_else(|| "canvas".to_string());
                let code = args
                    .get(2)
                    .map(|e| self.eval_value(e, program, host, 0).to_display_string())?;
                Some(KernelMutation::KernelModule {
                    name: mname,
                    kind,
                    code,
                })
            }
            "SyscallDef" => {
                let sname = args.first().map(|e| self.eval_value(e, program, host, 0).to_display_string())?;
                let code = args
                    .get(1)
                    .map(|e| self.eval_value(e, program, host, 0).to_display_string())?;
                let description = args
                    .get(2)
                    .map(|e| self.eval_value(e, program, host, 0).to_display_string())
                    .unwrap_or_default();
                Some(KernelMutation::SyscallDef {
                    name: sname,
                    code,
                    description,
                })
            }
            "KernelTask" => {
                let tname = args.first().map(|e| self.eval_value(e, program, host, 0).to_display_string())?;
                let hz = args
                    .get(1)
                    .map(|e| self.eval_value(e, program, host, 0).as_i64().clamp(1, 100) as u32)
                    .unwrap_or(10);
                let module = args
                    .get(2)
                    .map(|e| self.eval_value(e, program, host, 0).to_display_string())
                    .unwrap_or_else(|| tname.clone());
                Some(KernelMutation::KernelTask {
                    name: tname,
                    hz,
                    module,
                })
            }
            "FsWrite" => {
                let path = args.first().map(|e| self.eval_value(e, program, host, 0).to_display_string())?;
                let content = args
                    .get(1)
                    .map(|e| self.eval_value(e, program, host, 0).to_display_string())?;
                Some(KernelMutation::FsWrite { path, content })
            }
            "Theme" => {
                let bg = parse_hex_color(&args.first().map(|e| self.eval_value(e, program, host, 0).to_display_string()).unwrap_or_default()).unwrap_or(0x0D0F14);
                let surface = parse_hex_color(&args.get(1).map(|e| self.eval_value(e, program, host, 0).to_display_string()).unwrap_or_default()).unwrap_or(0x161B26);
                let accent = parse_hex_color(&args.get(2).map(|e| self.eval_value(e, program, host, 0).to_display_string()).unwrap_or_default()).unwrap_or(0xFF5A1F);
                let text = parse_hex_color(&args.get(3).map(|e| self.eval_value(e, program, host, 0).to_display_string()).unwrap_or_default()).unwrap_or(0xF1F5F9);
                Some(KernelMutation::Theme {
                    bg,
                    surface,
                    accent,
                    text,
                })
            }
            _ => None,
        }
    }

    fn resolve_root_ui(
        &self,
        root_name: &str,
        program: &Program,
        host: &mut dyn KernelHost,
    ) -> Option<UiNode> {
        let stmt = program.find(root_name)?;
        if let Expr::Call { name, args } = &stmt.expr {
            if name == "KernelPatch" {
                // Find the first UI node inside KernelPatch([...])
                if let Some(Expr::Array(items)) = args.first() {
                    let mut ui_children = Vec::new();
                    for item in items {
                        if let Some(node) = self.eval_ui_node(item, root_name, program, host, 0) {
                            if !is_kernel_meta(&node.kind) {
                                ui_children.push(node);
                            }
                        }
                    }
                    if ui_children.len() == 1 {
                        return ui_children.into_iter().next();
                    } else if !ui_children.is_empty() {
                        return Some(UiNode {
                            kind: "Stack".to_string(),
                            id: root_name.to_string(),
                            args: alloc::vec![UiProp::Nodes(ui_children)],
                        });
                    }
                }
                // Fallback: look for a Window statement if KernelPatch referenced items still streaming
                if let Some(s) = program.first_window() {
                    return self.eval_ui_node(&s.expr, &s.name, program, host, 0);
                }
                return None;
            }
        }
        self.eval_ui_node(&stmt.expr, root_name, program, host, 0)
    }

    // One expression level can visit both eval_prop and eval_ui_node.
    // Preflight enforces the smaller language limit before entering either.
    fn eval_ui_node(
        &self,
        expr: &Expr,
        hint_id: &str,
        program: &Program,
        host: &mut dyn KernelHost,
        depth: usize,
    ) -> Option<UiNode> {
        if depth > crate::diagnostic::MAX_DEPTH * 2 {
            return None;
        }
        match expr {
            Expr::Ident(name) => {
                let stmt = program.find(name)?;
                self.eval_ui_node(&stmt.expr, name, program, host, depth + 1)
            }
            Expr::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                let c = self.eval_value(cond, program, host, depth + 1).is_truthy();
                let branch = if c { then_expr } else { else_expr };
                self.eval_ui_node(branch, hint_id, program, host, depth + 1)
            }
            Expr::Call { name, args } => {
                if name == "Query" || name == "Mutation" || name == "Action" {
                    return None;
                }
                let mut resolved_args = Vec::with_capacity(args.len());
                for (i, arg) in args.iter().enumerate() {
                    resolved_args.push(self.eval_prop(arg, hint_id, i, program, host, depth + 1));
                }
                Some(UiNode {
                    kind: name.clone(),
                    id: hint_id.to_string(),
                    args: resolved_args,
                })
            }
            _ => None,
        }
    }

    fn eval_prop(
        &self,
        expr: &Expr,
        parent_id: &str,
        arg_idx: usize,
        program: &Program,
        host: &mut dyn KernelHost,
        depth: usize,
    ) -> UiProp {
        if depth > crate::diagnostic::MAX_DEPTH * 2 {
            return UiProp::Val(Value::Null);
        }
        match expr {
            Expr::Var(vname) => UiProp::VarBinding(vname.clone(), self.get_var(vname)),
            Expr::Action(act) => {
                let ra = self.resolve_action(act, program, host, depth + 1);
                UiProp::Action(alloc::vec![ra])
            }
            Expr::Call { name, args } if name == "Action" => {
                let mut steps = Vec::new();
                if let Some(Expr::Array(items)) = args.first() {
                    for it in items {
                        if let Expr::Action(a) = it {
                            steps.push(self.resolve_action(a, program, host, depth + 1));
                        }
                    }
                }
                UiProp::Action(steps)
            }
            Expr::Ident(ref_name) => {
                if let Some(stmt) = program.find(ref_name) {
                    if let Expr::Action(a) = &stmt.expr {
                        return UiProp::Action(alloc::vec![self.resolve_action(
                            a,
                            program,
                            host,
                            depth + 1
                        )]);
                    }
                    if let Expr::Call { name, args } = &stmt.expr {
                        if name == "Action" {
                            let mut steps = Vec::new();
                            if let Some(Expr::Array(items)) = args.first() {
                                for it in items {
                                    if let Expr::Action(a) = it {
                                        steps.push(self.resolve_action(a, program, host, depth + 1));
                                    }
                                }
                            }
                            return UiProp::Action(steps);
                        }
                        if name != "Query" && name != "Mutation" {
                            if let Some(node) =
                                self.eval_ui_node(&stmt.expr, ref_name, program, host, depth + 1)
                            {
                                return UiProp::Node(node);
                            }
                        }
                    }
                    if let Expr::Ternary { .. } = &stmt.expr {
                        if let Some(node) =
                            self.eval_ui_node(&stmt.expr, ref_name, program, host, depth + 1)
                        {
                            return UiProp::Node(node);
                        }
                    }
                }
                UiProp::Val(self.eval_value(expr, program, host, depth + 1))
            }
            Expr::Call { name, .. } if name != "Query" && name != "Mutation" => {
                let child_id = alloc::format!("{}_{}", parent_id, arg_idx);
                if let Some(node) = self.eval_ui_node(expr, &child_id, program, host, depth + 1) {
                    UiProp::Node(node)
                } else {
                    UiProp::Val(Value::Null)
                }
            }
            Expr::Array(items) => {
                // Detect if array holds UI nodes vs plain values
                let mut nodes = Vec::new();
                let mut has_ui = false;
                for (j, it) in items.iter().enumerate() {
                    let cid = alloc::format!("{}_{}_{}", parent_id, arg_idx, j);
                    if let Some(n) = self.eval_ui_node(it, &cid, program, host, depth + 1) {
                        has_ui = true;
                        nodes.push(n);
                    }
                }
                if has_ui {
                    UiProp::Nodes(nodes)
                } else {
                    let vals = items
                        .iter()
                        .map(|it| self.eval_value(it, program, host, depth + 1))
                        .collect();
                    UiProp::Val(Value::Array(vals))
                }
            }
            _ => UiProp::Val(self.eval_value(expr, program, host, depth + 1)),
        }
    }

    fn resolve_action(
        &self,
        act: &ActionExpr,
        program: &Program,
        host: &mut dyn KernelHost,
        depth: usize,
    ) -> ResolvedAction {
        let args = act
            .args
            .iter()
            .map(|a| self.eval_value(a, program, host, depth + 1))
            .collect();
        ResolvedAction {
            name: act.name.clone(),
            args,
            raw_expr: act.clone(),
        }
    }

    pub fn eval_value(
        &self,
        expr: &Expr,
        program: &Program,
        host: &mut dyn KernelHost,
        depth: usize,
    ) -> Value {
        if depth > crate::diagnostic::MAX_DEPTH * 2 {
            return Value::Null;
        }
        match expr {
            Expr::Null => Value::Null,
            Expr::Bool(b) => Value::Bool(*b),
            Expr::Num(n) => Value::Num(*n),
            Expr::Str(s) => Value::Str(s.clone()),
            Expr::Var(v) => self.get_var(v),
            Expr::Ident(name) => {
                if let Some(stmt) = program.find(name) {
                    self.tool_reference(name, &stmt.expr, program, host, depth)
                        .unwrap_or_else(|| self.eval_value(&stmt.expr, program, host, depth + 1))
                } else {
                    Value::Null
                }
            }
            Expr::Array(items) => Value::Array(
                items
                    .iter()
                    .map(|e| self.eval_value(e, program, host, depth + 1))
                    .collect(),
            ),
            Expr::Object(entries) => Value::Object(
                entries
                    .iter()
                    .map(|(k, v)| (k.clone(), self.eval_value(v, program, host, depth + 1)))
                    .collect(),
            ),
            Expr::Call { name, args } => {
                if name == "Query" {
                    let qname = args
                        .first()
                        .map(|e| self.eval_value(e, program, host, depth + 1).to_display_string())
                        .unwrap_or_default();
                    let qargs = args
                        .get(1)
                        .map(|e| self.eval_value(e, program, host, depth + 1))
                        .unwrap_or(Value::Null);
                    if let Some(res) = host.query(&qname, &qargs) {
                        return res;
                    }
                    return args
                        .get(2)
                        .map(|e| self.eval_value(e, program, host, depth + 1))
                        .unwrap_or(Value::Null);
                }
                Value::Null
            }
            Expr::Action(_) => Value::Null,
            Expr::Member { object, field } => {
                let obj = self.eval_value(object, program, host, depth + 1);
                obj.get_field(field)
            }
            Expr::Index { object, index } => {
                let obj = self.eval_value(object, program, host, depth + 1);
                let idx = self.eval_value(index, program, host, depth + 1).as_i64();
                if idx >= 0 {
                    obj.get_index(idx as usize)
                } else {
                    Value::Null
                }
            }
            Expr::Unary { op, expr } => {
                let v = self.eval_value(expr, program, host, depth + 1);
                match op {
                    UnaryOp::Neg => Value::Num(-v.as_f64()),
                    UnaryOp::Not => Value::Bool(!v.is_truthy()),
                }
            }
            Expr::Binary { op, left, right } => {
                let l = self.eval_value(left, program, host, depth + 1);
                let r = self.eval_value(right, program, host, depth + 1);
                match op {
                    BinaryOp::Add => match (&l, &r) {
                        (Value::Str(_), _) | (_, Value::Str(_)) => {
                            let mut s = l.to_display_string();
                            s.push_str(&r.to_display_string());
                            Value::Str(s)
                        }
                        _ => Value::Num(l.as_f64() + r.as_f64()),
                    },
                    BinaryOp::Sub => Value::Num(l.as_f64() - r.as_f64()),
                    BinaryOp::Mul => Value::Num(l.as_f64() * r.as_f64()),
                    BinaryOp::Div => {
                        let d = r.as_f64();
                        Value::Num(if d == 0.0 { 0.0 } else { l.as_f64() / d })
                    }
                    BinaryOp::Mod => {
                        let d = r.as_f64();
                        Value::Num(if d == 0.0 { 0.0 } else { l.as_f64() % d })
                    }
                    BinaryOp::Eq => Value::Bool(l == r),
                    BinaryOp::Neq => Value::Bool(l != r),
                    BinaryOp::Lt => Value::Bool(l.as_f64() < r.as_f64()),
                    BinaryOp::Le => Value::Bool(l.as_f64() <= r.as_f64()),
                    BinaryOp::Gt => Value::Bool(l.as_f64() > r.as_f64()),
                    BinaryOp::Ge => Value::Bool(l.as_f64() >= r.as_f64()),
                    BinaryOp::And => Value::Bool(l.is_truthy() && r.is_truthy()),
                    BinaryOp::Or => Value::Bool(l.is_truthy() || r.is_truthy()),
                }
            }
            Expr::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                if self.eval_value(cond, program, host, depth + 1).is_truthy() {
                    self.eval_value(then_expr, program, host, depth + 1)
                } else {
                    self.eval_value(else_expr, program, host, depth + 1)
                }
            }
        }
    }
}

impl Program {
    /// A patch with only declared effects intentionally has no visible tree.
    pub fn is_mutation_only_patch(&self) -> bool {
        let Some(Expr::Call { name, args }) = self.find("root").map(|s| &s.expr) else {
            return false;
        };
        let Some(Expr::Array(items)) = args.first() else {
            return false;
        };
        name == "KernelPatch"
            && !items.is_empty()
            && items.iter().all(|item| {
                matches!(item, Expr::Ident(id) if self.find(id).is_some_and(|s|
                matches!(&s.expr, Expr::Call { name, .. } if is_kernel_meta(name))))
            })
    }
}

fn is_kernel_meta(kind: &str) -> bool {
    matches!(
        kind,
        "HardwareDriver" | "KernelModule" | "SyscallDef" | "KernelTask" | "FsWrite" | "Theme"
    )
}

pub fn parse_hex_color(s: &str) -> Option<u32> {
    let clean = s
        .trim()
        .strip_prefix('#')
        .or_else(|| s.trim().strip_prefix("0x"))
        .or_else(|| s.trim().strip_prefix("0X"))
        .unwrap_or(s.trim());
    u32::from_str_radix(clean, 16).ok()
}
