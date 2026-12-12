use core::arch::{asm, x86_64::__cpuid};
use core::ptr::{read_volatile, write_volatile};

use crate::{drivers::rtc, mm::paging};

pub const TIMER_VECTOR: u8 = 0x40;
pub const WORK_VECTOR: u8 = 0x41;
pub const SPURIOUS_VECTOR: u8 = 0xff;

const IA32_APIC_BASE: u32 = 0x1b;
const APIC_ENABLE: u64 = 1 << 11;
const X2APIC_ENABLE: u64 = 1 << 10;
const EOI: u32 = 0xb0;
const SPURIOUS: u32 = 0xf0;
const LVT_TIMER: u32 = 0x320;
const INITIAL_COUNT: u32 = 0x380;
const CURRENT_COUNT: u32 = 0x390;
const DIVIDE_CONFIG: u32 = 0x3e0;
const MASKED: u32 = 1 << 16;
const PERIODIC: u32 = 1 << 17;

#[derive(Clone, Copy)]
pub struct Timer {
    access: Access,
    counter_hz: u64,
}

#[derive(Clone, Copy)]
enum Access {
    Mmio(u64),
    X2Apic,
}

impl Access {
    fn read(self, reg: u32) -> u32 {
        unsafe {
            match self {
                Self::Mmio(base) => read_volatile((base + u64::from(reg)) as *const u32),
                Self::X2Apic => read_msr(0x800 + reg / 16) as u32,
            }
        }
    }

    fn write(self, reg: u32, value: u32) {
        unsafe {
            match self {
                Self::Mmio(base) => write_volatile((base + u64::from(reg)) as *mut u32, value),
                Self::X2Apic => write_msr(0x800 + reg / 16, u64::from(value)),
            }
        }
    }
}

impl Timer {
    // Caller masks interrupts until the timer and its interrupt handler are ready.
    pub fn init() -> Option<Self> {
        let access = *LOCAL.get()?;
        access.write(LVT_TIMER, MASKED | u32::from(TIMER_VECTOR));
        access.write(DIVIDE_CONFIG, 0b0011); // Divide the APIC timer input by 16.
        access.write(INITIAL_COUNT, u32::MAX);
        let sample = rtc::measure_periodic(|| access.read(CURRENT_COUNT));
        access.write(INITIAL_COUNT, 0);
        let (start, end) = sample?;
        let counter_hz = u64::from(start.checked_sub(end)?) * 64;
        if counter_hz < 1000 {
            return None;
        }
        Some(Self { access, counter_hz })
    }

    pub fn set_rate(self, hz: u32) -> u64 {
        let count = (self.counter_hz / u64::from(hz)).min(u64::from(u32::MAX));
        self.access
            .write(LVT_TIMER, PERIODIC | u32::from(TIMER_VECTOR));
        self.access.write(INITIAL_COUNT, count as u32);
        count * 1_000_000_000 / self.counter_hz
    }

    pub fn eoi(self) {
        self.access.write(EOI, 0);
    }
}

unsafe fn read_msr(reg: u32) -> u64 {
    let (lo, hi): (u32, u32);
    asm!("rdmsr", in("ecx") reg, out("eax") lo, out("edx") hi, options(nostack));
    (u64::from(hi) << 32) | u64::from(lo)
}

unsafe fn write_msr(reg: u32, value: u64) {
    asm!("wrmsr", in("ecx") reg, in("eax") value as u32, in("edx") (value >> 32) as u32, options(nostack));
}

static LOCAL: spin::Once<Access> = spin::Once::new();

/// Map the register bank once on the BSP. Each CPU sees its own registers.
pub fn init_local() -> Option<u32> {
    if __cpuid(1).edx & (1 << 9) == 0 {
        return None;
    }
    let base = unsafe { read_msr(IA32_APIC_BASE) };
    if base & APIC_ENABLE == 0 {
        unsafe { write_msr(IA32_APIC_BASE, base | APIC_ENABLE) };
    }
    let access = *LOCAL.call_once(|| {
        if base & X2APIC_ENABLE != 0 {
            Access::X2Apic
        } else {
            Access::Mmio(paging::map_mmio(base & 0x000f_ffff_ffff_f000, 4096))
        }
    });
    if matches!(access, Access::X2Apic) != (base & X2APIC_ENABLE != 0) {
        return None;
    }
    access.write(SPURIOUS, (1 << 8) | u32::from(SPURIOUS_VECTOR));
    let id = access.read(0x20);
    Some(match access {
        Access::Mmio(_) => id >> 24,
        Access::X2Apic => id,
    })
}

pub fn init_worker() -> Option<u32> {
    let id = init_local()?;
    let access = *LOCAL.get()?;
    for reg in [LVT_TIMER, 0x350, 0x360] {
        access.write(reg, MASKED);
    }
    access.write(0x80, 0); // task priority
    Some(id)
}

pub fn eoi() {
    if let Some(access) = LOCAL.get() {
        access.write(EOI, 0);
    }
}

// One-shot local deadline for a user slice. The count is in APIC
// ticks rather than wall time and does not advance the BSP system clock.
pub fn worker_slice(enable: bool) {
    let a = LOCAL.get().unwrap();
    if enable {
        a.write(DIVIDE_CONFIG, 0b1011);
        a.write(LVT_TIMER, TIMER_VECTOR as u32);
        a.write(INITIAL_COUNT, 500_000);
    } else {
        a.write(LVT_TIMER, MASKED | TIMER_VECTOR as u32);
        a.write(INITIAL_COUNT, 0);
    }
}

pub fn wake(id: u32) {
    let access = *LOCAL.get().unwrap();
    // Fixed delivery, physical destination, edge triggered, assert.
    let command = (1 << 14) | u32::from(WORK_VECTOR);
    match access {
        Access::X2Apic => unsafe {
            core::arch::asm!("mfence", "lfence", options(nostack));
            write_msr(0x830, (u64::from(id) << 32) | u64::from(command));
        },
        Access::Mmio(_) => {
            while access.read(0x300) & (1 << 12) != 0 {
                core::hint::spin_loop();
            }
            access.write(0x310, id << 24);
            access.write(0x300, command);
        }
    }
}
