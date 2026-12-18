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

struct Task {
    name: String,
    module: String,
    revision: u64,
    hz: u32,
    paused: bool,
    last_tick: u64,
    runs: u64,
    result: Option<Result<i32, VmError>>,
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
            result: None,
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
            task.result = None;
        }
    }

    pub fn poll(
        &mut self,
        now: u64,
        timer_hz: u32,
        mut run: impl FnMut(&str, i32) -> Option<Result<i32, VmError>>,
    ) {
        for task in &mut self.tasks {
            let period = (timer_hz / task.hz.max(1)).max(1);
            if task.paused || now.saturating_sub(task.last_tick) < u64::from(period) {
                continue;
            }
            task.last_tick = now;
            task.result = run(&task.module, task.runs.wrapping_add(1) as i32);
            if task.result.is_some() {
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
            (
                "last",
                match &t.result {
                    Some(Ok(n)) => Value::Num((*n).into()),
                    _ => Value::Null,
                },
            ),
            ("fault", Value::Bool(matches!(t.result, Some(Err(_))))),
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
