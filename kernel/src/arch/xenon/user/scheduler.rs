//! CPU 0 rotates through jobs and through the runnable stages of each job.
//! One dispatch ends on a syscall, a timer tick, a fault or an exit.
use super::{
    command::{Pipeline, MAX_PROCESSES},
    image, Browser, Handle, Image, Process, State, UPPER,
};
use alloc::{collections::VecDeque, string::String};

pub struct Job {
    pub id: u32,
    pub name: String,
    input: Handle,
    tasks: VecDeque<Process>,
}

impl Job {
    pub fn runnable(&self) -> bool {
        self.tasks.iter().any(Process::runnable)
    }
}

#[derive(Default)]
pub struct Scheduler {
    queue: VecDeque<Job>,
    size: [u16; 4],
}

#[derive(Debug, PartialEq)]
pub enum Event {
    Idle,
    Progress,
    Preempted,
    Finished(u32, u64),
}

impl Scheduler {
    pub fn jobs(&self) -> impl Iterator<Item = &Job> {
        self.queue.iter()
    }

    pub fn resize(&mut self, size: [u16; 4]) {
        if self.size == size {
            return;
        }
        self.size = size;
        for job in &self.queue {
            for p in &job.tasks {
                p.master.resize(size);
            }
        }
    }

    pub fn spawn(&mut self, pipeline: Pipeline<'_>, name: &str) -> Result<u32, &'static str> {
        let live: usize = self.queue.iter().map(|j| j.tasks.len()).sum();
        if pipeline.stages.is_empty() || live + pipeline.stages.len() > MAX_PROCESSES {
            return Err("Too many programs.");
        }
        // Build the complete job before publishing any of its stages.
        // Dropping a partial job closes its pipe endpoints.
        let mut tasks = VecDeque::<Process>::new();
        for (program, arg) in pipeline.stages {
            let mut p = load(program, arg).map_err(|err| match err {
                image::Error::Invalid => "Invalid program.",
                image::Error::NoMemory => "Not enough memory.",
            })?;
            p.master.resize(self.size);
            if let Some(prev) = tasks.back_mut() {
                prev.connect(&mut p).map_err(|_| "No free pipes.")?;
            }
            tasks.push_back(p);
        }
        let first = &tasks[0];
        let id = first.pid;
        self.queue.push_back(Job {
            id,
            name: name.into(),
            input: first.master.clone(),
            tasks,
        });
        Ok(id)
    }

    pub fn send(&self, id: u32, bytes: &[u8]) -> bool {
        self.jobs()
            .find(|job| job.id == id)
            .is_some_and(|j| j.input.write(bytes) == Ok(bytes.len() as i64))
    }

    pub fn kill(&mut self, id: u32) -> bool {
        let before = self.queue.len();
        self.queue.retain(|job| job.id != id);
        before != self.queue.len()
    }

    pub fn tick(&mut self, browser: &mut Browser, mut output: impl FnMut(u32, &[u8])) -> Event {
        let Some(i) = self.queue.iter().position(Job::runnable) else {
            return Event::Idle;
        };
        self.queue.rotate_left(i);
        let mut job = self.queue.pop_front().unwrap();
        let index = job.tasks.iter().position(Process::runnable).unwrap();
        job.tasks.rotate_left(index);
        let mut p = job.tasks.pop_front().unwrap();
        let state = p.step(browser);
        let _ = p.master.read(4096, false, |bytes| {
            output(job.id, bytes);
            true
        });
        let preempted = state == State::Preempted;
        match state {
            // Never let a downstream save see clean EOF after producer failure.
            State::Fault(_) => return Event::Finished(job.id, 139),
            State::Exit(n) if n != 0 || job.tasks.is_empty() => return Event::Finished(job.id, n),
            State::Exit(_) => (),
            _ => job.tasks.push_back(p),
        }
        self.queue.push_back(job);
        if preempted {
            Event::Preempted
        } else {
            Event::Progress
        }
    }
}

fn load(name: &str, arg: &str) -> Result<Process, image::Error> {
    macro_rules! elf {
        ($name:literal) => {
            include_bytes!(concat!("../../../../../build/xenon/", $name, ".elf"))
        };
    }
    let bytes: &[u8] = match name {
        "upper" => UPPER,
        "show" => elf!("show"),
        "save" => elf!("save"),
        "say" => elf!("say"),
        "copy" => elf!("copy"),
        "count" => elf!("count"),
        _ => return Err(image::Error::Invalid),
    };
    let mut image = Image::load(bytes)?;
    if arg.len() > 1024 {
        return Err(image::Error::Invalid);
    }
    // The lowest stack page is zeroed and the stack grows down from SP.
    let args = image::STACK_START;
    image
        .buffer(args, arg.len(), true)
        .map_err(|_| image::Error::Invalid)?
        .copy_from_slice(arg.as_bytes());
    let mut process = Process::new(image)?;
    process.ctx.r[3] = args as u64;
    process.ctx.r[4] = arg.len() as u64;
    Ok(process)
}
