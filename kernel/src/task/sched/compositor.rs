//! Synchronous, PID-bound desktop service. Only the desktop task submits scenes.
//! No locks or framebuffer pointers survive the transition to ring 3.
use super::*;
use crate::gfx::Rect;

struct Exchange {
    pid: u32,
    request: Vec<u8>,
    response: Vec<u8>,
}

static DISPLAY: Mutex<Exchange> = Mutex::new(Exchange {
    pid: 0,
    request: Vec::new(),
    response: Vec::new(),
});

pub struct Scene {
    pub target: Option<usize>,
    pub active: Option<usize>,
    pub spans: Vec<(usize, Rect)>,
}

pub(super) fn enter(rsp: u64) -> u64 {
    let mut s = SCHED.lock();
    if s.current != 0 {
        return rsp;
    }
    let pid = DISPLAY.lock().pid;
    if let Some(i) = s.tasks.iter().position(|t| {
        t.pid == pid && !t.stopped && matches!(t.state, TaskState::Display | TaskState::Ready)
    }) {
        s.tasks[0].saved_rsp = rsp;
        s.tasks[0].state = TaskState::Ready;
        return s.resume(i);
    }
    rsp
}

pub(super) fn exchange(s: &mut Scheduler, f: &mut TrapFrame, rsp: u64) -> u64 {
    let mut x = DISPLAY.lock();
    let t = &s.tasks[s.current];
    f.rax = (-1i64) as u64;
    if x.pid != t.pid || x.request.is_empty() {
        return rsp;
    }
    let img = t.image.as_ref().unwrap();
    if f.rdi == 0 && f.rdx >= x.request.len() as u64 {
        if img.copy_to_user(f.rsi, &x.request).is_some() {
            f.rax = 0;
        }
    } else if f.rdi == 1 && (8..=81928).contains(&f.rdx) && (f.rdx - 8) % 20 == 0 {
        x.response.resize(f.rdx as usize, 0);
        if !img.copy_from_user(f.rsi, &mut x.response) {
            x.response.clear();
            return rsp;
        }
        f.rax = 0;
        x.request.clear();
        let current = s.current;
        s.tasks[current].saved_rsp = rsp;
        s.tasks[current].state = TaskState::Display;
        return s.resume(0);
    }
    rsp
}

fn transact(request: Vec<u8>) -> Option<Vec<u8>> {
    if !SCHED_ACTIVE.load(Ordering::Acquire) {
        return None;
    }
    let bytes = crate::boot_asset(b"compositor.elf")?;
    gdt_idt::without_interrupts(|| {
        let pid = {
            let mut s = SCHED.lock();
            let mut x = DISPLAY.lock();
            if s.current != 0 {
                return None;
            }
            if !s
                .tasks
                .iter()
                .any(|t| t.pid == x.pid && t.state == TaskState::Display)
            {
                x.pid = s.spawn(
                    "kui-wm",
                    Program::Linux {
                        bytes,
                        argv: &["kui-wm"],
                    },
                )?;
                let t = s.tasks.iter_mut().find(|t| t.pid == x.pid)?;
                t.files = Some(Files::new(None));
                t.state = TaskState::Display;
                crate::serial_println!("[wm] userspace compositor pid={}", x.pid);
            }
            x.request = request;
            x.response.clear();
            x.pid
        };
        // A timer can preempt the service. Bound retries and let the next
        // frame recreate a failed service without losing client windows.
        for _ in 0..3 {
            unsafe {
                core::arch::asm!("int 0x80",inout("rax") 0x4b03u64 => _);
            }
            let mut x = DISPLAY.lock();
            if !x.response.is_empty() {
                return Some(core::mem::take(&mut x.response));
            }
        }
        kill_user(pid);
        None
    })
}

// A negative count denotes a pointer drag. Rect fields encode the lower
// bounds and grab offset, while width and height contain the upper bounds.
pub fn drag(mouse: (i32, i32), offset: (i32, i32), min: (i32, i32), max: (i32, i32)) -> (i32, i32) {
    let request = [
        max.0, max.1, mouse.0, mouse.1, -1, min.0, min.1, offset.0, offset.1,
    ]
    .into_iter()
    .flat_map(i32::to_le_bytes)
    .collect();
    if let Some(r) = transact(request) {
        let x = i32::from_le_bytes(r[..4].try_into().unwrap());
        let y = i32::from_le_bytes(r[4..8].try_into().unwrap());
        if (min.0..=max.0).contains(&x) && (min.1..=max.1).contains(&y) {
            return (x, y);
        }
    }
    (
        (mouse.0 + offset.0).clamp(min.0, max.0),
        (mouse.1 + offset.1).clamp(min.1, max.1),
    )
}

pub fn compose(screen: Rect, mx: i32, my: i32, windows: &[Rect]) -> Option<Scene> {
    if !SCHED_ACTIVE.load(Ordering::Acquire) || windows.is_empty() || windows.len() > 64 {
        return None;
    }

    let mut request = Vec::with_capacity(20 + windows.len() * 16);
    for v in [screen.w, screen.h, mx, my, windows.len() as i32] {
        request.extend(v.to_le_bytes());
    }
    for r in windows {
        for v in [r.x, r.y, r.w, r.h] {
            request.extend(v.to_le_bytes());
        }
    }
    let response = transact(request)?;
    let read = |b: &[u8]| i32::from_le_bytes(b[..4].try_into().unwrap());
    let index = |v: i32| match v {
        -1 => Some(None),
        n if windows.get(n as usize).is_some_and(|r| r.w > 0 && r.h > 0) => Some(Some(n as usize)),
        _ => None,
    };
    let mut scene = Scene {
        target: index(read(&response))?,
        active: index(read(&response[4..]))?,
        spans: Vec::new(),
    };
    for row in response[8..].chunks_exact(20) {
        let i = index(read(row))??;
        let r = Rect::new(
            read(&row[4..]),
            read(&row[8..]),
            read(&row[12..]),
            read(&row[16..]),
        );
        if r.x < 0
            || r.y < 0
            || r.w <= 0
            || r.h <= 0
            || r.x.checked_add(r.w)? > screen.w
            || r.y.checked_add(r.h)? > screen.h
            || windows[i].intersect(r) != Some(r)
        {
            return None;
        }
        scene.spans.push((i, r));
    }
    Some(scene)
}

#[cfg(feature = "selftest")]
pub fn check() {
    let mut last = 0;
    for _ in 0..2 {
        let screen = Rect::new(0, 0, 100, 100);
        assert_eq!(drag((18, 220), (-2, 2), (10, 10), (100, 100)), (16, 100));
        let scene = compose(screen, 40, 40, &[screen, Rect::new(30, 30, 100, 100)]).unwrap();
        assert_eq!(scene.target, Some(1));
        assert_eq!(scene.active, Some(1));
        for (id, area) in [(0, 5100), (1, 4900)] {
            assert_eq!(
                scene
                    .spans
                    .iter()
                    .filter(|(i, _)| *i == id)
                    .map(|(_, r)| r.w * r.h)
                    .sum::<i32>(),
                area
            );
        }
        assert_eq!(compose(screen, 5, 5, &[screen]).unwrap().target, Some(0));
        let pid = gdt_idt::without_interrupts(|| DISPLAY.lock().pid);
        assert_ne!(last, pid);
        assert!(kill_user(pid));
        last = pid;
    }
    crate::serial_println!("KUI_TEST compositor=ok restart=ok");
}
