//! Private System V queues. Possession is inherited at fork, IDs alone do
//! not grant access. The last holder dropping its capability frees the queue.
use super::*;
use alloc::sync::Arc;
use vfs::{EFAULT, EINVAL};

const NOWAIT: u64 = 0o4000;
const NOERROR: u64 = 0o10000;
const MAX_BYTES: usize = 1024;
const MAX_MESSAGES: usize = 16;
const MAX_QUEUES: usize = 8;
static NEXT: AtomicU64 = AtomicU64::new(1);

pub(super) struct Queue {
    id: u64,
    removed: bool,
    records: VecDeque<(i64, Vec<u8>)>,
}
pub(super) type Handle = Arc<Mutex<Queue>>;

impl Queue {
    fn transfer(&mut self, image: &UserImage, f: &TrapFrame) -> Result<i64, i64> {
        if self.removed {
            return Err(-43);
        } // EIDRM
        let sending = f.rax == 69;
        let n = f.rdx as usize;
        if sending {
            if n > MAX_BYTES || f.r10 & !NOWAIT != 0 {
                return Err(EINVAL);
            }
            if self.records.len() == MAX_MESSAGES {
                return Err(-11);
            }
            let mut record = Vec::new();
            record.try_reserve_exact(n + 8).map_err(|_| -12i64)?;
            record.resize(n + 8, 0);
            if !image.copy_from_user(f.rsi, &mut record) {
                return Err(EFAULT);
            }
            let kind = i64::from_le_bytes(record[..8].try_into().unwrap());
            if kind <= 0 {
                return Err(EINVAL);
            }
            self.records.push_back((kind, record));
            return Ok(0);
        }
        if f.r8 & !(NOWAIT | NOERROR) != 0 {
            return Err(EINVAL);
        }
        let wanted = f.r10 as i64;
        let pos = if wanted < 0 {
            self.records
                .iter()
                .enumerate()
                .filter(|(_, r)| r.0 <= wanted.saturating_abs())
                .min_by_key(|(_, r)| r.0)
                .map(|(i, _)| i)
        } else {
            self.records
                .iter()
                .position(|r| wanted == 0 || r.0 == wanted)
        }
        .ok_or(-42i64)?;
        let data = &self.records[pos].1;
        if data.len() - 8 > n && f.r8 & NOERROR == 0 {
            return Err(-7);
        }
        let size = n.min(data.len() - 8);
        image.copy_to_user(f.rsi, &data[..8 + size]).ok_or(EFAULT)?;
        self.records.remove(pos);
        Ok(size as i64)
    }
}
fn blocked(result: Result<i64, i64>, f: &TrapFrame) -> bool {
    (result == Err(-11) && f.r10 & NOWAIT == 0) || (result == Err(-42) && f.r8 & NOWAIT == 0)
}
impl Scheduler {
    pub(super) fn message_call(&mut self, f: &mut TrapFrame) -> u64 {
        let rsp = f as *mut _ as u64;
        let t = &mut self.tasks[self.current];
        let handles = &mut t.process.queues;
        if f.rax == 68 {
            handles.retain(|q| !q.lock().removed);
            if f.rdi != 0 || f.rsi & !0o3777 != 0 {
                return set_error(f, rsp, EINVAL);
            }
            if handles.len() >= MAX_QUEUES {
                return set_error(f, rsp, -28);
            }
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            if id > i32::MAX as u64 {
                return set_error(f, rsp, -28);
            }
            handles.push(Arc::new(Mutex::new(Queue {
                id,
                removed: false,
                records: VecDeque::with_capacity(MAX_MESSAGES),
            })));
            f.rax = id;
            return rsp;
        }
        let Some(handle) = handles.iter().find(|q| q.lock().id == f.rdi).cloned() else {
            return set_error(f, rsp, EINVAL);
        };
        let mut queue = handle.lock();
        if queue.removed {
            return set_error(f, rsp, -43);
        }
        if f.rax == 71 {
            if f.rsi != 0 {
                return set_error(f, rsp, EINVAL);
            }
            queue.removed = true;
            queue.records.clear();
            f.rax = 0;
        } else {
            let result = queue.transfer(t.image.as_ref().unwrap(), f);
            if blocked(result, f) {
                return self.switch(rsp, TaskState::Message(queue.id));
            }
            f.rax = abi(result);
            if result.is_err() {
                return rsp;
            }
        }
        // A receive can admit a blocked sender whose type matches a waiter
        // already visited. Each successful iteration retires at least one wait.
        loop {
            let mut progress = false;
            for task in &mut self.tasks {
                if task.state != TaskState::Message(queue.id) {
                    continue;
                }
                let frame = unsafe { &mut *(task.saved_rsp as *mut TrapFrame) };
                let result = queue.transfer(task.image.as_ref().unwrap(), frame);
                if !blocked(result, frame) {
                    frame.rax = abi(result);
                    task.state = TaskState::Ready;
                    progress = true;
                }
            }
            if !progress {
                break;
            }
        }
        rsp
    }
}
