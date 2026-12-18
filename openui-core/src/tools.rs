//! A desktop poll advances named tools. Painting only reads their snapshots.
//! Local tool calls finish synchronously, but scheduling and execution take
//! separate polls so a loading frame can paint without a Ring-0 executor.
use crate::{
    diagnostic::preflight, eval::CheckedHost, eval::ResolvedAction, Diagnostic, Expr, KernelHost,
    Program, Runtime, Value,
};
use alloc::{
    collections::{BTreeMap, BTreeSet},
    format,
    string::String,
    vec::Vec,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Status {
    #[default]
    Idle,
    Loading,
    Success,
    Error,
}

#[derive(Clone, Debug, Default)]
pub struct ResultState {
    pub status: Status,
    pub data: Option<Value>,
    pub error: Option<String>,
}

impl ResultState {
    fn start(&mut self) {
        self.status = Status::Loading;
        self.error = None;
    }
    fn finish(&mut self, result: Result<Value, String>) {
        match result {
            Ok(data) => {
                self.data = Some(data);
                self.status = Status::Success;
                self.error = None;
            }
            Err(e) => {
                self.status = Status::Error;
                self.error = Some(e);
            }
        }
    }
    fn object(&self) -> Value {
        let status = match self.status {
            Status::Idle => "idle",
            Status::Loading => "loading",
            Status::Success => "success",
            Status::Error => "error",
        };
        Value::object_from(alloc::vec![
            ("status", Value::Str(status.into())),
            ("data", self.data.clone().unwrap_or(Value::Null)),
            (
                "error",
                self.error.clone().map(Value::Str).unwrap_or(Value::Null)
            )
        ])
    }
}

#[derive(Clone, Debug, Default)]
struct Query {
    deps: BTreeSet<String>,
    request: Option<(String, Value)>,
    refresh: bool,
    due: Option<u64>,
    state: ResultState,
}

#[derive(Clone, Debug)]
struct Job {
    name: String,
    tool: String,
    args: Value,
    rest: Vec<ResolvedAction>,
}

/// Taken by the native window immediately after dispatch. Never sent to
/// poll_tools or the unreviewed syscall path, even on a sampled dashboard.
#[derive(Clone, Debug)]
pub struct ReviewCall {
    pub tool: String,
    pub args: Value,
    binding: Option<String>,
    rest: Vec<ResolvedAction>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Tools {
    review: Option<ReviewCall>,
    queries: BTreeMap<String, Query>,
    order: Vec<String>,
    mutations: BTreeMap<String, ResultState>,
    job: Option<Job>,
    initialized: bool,
}

// Follow aliases as well as direct members. Visit each named expression
// once per dependency walk, including cycles in non-tool declarations.
fn dependencies<'a>(p: &'a Program, args: &'a [Expr]) -> BTreeSet<String> {
    // The request and refresh interval are evaluated at dispatch. The
    // fallback (index 2) is lazy and must never block the request.
    let mut todo: Vec<_> = args.iter().take(2).chain(args.get(3)).collect();
    let mut seen = BTreeSet::new();
    let mut deps = BTreeSet::new();
    while let Some(e) = todo.pop() {
        match e {
            Expr::Ident(id) if seen.insert(id.as_str()) => {
                if let Some(s) = p.find(id) {
                    if matches!(&s.expr, Expr::Call { name, .. } if name == "Query") {
                        deps.insert(id.clone());
                    } else {
                        todo.push(&s.expr);
                    }
                }
            }
            Expr::Member { object, .. } | Expr::Unary { expr: object, .. } => todo.push(object),
            Expr::Index {
                object: left,
                index: right,
            }
            | Expr::Binary { left, right, .. } => {
                todo.push(left);
                todo.push(right);
            }
            Expr::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                todo.push(cond);
                todo.push(then_expr);
                todo.push(else_expr);
            }
            Expr::Array(xs) | Expr::Call { args: xs, .. } | Expr::Function { args: xs, .. } => {
                todo.extend(xs)
            }
            Expr::Object(kvs) => todo.extend(kvs.iter().map(|(_, v)| v)),
            _ => {}
        }
    }
    deps
}

impl Tools {
    fn initialize(&mut self, p: &Program) {
        self.initialized = true;
        for stmt in p.statements.iter().filter(|s| !s.is_var) {
            if let Expr::Call { name, args } = &stmt.expr {
                if name == "Mutation" {
                    self.mutations.entry(stmt.name.clone()).or_default();
                } else if name == "Query" {
                    self.queries.insert(
                        stmt.name.clone(),
                        Query {
                            deps: dependencies(p, args),
                            ..Query::default()
                        },
                    );
                }
            }
        }
        let mut ready = BTreeSet::new();
        loop {
            let before = ready.len();
            for (name, q) in &self.queries {
                if !ready.contains(name) && q.deps.is_subset(&ready) {
                    ready.insert(name.clone());
                    self.order.push(name.clone());
                }
            }
            if ready.len() == before {
                break;
            }
        }
        // Only cyclic nodes or their dependents remain. Never dispatch them.
        for (name, q) in &mut self.queries {
            if !ready.contains(name) {
                q.state.finish(Err("query-cycle".into()));
            }
        }
    }

    pub(crate) fn invalidate(&mut self) {
        for q in self.queries.values_mut() {
            q.refresh = true;
        }
    }
}

// Polled results bypass CheckedHost::query. Bound each snapshot before it
// can enter the cache, including error strings supplied by the host.
fn charge_result(
    host: &mut CheckedHost<'_>,
    result: &Result<Value, String>,
    offset: usize,
) -> Result<(), Diagnostic> {
    match result {
        Ok(data) => host.budget.value(data, 1),
        Err(error) => host.budget.text(error),
    }
    .map_err(|e| e.at(offset))
}

impl Runtime {
    pub fn tool_state(&self, name: &str) -> Option<&ResultState> {
        if self.sampled {
            return None;
        }
        let tools = &self.tools;
        tools
            .queries
            .get(name)
            .map(|q| &q.state)
            .or_else(|| tools.mutations.get(name))
    }

    pub fn tool_notice(&self) -> Option<String> {
        if self.sampled {
            return None;
        }
        let tools = &self.tools;
        let mut loading = None;
        for (name, state) in tools
            .mutations
            .iter()
            .chain(tools.queries.iter().map(|(n, q)| (n, &q.state)))
        {
            if let Some(error) = &state.error {
                return Some(format!("Error: {name} - {error}"));
            }
            if state.status == Status::Loading {
                loading = Some(format!("Loading {name}..."));
            }
        }
        loading
    }

    pub(crate) fn tool_reference(
        &self,
        id: &str,
        expr: &Expr,
        p: &Program,
        host: &mut CheckedHost<'_>,
        depth: usize,
    ) -> Option<Value> {
        if self.sampled {
            return None;
        }
        let tools = &self.tools;
        let Expr::Call { name, args } = expr else {
            return None;
        };
        match name.as_str() {
            // Static dependencies order the poll. Only a query actually read
            // by this request must be ready, including in a ternary interval.
            "Query"
                if host.polling_request
                    && tools
                        .queries
                        .get(id)
                        .is_none_or(|q| q.state.status != Status::Success) =>
            {
                Some(host.pending_value())
            }
            "Query" => Some(
                tools
                    .queries
                    .get(id)
                    .and_then(|q| q.state.data.clone())
                    .unwrap_or_else(|| {
                        // A missing snapshot is distinct from a loaded Null.
                        // Keep the window pollable while its props are pending.
                        let fallback = args
                            .get(2)
                            .map(|e| self.eval_value(e, p, host, depth + 1))
                            .unwrap_or(Value::Null);
                        match fallback {
                            Value::Null => host.pending_value(),
                            value => value,
                        }
                    }),
            ),
            "Mutation" => Some(
                tools
                    .mutations
                    .get(id)
                    .cloned()
                    .unwrap_or_default()
                    .object(),
            ),
            _ => None,
        }
    }

    pub(crate) fn defer_review(
        &mut self,
        id: Option<&str>,
        tool: String,
        args: Value,
        rest: &[ResolvedAction],
    ) {
        if self.tools.job.is_some() || self.tools.review.is_some() {
            return;
        }
        if let Some(id) = id {
            let state = self.tools.mutations.entry(id.into()).or_default();
            state.data = None;
            state.start();
        }
        self.tools.review = Some(ReviewCall {
            tool,
            args,
            binding: id.map(String::from),
            rest: rest.to_vec(),
        });
    }

    pub fn take_review(&mut self) -> Option<ReviewCall> {
        self.tools.review.take()
    }

    pub fn finish_review(
        &mut self,
        call: ReviewCall,
        result: Result<Value, &'static str>,
    ) -> Vec<ResolvedAction> {
        let success = result.is_ok();
        if let Some(id) = call.binding {
            self.tools
                .mutations
                .entry(id)
                .or_default()
                .finish(result.map_err(String::from));
        }
        self.tools.invalidate();
        if success {
            call.rest
        } else {
            Vec::new()
        }
    }

    // True suspends the rest of this action list. A failed mutation drops it.
    pub(crate) fn schedule(
        &mut self,
        id: &str,
        p: &Program,
        (tool, args): (String, Value),
        rest: &[ResolvedAction],
    ) -> bool {
        let Some(Expr::Call { name, .. }) = p.find(id).map(|s| &s.expr) else {
            return false;
        };
        let tools = &mut self.tools;
        if !tools.initialized {
            tools.initialize(p);
        }
        if name == "Query" {
            if let Some(q) = tools.queries.get_mut(id) {
                q.refresh = true;
            }
            return false;
        }
        if name != "Mutation" {
            return false;
        }
        if tools.job.is_some() {
            return true;
        }
        let state = tools.mutations.entry(id.into()).or_default();
        state.data = None;
        state.start();
        tools.job = Some(Job {
            name: id.into(),
            tool,
            args,
            rest: rest.to_vec(),
        });
        true
    }

    pub fn poll_tools(
        &mut self,
        p: &Program,
        host: &mut dyn KernelHost,
        now_ms: u64,
    ) -> Result<Vec<ResolvedAction>, Diagnostic> {
        let t = &self.tools;
        if self.sampled || (t.initialized && t.job.is_none() && t.order.is_empty()) {
            return Ok(Vec::new());
        }
        let mut host = CheckedHost::new(host, preflight(p, self)?);
        let tools = &mut self.tools;
        if !tools.initialized {
            tools.initialize(p);
        }
        if let Some(job) = tools.job.take() {
            let result = host.inner.mutate(&job.tool, &job.args);
            let offset = p.find(&job.name).map_or(0, |s| s.offset);
            charge_result(&mut host, &result, offset)?;
            let success = result.is_ok();
            tools.mutations.entry(job.name).or_default().finish(result);
            if success {
                // Host calls don't declare a write set. Invalidate all named
                // queries, then refetch in dependency order on later polls.
                tools.invalidate();
                return Ok(job.rest);
            }
            return Ok(Vec::new());
        }
        host.polling_request = true;
        let order = tools.order.clone();
        for id in order {
            let Some(Expr::Call { args, .. }) = p.find(&id).map(|s| &s.expr) else {
                continue;
            };
            let pending = host.pending;
            let offset = p.find(&id).map_or(0, |s| s.offset);
            let mut eval = |i: usize| {
                args.get(i)
                    .map(|e| self.eval_value(e, p, &mut host, 0))
                    .unwrap_or(Value::Null)
            };
            let name = eval(0);
            let params = eval(1);
            let interval = eval(3);
            host.check(offset)?;
            if host.pending != pending {
                continue;
            }
            let Value::Str(name) = name else {
                return Err(Diagnostic::syntax("expected query name").at(offset));
            };
            let request = (name, params);
            let interval = match interval {
                Value::Null => None,
                Value::Num(n) if n.is_finite() => (n > 0.0).then_some(n),
                _ => {
                    return Err(Diagnostic::syntax("expected a finite refresh interval").at(offset))
                }
            };
            let tools = &mut self.tools;
            let Some(q) = tools.queries.get_mut(&id) else {
                continue;
            };
            if q.refresh
                || q.request.as_ref() != Some(&request)
                || q.due.is_some_and(|due| now_ms >= due)
            {
                // Replacing a queued request drops stale arguments before I/O.
                q.state.start();
                q.request = Some(request);
                q.due = None;
                q.refresh = false;
            } else if q.state.status == Status::Loading {
                let result = host.inner.fetch(&request.0, &request.1);
                charge_result(&mut host, &result, offset)?;
                q.state.finish(result);
                // Dependent queries can read this snapshot in this very poll.
                // Bound its expansion before evaluating their arguments.
                q.due = interval.map(|s| now_ms.saturating_add(((s * 1000.0) as u64).max(1)));
                host.budget = preflight(p, self)?;
            }
        }
        Ok(Vec::new())
    }
}
