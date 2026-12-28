//! One native process per controlling PTY. Only bundled programs are
//! admitted while the Xenon machine model lacks full protection checks.
mod check;
pub mod command;
mod files;
mod image;
mod io;
pub mod scheduler;

use super::usb_browser::Browser;

use crate::pty::Handle;
use alloc::vec::Vec;
use core::arch::asm;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use image::{Image, EXEC, PAGE, SP, WRITE};

const UPPER: &[u8] = include_bytes!("../../../../../build/xenon/upper.elf");

#[derive(Default)]
#[repr(C)]
struct Context {
    r: [u64; 32],
    pc: u64,
    lr: u64,
    ctr: u64,
    xer: u64,
    cr: u64,
    msr: u64,
}

// transition.S uses byte offsets into this frame.
const _: () = {
    assert!(core::mem::offset_of!(Context, pc) == 256);
    assert!(core::mem::offset_of!(Context, msr) == 296);
};

extern "C" {
    fn xenon_enter(ctx: *mut Context, sdr1: usize, slb: usize, hw: usize) -> usize;
}

fn sync_code(addr: usize) {
    unsafe {
        asm!("dcbst 0,{a}", "sync", "icbi 0,{a}", "sync", "isync", a=in(reg) addr);
    }
}

macro_rules! vectors {
    ($($offset:literal => $handler:ident),*) => {{
        extern "C" { $(fn $handler();)* }
        $(
            let dest = $handler as *const () as usize;
            assert!(dest < 0x0200_0000);
            unsafe { ($offset as *mut u32).write_volatile(0x4800_0002 | dest as u32); }
            sync_code($offset);
        )*
    }}
}

#[repr(C, align(262144))]
struct Table([u64; 32768]);

static XENON: AtomicBool = AtomicBool::new(false);
// Never reuse a virtual segment ID. A translation cached on a previous
// dispatch cannot address a different process, even after heap reuse.
static NEXT: AtomicU32 = AtomicU32::new(1);

const SYS_EXIT: u64 = 1;
const SYS_READ: u64 = 3;
const SYS_WRITE: u64 = 4;
const SYS_OPEN: u64 = 5;
const SYS_CLOSE: u64 = 6;
const SYS_GETPID: u64 = 20;
const SYS_IOCTL: u64 = 54;
const TIOCGWINSZ: u64 = 0x4008_7468;
const CR0_SO: u64 = 1 << 28;

#[derive(Debug, PartialEq)]
pub enum State {
    Ready,
    Preempted,
    Blocked,
    Exit(u64),
    Fault(usize),
}

pub struct Process {
    ctx: Context,
    image: Image,
    table: Vec<Table>,
    pid: u32,
    pub master: Handle,
    slave: Handle,
    blocked: bool,
    files: files::Files,
    input: Option<io::Endpoint>,
    output: Option<io::Endpoint>,
}

impl Process {
    fn upper() -> Result<Self, image::Error> {
        Self::new(Image::load(UPPER)?)
    }

    fn new(mut image: Image) -> Result<Self, image::Error> {
        let pid = NEXT
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .map_err(|_| image::Error::NoMemory)?;
        let vsid = pid as usize;
        let mut ctx = Context {
            pc: image.entry as u64,
            ..Default::default()
        };
        ctx.r[1] = SP as u64;
        ctx.r[12] = ctx.pc;
        let mut table = Vec::<Table>::new();
        table
            .try_reserve_exact(1)
            .map_err(|_| image::Error::NoMemory)?;
        // One 256 KiB hashed page table. All 256 page offsets hash to
        // distinct primary groups. Use the first 16-byte entry in each.
        unsafe {
            table.as_mut_ptr().write_bytes(0, 1);
            table.set_len(1);
        }
        let base = image.memory().as_mut_ptr() as usize;
        for (i, &f) in image.flags.iter().enumerate() {
            if f == 0 {
                continue;
            }
            let idx = ((vsid ^ i) & 2047) * 16;
            let phys = base + i * PAGE;
            if f & EXEC != 0 {
                for p in (phys..phys + PAGE).step_by(128) {
                    sync_code(p);
                }
            }
            let pp = if f & WRITE != 0 { 2 } else { 3 };
            let nx = if f & EXEC == 0 { 4 } else { 0 };
            table[0].0[idx] = ((vsid << 12) | 1) as u64;
            table[0].0[idx + 1] = (phys | 0x190 | pp | nx) as u64;
        }
        let master = Handle::new(0, pid);
        master.set_locked(false);
        let slave = master.open_slave(0).unwrap();
        slave.claim(pid, pid).unwrap();
        master.set_locked(true);
        Ok(Self {
            ctx,
            image,
            table,
            pid,
            master,
            slave,
            blocked: false,
            files: files::Files::default(),
            input: None,
            output: None,
        })
    }

    // Stop at each syscall so even a process issuing syscalls in a loop
    // cannot starve the USB and compositor poll.
    fn step(&mut self, browser: &mut Browser) -> State {
        if self.master.take_signal().is_some() {
            return State::Exit(130);
        }
        if !self.blocked {
            // CPU 0 is the only dispatcher. Neither allocation moves until
            // the exception stub restores the real-mode kernel stack.
            let vector = unsafe {
                xenon_enter(
                    &mut self.ctx,
                    self.table.as_ptr() as usize,
                    ((self.pid as usize) << 12) | 0x400,
                    XENON.load(Ordering::Relaxed) as usize,
                )
            };
            match vector {
                0x900 => return State::Preempted,
                0xc00 if self.ctx.r[0] == SYS_EXIT => return State::Exit(self.ctx.r[3]),
                0xc00 => (),
                _ => return State::Fault(vector),
            }
        }
        let result = self.syscall(browser);
        self.blocked = result == Err(-11);
        if self.blocked {
            return State::Blocked;
        }
        self.ctx.cr &= !CR0_SO;
        self.ctx.r[3] = match result {
            Ok(n) => n as u64,
            Err(e) => {
                self.ctx.cr |= CR0_SO;
                (-e) as u64
            }
        };
        State::Ready
    }
}

pub fn init(hw: bool, test: bool) {
    XENON.store(hw, Ordering::Relaxed);
    vectors!(0x300=>xenon_trap_300,0x380=>xenon_trap_380,0x400=>xenon_trap_400,0x480=>xenon_trap_480,
        0x500=>xenon_trap_500,0x600=>xenon_trap_600,0x700=>xenon_trap_700,0x800=>xenon_trap_800,
        0x900=>xenon_trap_900,0xc00=>xenon_trap_c00,0xd00=>xenon_trap_d00,0xf20=>xenon_trap_f20);
    if test {
        check::run(hw);
    }
}
