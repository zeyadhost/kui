use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use crate::arch::gdt_idt::without_interrupts;
use crate::arch::port::{inb, io_wait, outb};

const PIC1_CMD: u16 = 0x20;
const PIC1_DATA: u16 = 0x21;
const PIC2_CMD: u16 = 0xA0;
const PIC2_DATA: u16 = 0xA1;
const PIT_INPUT_HZ: u32 = 1_193_182;

static TICKS: AtomicU64 = AtomicU64::new(0);
static PIT_HZ: AtomicU32 = AtomicU32::new(100);
static PIT_DIVISOR: AtomicU32 = AtomicU32::new(PIT_INPUT_HZ / 100);
static PIT_CYCLES: AtomicU64 = AtomicU64::new(0);
static IRQ_COUNT: AtomicU64 = AtomicU64::new(0);

pub fn init_pic() {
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

        // Unmask IRQ0 (timer), IRQ1 (keyboard), IRQ2 (cascade), IRQ4 (COM1) on master
        outb(PIC1_DATA, !(0x01 | 0x02 | 0x04 | 0x10));
        // Unmask IRQ12 (PS/2 mouse = bit 4 on slave)
        outb(PIC2_DATA, !(0x10));
    }
}

pub fn init_pit(hz: u32) {
    let clamped = hz.clamp(20, 1000);
    let divisor = (PIT_INPUT_HZ / clamped).clamp(19, 65535);
    without_interrupts(|| {
        unsafe {
            outb(0x43, 0x36); // Channel 0, lobyte/hibyte, rate generator
            outb(0x40, divisor as u8);
            outb(0x40, (divisor >> 8) as u8);
        }
        PIT_DIVISOR.store(divisor, Ordering::Relaxed);
        PIT_HZ.store(clamped, Ordering::Relaxed);
    });
}

pub fn send_eoi(irq: u8) {
    IRQ_COUNT.fetch_add(1, Ordering::Relaxed);
    unsafe {
        if irq >= 8 {
            outb(PIC2_CMD, 0x20);
        }
        outb(PIC1_CMD, 0x20);
    }
}

pub fn on_timer_irq() {
    let t = TICKS.fetch_add(1, Ordering::Relaxed) + 1;
    PIT_CYCLES.fetch_add(u64::from(PIT_DIVISOR.load(Ordering::Relaxed)), Ordering::Relaxed);
    crate::drivers::pcspeaker::tick_check(t);
}

pub fn ticks() -> u64 {
    TICKS.load(Ordering::Relaxed)
}

pub fn pit_hz() -> u32 {
    PIT_HZ.load(Ordering::Relaxed)
}

pub fn irq_count() -> u64 {
    IRQ_COUNT.load(Ordering::Relaxed)
}

pub fn uptime_ms() -> u64 {
    // Sum the programmed periods so changing the PIT rate never rescales elapsed time.
    PIT_CYCLES.load(Ordering::Relaxed) * 1000 / u64::from(PIT_INPUT_HZ)
}

pub fn sleep_ms(ms: u64) {
    let start = uptime_ms();
    while uptime_ms().saturating_sub(start) < ms {
        unsafe {
            core::arch::asm!("hlt", options(nomem, nostack));
        }
    }
}

#[allow(dead_code)]
pub fn read_imr() -> (u8, u8) {
    unsafe { (inb(PIC1_DATA), inb(PIC2_DATA)) }
}
