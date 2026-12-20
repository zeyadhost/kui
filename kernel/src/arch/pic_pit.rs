use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use spin::Once;

use crate::arch::gdt_idt::without_interrupts;
use crate::arch::lapic;
use crate::arch::port::{inb, io_wait, outb};
use crate::drivers::rtc;

const PIC1_CMD: u16 = 0x20;
const PIC1_DATA: u16 = 0x21;
const PIC2_CMD: u16 = 0xA0;
const PIC2_DATA: u16 = 0xA1;
const PIT_INPUT_HZ: u32 = 1_193_182;

static TICKS: AtomicU64 = AtomicU64::new(0);
static TIMER_HZ: AtomicU32 = AtomicU32::new(100);
static PERIOD_NS: AtomicU64 = AtomicU64::new(0);
static ELAPSED_NS: AtomicU64 = AtomicU64::new(0);
static IRQ_COUNT: AtomicU64 = AtomicU64::new(0);
static LAPIC_TIMER: Once<lapic::Timer> = Once::new();

static IOAPIC: Once<super::ioapic::Routes> = Once::new();
static ROUTED: AtomicBool = AtomicBool::new(false);

pub fn init_controllers(madt: Option<&[u8]>) {
    init_pic();
    let Some(id) = lapic::init_local().filter(|id| *id < 255) else {
        return;
    };
    let Some(routes) = madt.and_then(super::ioapic::Routes::discover) else {
        return;
    };
    unsafe {
        outb(PIC1_DATA, 0xff);
        outb(PIC2_DATA, 0xff);
    }
    IOAPIC.call_once(|| routes);
    ROUTED.store(true, Ordering::Release);
    routes.enable(id as u8);
}

fn init_pic() {
    unsafe {
        // ICW1: start init in cascade mode
        outb(PIC1_CMD, 0x11);
        io_wait();
        outb(PIC2_CMD, 0x11);
        io_wait();

        // ICW2: remap IRQs to 32..47
        outb(PIC1_DATA, 32);
        io_wait();
        outb(PIC2_DATA, 40);
        io_wait();

        // ICW3: tell master PIC slave is at IRQ2
        outb(PIC1_DATA, 4);
        io_wait();
        outb(PIC2_DATA, 2);
        io_wait();

        // ICW4: 8086 mode
        outb(PIC1_DATA, 0x01);
        io_wait();
        outb(PIC2_DATA, 0x01);
        io_wait();

        // Unmask IRQ0 (timer), IRQ1 (keyboard), IRQ2 (cascade), IRQ3/4 (COM2/1) on master
        outb(PIC1_DATA, !(0x01 | 0x02 | 0x04 | 0x08 | 0x10));
        // Unmask IRQ12 (PS/2 mouse = bit 4 on slave)
        outb(PIC2_DATA, !(0x10));
    }
}

pub fn set_timer_rate(hz: u32) {
    let hz = hz.clamp(20, 1000);
    without_interrupts(|| {
        let period = if let Some(timer) = LAPIC_TIMER.get() {
            timer.set_rate(hz)
        } else {
            let divisor = (PIT_INPUT_HZ / hz).clamp(19, 65535);
            unsafe {
                outb(0x43, 0x36); // PIT channel 0, lo/hi byte, square wave
                outb(0x40, divisor as u8);
                outb(0x40, (divisor >> 8) as u8);
            }
            u64::from(divisor) * 1_000_000_000 / u64::from(PIT_INPUT_HZ)
        };
        PERIOD_NS.store(period, Ordering::Relaxed);
        TIMER_HZ.store(hz, Ordering::Relaxed);
    });
}

pub fn start_timer() -> Option<&'static str> {
    if ROUTED.load(Ordering::Acquire) {
        if receives_ticks() {
            return Some("8254 PIT via I/O APIC");
        }
        without_interrupts(|| {
            IOAPIC.get().unwrap().disable();
            ROUTED.store(false, Ordering::Release);
            init_pic();
        });
    }
    if receives_ticks() {
        return Some("8254 PIT via PIC");
    }

    let lapic_ready = without_interrupts(|| {
        let Some(timer) = lapic::Timer::init() else {
            return false;
        };
        unsafe { outb(PIC1_DATA, inb(PIC1_DATA) | 1) };
        LAPIC_TIMER.call_once(|| timer);
        set_timer_rate(timer_hz());
        true
    });
    (lapic_ready && receives_ticks()).then_some("local APIC")
}

fn receives_ticks() -> bool {
    let start = ticks();
    // Require repeated delivery so a pending IRQ at startup cannot pass the check.
    for _ in 0..3 {
        if rtc::measure_periodic(|| 0).is_none() {
            for _ in 0..4_000_000 {
                if ticks().wrapping_sub(start) >= 2 {
                    return true;
                }
                core::hint::spin_loop();
            }
            return false;
        }
        if ticks().wrapping_sub(start) >= 2 {
            return true;
        }
    }
    false
}

pub fn on_lapic_timer_irq() {
    if let Some(timer) = LAPIC_TIMER.get() {
        on_timer_irq();
        IRQ_COUNT.fetch_add(1, Ordering::Relaxed);
        timer.eoi();
    }
}

pub fn send_eoi(irq: u8) {
    IRQ_COUNT.fetch_add(1, Ordering::Relaxed);
    if ROUTED.load(Ordering::Acquire) {
        lapic::eoi();
        return;
    }
    unsafe {
        if irq >= 8 {
            outb(PIC2_CMD, 0x20);
        }
        outb(PIC1_CMD, 0x20);
    }
}

pub fn on_timer_irq() {
    let t = TICKS.fetch_add(1, Ordering::Relaxed) + 1;
    ELAPSED_NS.fetch_add(PERIOD_NS.load(Ordering::Relaxed), Ordering::Relaxed);
    crate::drivers::pcspeaker::tick_check(t);
}

pub fn ticks() -> u64 {
    TICKS.load(Ordering::Relaxed)
}

pub fn timer_hz() -> u32 {
    TIMER_HZ.load(Ordering::Relaxed)
}

pub fn resolution_ns() -> u64 {
    PERIOD_NS.load(Ordering::Relaxed).max(1)
}

pub fn timer_driver() -> &'static str {
    if LAPIC_TIMER.get().is_some() {
        "lapic-timer"
    } else {
        "pit-8254"
    }
}

pub fn irq_count() -> u64 {
    IRQ_COUNT.load(Ordering::Relaxed)
}

pub fn uptime_ms() -> u64 {
    ELAPSED_NS.load(Ordering::Relaxed) / 1_000_000
}

#[allow(dead_code)]
pub fn read_imr() -> (u8, u8) {
    unsafe { (inb(PIC1_DATA), inb(PIC2_DATA)) }
}
