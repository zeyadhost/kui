//! Volatile VM tasks. Only the desktop owns the scheduler and can commit an edit.
use alloc::{format, string::String, vec, vec::Vec};
use openui_core::{Value, VmError};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    Pause,
    Resume,
    Rate(u32),
    Stop,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Edit {
    Task {
        name: String,
        module: String,
        revision: u64,
        hz: u32,
        operation: Operation,
    },
    Timer {
        from: u32,
        to: u32,
    },
}

impl Edit {
    pub fn handles(tool: &str) -> bool {
        matches!(
            tool,
            "task.pause" | "task.resume" | "task.rate" | "task.stop" | "pit.set_hz"
        )
    }

    pub fn effect(&self) -> String {
        match self {
            Self::Task {
                name,
                module,
                hz,
                operation,
                ..
            } => {
                let target = format!("task {name:?} (module {module:?}, {hz} Hz)");
                match operation {
                    Operation::Pause => format!("Pause {target}."),
                    Operation::Resume => format!("Resume {target}."),
                    Operation::Rate(rate) => format!("Set {target} to {rate} Hz."),
                    Operation::Stop => format!("Remove {target}. Keep its module loaded."),
                }
            }
            Self::Timer { from, to } => format!("Change the system timer from {from} to {to} Hz."),
        }
    }
}

enum Outcome {
    Value(i32),
    Skipped,
    Fault,
    #[cfg(not(all(target_os = "none", target_arch = "x86_64")))]
    KeepLastOnFault,
}

struct Task {
    name: String,
    module: String,
    revision: u64,
    hz: u32,
    paused: bool,
    last_tick: u64,
    runs: u64,
    last: Option<i32>,
    fault: bool,
}

#[derive(Default)]
pub struct Scheduler {
    tasks: Vec<Task>,
    // Never reuse an identity after stop/reinstall, even with the same names.
    revision: u64,
}

fn rate(args: &Value, min: u32, max: u32) -> Result<u32, &'static str> {
    if let Value::Num(n) = args.get_field("hz") {
        let hz = n as u32;
        if (min..=max).contains(&hz) && n == f64::from(hz) {
            return Ok(hz);
        }
    }
    Err("invalid rate")
}

impl Scheduler {
    pub fn count(&self) -> usize {
        self.tasks.len()
    }

    pub fn schedule(&mut self, name: String, module: String, hz: u32, now: u64) {
        self.revision += 1;
        let next = Task {
            name,
            module,
            revision: self.revision,
            hz,
            paused: false,
            last_tick: now,
            runs: 0,
            last: None,
            fault: false,
        };
        if let Some(task) = self.tasks.iter_mut().find(|t| t.name == next.name) {
            *task = next;
        } else {
            self.tasks.push(next);
        }
    }

    pub fn module_replaced(&mut self, module: &str) {
        self.revision += 1;
        for task in self.tasks.iter_mut().filter(|t| t.module == module) {
            task.revision = self.revision;
            task.last = None;
            task.fault = false;
        }
    }

    pub fn poll(
        &mut self,
        now: u64,
        timer_hz: u32,
        mut run: impl FnMut(&str, i32) -> Option<Result<i32, VmError>>,
    ) {
        self.dispatch(now, timer_hz, |module, step, _| match run(module, step) {
            Some(Ok(n)) => Outcome::Value(n),
            Some(Err(_)) => Outcome::Fault,
            None => Outcome::Skipped,
        });
    }

    fn dispatch(
        &mut self,
        now: u64,
        timer_hz: u32,
        mut run: impl FnMut(&str, i32, u64) -> Outcome,
    ) {
        for task in &mut self.tasks {
            let period = (timer_hz / task.hz.max(1)).max(1);
            let elapsed = now.saturating_sub(task.last_tick);
            if task.paused || elapsed < u64::from(period) {
                continue;
            }
            task.last_tick = now;
            let outcome = run(&task.module, task.runs.wrapping_add(1) as i32, elapsed);
            task.fault = !matches!(outcome, Outcome::Value(_) | Outcome::Skipped);
            task.last = match outcome {
                Outcome::Value(n) => Some(n),
                #[cfg(not(all(target_os = "none", target_arch = "x86_64")))]
                Outcome::KeepLastOnFault => task.last,
                _ => None,
            };
            if !matches!(outcome, Outcome::Skipped) {
                task.runs += 1;
            }
        }
    }

    pub fn list(&self) -> Value {
        let column = |f: fn(&Task) -> Value| Value::Array(self.tasks.iter().map(f).collect());
        Value::object_from(vec![
            ("names", column(|t| Value::Str(t.name.clone()))),
            ("modules", column(|t| Value::Str(t.module.clone()))),
            ("hz", column(|t| Value::Num(t.hz.into()))),
            ("runs", column(|t| Value::Num(t.runs as f64))),
            ("paused", column(|t| Value::Bool(t.paused))),
        ])
    }

    pub fn detail(&self, name: &str) -> Value {
        let Some(t) = self.tasks.iter().find(|t| t.name == name) else {
            return Value::object_from(vec![("present", Value::Bool(false))]);
        };
        Value::object_from(vec![
            ("present", Value::Bool(true)),
            ("module", Value::Str(t.module.clone())),
            ("hz", Value::Num(t.hz.into())),
            ("runs", Value::Num(t.runs as f64)),
            ("paused", Value::Bool(t.paused)),
            ("last", t.last.map_or(Value::Null, |n| Value::Num(n.into()))),
            ("fault", Value::Bool(t.fault)),
        ])
    }

    pub fn propose(&self, tool: &str, args: &Value, timer_hz: u32) -> Result<Edit, &'static str> {
        if tool == "pit.set_hz" {
            return Ok(Edit::Timer {
                from: timer_hz,
                to: rate(args, 20, 1000)?,
            });
        }
        let Value::Str(name) = args.get_field("name") else {
            return Err("expected task name");
        };
        let task = self
            .tasks
            .iter()
            .find(|t| t.name == name)
            .ok_or("task not found")?;
        let operation = match tool {
            "task.pause" if !task.paused => Operation::Pause,
            "task.resume" if task.paused => Operation::Resume,
            "task.rate" => Operation::Rate(rate(args, 1, 100)?),
            "task.stop" => Operation::Stop,
            _ => return Err("invalid task operation"),
        };
        Ok(Edit::Task {
            name,
            module: task.module.clone(),
            revision: task.revision,
            hz: task.hz,
            operation,
        })
    }

    pub fn apply(
        &mut self,
        edit: Edit,
        now: u64,
        timer_hz: u32,
        set_timer: impl FnOnce(u32),
    ) -> Result<Value, &'static str> {
        match edit {
            Edit::Timer { from, to } => {
                if from != timer_hz {
                    return Err("timer changed during review");
                }
                set_timer(to);
                Ok(Value::Num(to.into()))
            }
            Edit::Task {
                name,
                revision,
                operation,
                ..
            } => {
                let task = self
                    .tasks
                    .iter_mut()
                    .find(|t| t.name == name && t.revision == revision)
                    .ok_or("task changed during review")?;
                self.revision += 1;
                task.revision = self.revision;
                task.last_tick = now;
                match operation {
                    Operation::Pause => task.paused = true,
                    Operation::Resume => task.paused = false,
                    Operation::Rate(hz) => task.hz = hz,
                    Operation::Stop => self.tasks.retain(|t| t.name != name),
                }
                Ok(Value::Bool(true))
            }
        }
    }
}

// Only the offline host has synchronous task controls. Keep them unavailable to
// the connected kernel, where edits require a reviewed revision.
#[cfg(not(all(target_os = "none", target_arch = "x86_64")))]
impl Scheduler {
    pub fn entries(&self) -> impl Iterator<Item = (&str, u32)> {
        self.tasks.iter().map(|t| (t.name.as_str(), t.hz))
    }

    pub fn install(&mut self, name: String, module: String, hz: u32) {
        if let Some(t) = self.tasks.iter_mut().find(|t| t.name == name) {
            self.revision += 1;
            t.revision = self.revision;
            t.module = module;
            t.hz = hz;
        } else {
            self.schedule(name, module, hz, 0);
        }
    }

    pub fn control(&mut self, name: &str, op: Operation) {
        let Some(t) = self.tasks.iter_mut().find(|t| t.name == name) else {
            return;
        };
        self.revision += 1;
        t.revision = self.revision;
        match op {
            Operation::Pause => t.paused = true,
            Operation::Resume => t.paused = false,
            Operation::Rate(hz) => t.hz = hz,
            Operation::Stop => self.tasks.retain(|t| t.name != name),
        }
    }

    /// The offline ABI supplies elapsed ticks and retains the last successful
    /// result across faults, including attempts to run an absent module.
    pub fn poll_elapsed(
        &mut self,
        now: u64,
        timer_hz: u32,
        mut run: impl FnMut(&str, i32) -> Option<i32>,
    ) {
        self.dispatch(now, timer_hz, |module, _, elapsed| {
            run(module, elapsed as i32).map_or(Outcome::KeepLastOnFault, Outcome::Value)
        });
    }
}
