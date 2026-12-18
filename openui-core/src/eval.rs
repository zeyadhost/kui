use alloc::collections::BTreeMap;
use alloc::collections::BTreeSet;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::ast::{ActionExpr, BinaryOp, Expr, Program, UnaryOp};
use crate::contracts::{component, Slot};
use crate::diagnostic::{preflight, Budget, Diagnostic};
use crate::value::Value;

// Host values do not exist during AST preflight. Charge them against the
// remaining allowance before returning them to any expression. Latch the
// first error so even a Query fallback cannot turn it into a successful UI.
pub(crate) struct CheckedHost<'a> {
    pub(crate) inner: &'a mut dyn KernelHost,
    pub(crate) budget: Budget,
    error: Option<Diagnostic>,
    // Preserve the innermost referenced statement's location, including byte 0.
    origin: Option<usize>,
    // Counter so a pending sibling cannot hide a real error in another prop.
    pub(crate) pending: usize,
    pub(crate) polling_request: bool,
    // Local writes visible only to subsequent steps in the same Action list.
    action_vars: BTreeMap<String, Value>,
}

impl<'a> CheckedHost<'a> {
    pub(crate) fn new(inner: &'a mut dyn KernelHost, budget: Budget) -> Self {
        Self {
            inner,
            budget,
            error: None,
            origin: None,
            pending: 0,
            polling_request: false,
            action_vars: BTreeMap::new(),
        }
    }

    pub(crate) fn check(&self, offset: usize) -> Result<(), Diagnostic> {
        self.error
            .map_or(Ok(()), |e| Err(e.at(self.origin.unwrap_or(offset))))
    }

    fn reference<T>(&mut self, offset: usize, evaluate: impl FnOnce(&mut Self) -> T) -> T {
        let clean = self.error.is_none();
        let result = evaluate(self);
        if clean && self.error.is_some() {
            self.origin.get_or_insert(offset);
        }
        result
    }

    pub(crate) fn pending_value(&mut self) -> Value {
        self.pending += 1;
        Value::Null
    }

    fn fail(&mut self, error: Diagnostic) -> Value {
        self.error.get_or_insert(error);
        Value::Null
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
    /// Reserved host operations suspend the action list for a native decision.
    fn requires_review(&self, _name: &str) -> bool {
        false
    }
    fn query(&mut self, name: &str, args: &Value) -> Option<Value>;
    fn syscall(&mut self, name: &str, args: &Value) -> Value;
    fn fetch(&mut self, name: &str, args: &Value) -> Result<Value, String> {
        self.query(name, args)
            .ok_or_else(|| alloc::format!("tool-not-found: {name}"))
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

#[derive(Clone, Copy, PartialEq)]
enum NodeSite {
    Root,
    PatchItem,
    Child,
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
        Self {
            sampled: true,
            ..Self::default()
        }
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
        let host = &mut CheckedHost::new(host, budget);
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
        // Forward defaults must settle even if the first frame is after finish().
        // Preflight rejects cycles. Retry only while a new default was installed.
        loop {
            let before = self.defaults.len();
            let mut deferred = false;
            for stmt in &program.statements {
                if !stmt.is_var || self.defaults.contains_key(&stmt.name) {
                    continue;
                }
                let pending = host.pending;
                let val = self.eval_value(&stmt.expr, program, host, 0);
                host.check(stmt.offset)?;
                if pending != host.pending {
                    deferred = true;
                    continue;
                }
                self.defaults.insert(stmt.name.clone(), val.clone());
                self.vars.entry(stmt.name.clone()).or_insert(val);
                // A new value may be referenced many times by the next default.
                host.budget = preflight(program, self)?;
            }
            if !deferred || self.defaults.len() == before {
                break;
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
                if name == "KernelPatch" {
                    if let Some(arg) = args.get(1) {
                        let value = self.eval_value(arg, program, host, 0);
                        host.check(stmt.offset)?;
                        match value {
                            Value::Str(text) if !text.is_empty() => summary = Some(text),
                            Value::Str(_) | Value::Null => {}
                            _ => {
                                return Err(Diagnostic::syntax("expected patch summary text")
                                    .at(stmt.offset))
                            }
                        }
                    }
                }
                if is_kernel_meta(name) && !self.applied_mutations.contains(&stmt.name) {
                    // Validate exactly the values used for the effect. Never
                    // re-read a Query just to check a positional contract.
                    let pending = host.pending;
                    let contract = component(name).map_err(|e| e.at(stmt.offset))?;
                    let mut values = Vec::with_capacity(args.len());
                    for (index, arg) in args.iter().enumerate() {
                        let prop = UiProp::Val(self.eval_value(arg, program, host, 0));
                        host.check(stmt.offset)?;
                        if host.pending != pending {
                            break;
                        }
                        contract
                            .check_prop(index, &prop)
                            .map_err(|e| e.at(stmt.offset))?;
                        if let UiProp::Val(value) = prop {
                            values.push(value);
                        }
                    }
                    if pending == host.pending {
                        if let Some(mutation) = Self::try_extract_mutation(name, &values) {
                            if self.streaming && mutation.needs_approval() {
                                continue;
                            }
                            applied.push(stmt.name.clone());
                            new_mutations.push(mutation);
                        }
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
                Ok(true) => break, // queued mutation or stale action with pending inputs
                Ok(false) => {}
                Err(diagnostic) => {
                    return Err(ActionFailure {
                        diagnostic,
                        completed,
                        external,
                    })
                }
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
        let host = &mut CheckedHost::new(inner, preflight(program, self)?);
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
                    // A hit target can outlive the snapshot it was drawn from.
                    if host.pending != 0 {
                        return Ok(true);
                    }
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
                                let qname =
                                    args.first().map(|e| self.eval_value(e, program, host, 0));
                                host.check(stmt.offset)?;
                                if host.pending != 0 {
                                    return Ok(true);
                                }
                                let Some(Value::Str(qname)) = qname else {
                                    return Err(Diagnostic::syntax(
                                        "expected query or mutation name",
                                    )
                                    .at(stmt.offset));
                                };
                                let qargs = args
                                    .get(1)
                                    .map(|e| self.eval_value(e, program, host, 0))
                                    .unwrap_or(Value::Null);
                                host.check(stmt.offset)?;
                                if host.pending != 0 {
                                    return Ok(true);
                                }
                                if name == "Mutation" && host.inner.requires_review(&qname) {
                                    self.defer_review(Some(ref_name), qname, qargs, rest);
                                    return Ok(true);
                                }
                                if !self.sampled {
                                    return Ok(self.schedule(
                                        ref_name,
                                        program,
                                        (qname, qargs),
                                        rest,
                                    ));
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
                if host.inner.requires_review(&sname) {
                    self.defer_review(None, sname, sargs, rest);
                    return Ok(true);
                }
                host.syscall(&sname, &sargs);
                self.tools.invalidate();
            }
            _ => external.push(step.clone()),
        }
        Ok(false)
    }

    fn try_extract_mutation(name: &str, args: &[Value]) -> Option<KernelMutation> {
        let text = |i| args.get(i).and_then(Value::as_str);
        let first = text(0)?;
        match name {
            "HardwareDriver" => Some(KernelMutation::HardwareDriver {
                device: first.into(),
                config: args.get(1).cloned().unwrap_or(Value::Null),
            }),
            "KernelModule" => Some(KernelMutation::KernelModule {
                name: first.into(),
                kind: text(1)?.into(),
                code: text(2)?.into(),
            }),
            "SyscallDef" => Some(KernelMutation::SyscallDef {
                name: first.into(),
                code: text(1)?.into(),
                description: text(2).unwrap_or_default().into(),
            }),
            "KernelTask" => Some(KernelMutation::KernelTask {
                name: first.into(),
                hz: match args.get(1) {
                    Some(Value::Num(hz)) => (*hz as u32).clamp(1, 100),
                    _ => 10,
                },
                module: text(2).unwrap_or(first).into(),
            }),
            "FsWrite" => Some(KernelMutation::FsWrite {
                path: first.into(),
                content: text(1)?.into(),
            }),
            "Theme" => Some(KernelMutation::Theme {
                bg: parse_hex_color(first).unwrap_or(0x0D0F14),
                surface: text(1).and_then(parse_hex_color).unwrap_or(0x161B26),
                accent: text(2).and_then(parse_hex_color).unwrap_or(0xFF5A1F),
                text: text(3).and_then(parse_hex_color).unwrap_or(0xF1F5F9),
            }),
            _ => None,
        }
    }

    fn resolve_root_ui(
        &self,
        root_name: &str,
        program: &Program,
        host: &mut CheckedHost<'_>,
    ) -> Option<UiNode> {
        let stmt = program.find(root_name)?;
        if let Expr::Call { name, args } = &stmt.expr {
            if name == "KernelPatch" {
                if let Some(first) = args.first() {
                    let items = match first {
                        Expr::Array(items) => items.as_slice(),
                        item => core::slice::from_ref(item),
                    };
                    let mut ui_children = Vec::new();
                    for item in items {
                        if let Some(node) = self.eval_ui_node(
                            item,
                            root_name,
                            program,
                            host,
                            0,
                            NodeSite::PatchItem,
                        ) {
                            ui_children.push(node);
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
                if host.error.is_some() {
                    return None;
                }
                // Fallback: look for a Window statement if KernelPatch referenced items still streaming
                if let Some(s) = program.first_window() {
                    return host.reference(s.offset, |host| {
                        self.eval_ui_node(&s.expr, &s.name, program, host, 0, NodeSite::Root)
                    });
                }
                return None;
            }
        }
        self.eval_ui_node(&stmt.expr, root_name, program, host, 0, NodeSite::Root)
    }

    // One expression level can visit both eval_prop and eval_ui_node.
    // Preflight enforces the smaller language limit before entering either.
    fn eval_ui_node(
        &self,
        expr: &Expr,
        hint_id: &str,
        program: &Program,
        host: &mut CheckedHost<'_>,
        depth: usize,
        site: NodeSite,
    ) -> Option<UiNode> {
        if depth > crate::diagnostic::MAX_DEPTH * 2 || host.error.is_some() {
            return None;
        }
        match expr {
            Expr::Ident(name) => {
                let Some(stmt) = program.find(name) else {
                    if program.streaming {
                        host.pending_value();
                    } else if site != NodeSite::Root {
                        host.fail(Diagnostic::syntax("expected child components"));
                    }
                    return None;
                };
                host.reference(stmt.offset, |host| {
                    self.eval_ui_node(&stmt.expr, name, program, host, depth + 1, site)
                })
            }
            Expr::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                let pending = host.pending;
                let c = self.eval_value(cond, program, host, depth + 1).is_truthy();
                if host.pending != pending {
                    return None;
                }
                let branch = if c { then_expr } else { else_expr };
                self.eval_ui_node(branch, hint_id, program, host, depth + 1, site)
            }
            Expr::Call { name, args } => {
                if name == "Query" || name == "Mutation" || name == "Action" || is_kernel_meta(name)
                {
                    if site == NodeSite::Child
                        || (site == NodeSite::PatchItem && !is_kernel_meta(name))
                    {
                        host.fail(Diagnostic::syntax("expected child components"));
                    }
                    return None;
                }
                let contract = match component(name) {
                    Ok(contract) => contract,
                    Err(error) => {
                        host.fail(error);
                        return None;
                    }
                };
                let mut resolved_args = Vec::with_capacity(args.len());
                for (i, (arg, slot)) in args.iter().zip(contract.slots).enumerate() {
                    let pending = host.pending;
                    let mut prop =
                        self.eval_prop(arg, *slot, (hint_id, i), program, host, depth + 1);
                    if pending != host.pending && matches!(slot, Slot::Action) {
                        // Never expose a partial action list as an active hit target.
                        prop = UiProp::Val(Value::Null);
                    } else if pending == host.pending {
                        if let Err(error) = contract.check_prop(i, &prop) {
                            host.fail(error);
                            return None;
                        }
                    }
                    resolved_args.push(prop);
                }
                Some(UiNode {
                    kind: name.clone(),
                    id: hint_id.to_string(),
                    args: resolved_args,
                })
            }
            Expr::Null => None,
            _ => {
                if site != NodeSite::Root {
                    host.fail(Diagnostic::syntax("expected child components"));
                }
                None
            }
        }
    }

    fn eval_prop(
        &self,
        expr: &Expr,
        slot: Slot,
        (parent_id, index): (&str, usize),
        program: &Program,
        host: &mut CheckedHost<'_>,
        depth: usize,
    ) -> UiProp {
        if depth > crate::diagnostic::MAX_DEPTH * 2 || host.error.is_some() {
            return UiProp::Val(Value::Null);
        }
        // The contract disambiguates data arrays from children. Never probe
        // a value as a UI tree first: a ternary could run its Query twice.
        if matches!(slot, Slot::Children | Slot::Child) {
            if let Expr::Array(items) = expr {
                let mut nodes = Vec::new();
                for (j, item) in items.iter().enumerate() {
                    let id = alloc::format!("{parent_id}_{index}_{j}");
                    if let Some(node) =
                        self.eval_ui_node(item, &id, program, host, depth + 1, NodeSite::Child)
                    {
                        nodes.push(node);
                    } else if host.error.is_some() {
                        break;
                    }
                }
                return UiProp::Nodes(nodes);
            }
            let id = alloc::format!("{parent_id}_{index}");
            return self
                .eval_ui_node(expr, &id, program, host, depth + 1, NodeSite::Child)
                .map(UiProp::Node)
                .unwrap_or(UiProp::Val(Value::Null));
        }
        if matches!(slot, Slot::Action) {
            match expr {
                Expr::Ident(name) => {
                    if let Some(stmt) = program.find(name) {
                        return host.reference(stmt.offset, |host| {
                            self.eval_prop(
                                &stmt.expr,
                                slot,
                                (parent_id, index),
                                program,
                                host,
                                depth + 1,
                            )
                        });
                    }
                    host.pending += usize::from(program.streaming);
                }
                Expr::Action(a) => {
                    return UiProp::Action(alloc::vec![self.resolve_action(
                        a,
                        program,
                        host,
                        depth + 1
                    )]);
                }
                Expr::Call { name, args } if name == "Action" => {
                    let mut steps = Vec::new();
                    if let Some(Expr::Array(items)) = args.first() {
                        let pending = host.pending;
                        for item in items {
                            let Expr::Action(a) = item else { continue };
                            let step = self.resolve_action(a, program, host, depth + 1);
                            if host.pending != pending || host.error.is_some() {
                                break;
                            }
                            // Preview only local writes. Actual dispatch still rechecks
                            // the RHS and tool inputs against the live bindings.
                            match (a.name.as_str(), a.args.as_slice()) {
                                ("Set", [Expr::Var(key), _]) => {
                                    if let Some(value) = step.args.first() {
                                        host.action_vars.insert(key.clone(), value.clone());
                                    }
                                }
                                ("Reset", targets) => {
                                    for target in targets {
                                        if let Expr::Var(key) = target {
                                            if let Some(value) = self.defaults.get(key) {
                                                host.action_vars.insert(key.clone(), value.clone());
                                            }
                                        }
                                    }
                                }
                                _ => {}
                            }
                            steps.push(step);
                        }
                        host.action_vars.clear();
                    }
                    return UiProp::Action(steps);
                }
                _ => {}
            }
            return UiProp::Val(Value::Null);
        }
        let value = self.eval_value(expr, program, host, depth + 1);
        // Preserve live bindings for editable controls. The renderer consumes
        // concrete text and lists via str_arg and its typed array helpers.
        if let Expr::Var(name) = expr {
            if matches!(slot, Slot::Display | Slot::Boolean | Slot::Number) {
                return UiProp::VarBinding(name.clone(), value);
            }
        }
        UiProp::Val(value)
    }

    fn resolve_action(
        &self,
        act: &ActionExpr,
        program: &Program,
        host: &mut CheckedHost<'_>,
        depth: usize,
    ) -> ResolvedAction {
        // @Run needs the target's request inputs, not the result of the
        // operation the button is supposed to start.
        let inputs = match (act.name.as_str(), act.args.as_slice()) {
            ("Set", [Expr::Var(_), rhs]) => core::slice::from_ref(rhs),
            ("Run", [Expr::Ident(id)]) => match program.find(id).map(|s| &s.expr) {
                Some(Expr::Call { name, args }) if name == "Query" || name == "Mutation" => {
                    &args[..args.len().min(2)]
                }
                _ => act.args.as_slice(),
            },
            _ => act.args.as_slice(),
        };
        let args = inputs
            .iter()
            .map(|a| self.eval_value(a, program, host, depth + 1))
            .collect();
        ResolvedAction {
            name: act.name.clone(),
            args,
            raw_expr: act.clone(),
        }
    }

    /// Evaluate a value outside a window, including the restricted widget host.
    pub fn evaluate_value(
        &self,
        expr: &Expr,
        program: &Program,
        inner: &mut dyn KernelHost,
    ) -> Result<Value, Diagnostic> {
        let mut budget = Budget::default();
        budget.visit(expr, 1, Some((program, self)))?;
        let mut host = CheckedHost::new(inner, budget);
        let value = self.eval_value(expr, program, &mut host, 0);
        host.check(0)?;
        Ok(value)
    }

    pub(crate) fn eval_value(
        &self,
        expr: &Expr,
        program: &Program,
        host: &mut CheckedHost<'_>,
        depth: usize,
    ) -> Value {
        if host.error.is_some() || depth > crate::diagnostic::MAX_DEPTH * 2 {
            return Value::Null;
        }
        match expr {
            Expr::Null => Value::Null,
            Expr::Bool(b) => Value::Bool(*b),
            Expr::Num(n) => Value::Num(*n),
            Expr::Str(s) => Value::Str(s.clone()),
            Expr::Var(v) => {
                if let Some(value) = host.action_vars.get(v) {
                    // Preflight saw the original binding, not this staged value.
                    if let Err(error) = host.budget.value(value, 1) {
                        return host.fail(error);
                    }
                    return value.clone();
                }
                if let Some(value) = self.vars.get(v) {
                    return value.clone();
                }
                if program.streaming || program.statements.iter().any(|s| s.is_var && s.name == *v)
                {
                    return host.pending_value();
                }
                Value::Null
            }
            Expr::Ident(name) => {
                if let Some(stmt) = program.find(name) {
                    host.reference(stmt.offset, |host| {
                        self.tool_reference(name, &stmt.expr, program, host, depth)
                            .unwrap_or_else(|| {
                                self.eval_value(&stmt.expr, program, host, depth + 1)
                            })
                    })
                } else {
                    host.pending += usize::from(program.streaming);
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
                    let pending = host.pending;
                    let Some(Value::Str(qname)) = args
                        .first()
                        .map(|e| self.eval_value(e, program, host, depth + 1))
                    else {
                        if host.pending != pending {
                            return Value::Null;
                        }
                        return host.fail(Diagnostic::syntax("expected query name"));
                    };
                    let qargs = args
                        .get(1)
                        .map(|e| self.eval_value(e, program, host, depth + 1))
                        .unwrap_or(Value::Null);
                    if host.pending != pending {
                        return Value::Null;
                    }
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
            Expr::Function { function, args } => {
                let pending = host.pending;
                let values = args
                    .iter()
                    .map(|arg| self.eval_value(arg, program, host, depth + 1))
                    .collect();
                if host.error.is_some() || pending != host.pending {
                    return Value::Null;
                }
                function
                    .apply(values, &mut host.budget)
                    .unwrap_or_else(|error| host.fail(error))
            }
            Expr::Action(_) => host.fail(Diagnostic::syntax("action used as a value")),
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
                let pending = host.pending;
                let c = self.eval_value(cond, program, host, depth + 1).is_truthy();
                if host.pending != pending {
                    return Value::Null;
                }
                let branch = if c { then_expr } else { else_expr };
                self.eval_value(branch, program, host, depth + 1)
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
