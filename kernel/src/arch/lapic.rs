use core::arch::{asm, x86_64::__cpuid};
use core::ptr::{read_volatile, write_volatile};

use crate::{drivers::rtc, mm::paging};

pub const TIMER_VECTOR: u8 = 0x40;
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
        if __cpuid(1).edx & (1 << 9) == 0 {
            return None;
        }
        let apic_base = unsafe { read_msr(IA32_APIC_BASE) };
        if apic_base & APIC_ENABLE == 0 {
            unsafe { write_msr(IA32_APIC_BASE, apic_base | APIC_ENABLE) };
        }
        let access = if apic_base & X2APIC_ENABLE != 0 {
            Access::X2Apic
        } else {
            let phys = apic_base & 0x000f_ffff_ffff_f000;
            Access::Mmio(paging::map_mmio(phys, 4096))
        };

        access.write(SPURIOUS, (1 << 8) | u32::from(SPURIOUS_VECTOR));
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
