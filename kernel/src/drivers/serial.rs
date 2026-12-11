use core::fmt::{self, Write};
use core::sync::atomic::{AtomicBool, Ordering};
use spin::Mutex;

use crate::arch::port::{inb, outb};

const COM1: u16 = 0x3F8;
const RX_BUF_SIZE: usize = 65536;

struct RingBuf {
    data: [u8; RX_BUF_SIZE],
    head: usize,
    tail: usize,
}

impl RingBuf {
    const fn new() -> Self {
        Self {
            data: [0; RX_BUF_SIZE],
            head: 0,
            tail: 0,
        }
    }

    fn push(&mut self, b: u8) {
        let next = (self.head + 1) % RX_BUF_SIZE;
        if next != self.tail {
            self.data[self.head] = b;
            self.head = next;
        }
    }

    fn pop(&mut self) -> Option<u8> {
        if self.head == self.tail {
            None
        } else {
            let b = self.data[self.tail];
            self.tail = (self.tail + 1) % RX_BUF_SIZE;
            Some(b)
        }
    }
}

static RX_BUF: Mutex<RingBuf> = Mutex::new(RingBuf::new());
static PRESENT: AtomicBool = AtomicBool::new(false);

pub fn init() -> bool {
    unsafe {
        // A missing 16550-compatible UART can read as all ones on an open bus.
        let scratch = inb(COM1 + 7);
        outb(COM1 + 7, 0x5A);
        let first = inb(COM1 + 7);
        outb(COM1 + 7, 0xA5);
        let second = inb(COM1 + 7);
        outb(COM1 + 7, scratch);
        if first != 0x5A || second != 0xA5 {
            return false;
        }
        outb(COM1 + 1, 0x00); // Disable interrupts during setup
        outb(COM1 + 3, 0x80); // Enable DLAB
        outb(COM1 + 0, 0x01); // 115200 baud (divisor 1)
        outb(COM1 + 1, 0x00);
        outb(COM1 + 3, 0x03); // 8N1
        outb(COM1 + 2, 0xC7); // Enable FIFO, clear, 14-byte threshold
        outb(COM1 + 4, 0x0B); // IRQs enabled, RTS/DSR set
        outb(COM1 + 1, 0x01); // Enable RX data available interrupt
    }
    PRESENT.store(true, Ordering::Relaxed);
    true
}

pub fn write_byte(b: u8) {
    if !PRESENT.load(Ordering::Relaxed) {
        return;
    }
    for _ in 0..50_000 {
        let status = unsafe { inb(COM1 + 5) };
        if status == 0xFF {
            break;
        }
        if status & 0x20 != 0 {
            unsafe { outb(COM1, b) };
            break;
        }
    }
}

pub fn write_str(s: &str) {
    for b in s.bytes() {
        write_byte(b);
    }
}

/// Drain the UART from IRQ4 or the desktop poll with interrupts masked.
pub fn poll_rx_into_buf_irq() {
    if !PRESENT.load(Ordering::Relaxed) {
        return;
    }
    let mut rx = RX_BUF.lock();
    for _ in 0..256 {
        let status = unsafe { inb(COM1 + 5) };
        if status == 0xFF || status & 0x01 == 0 {
            break;
        }
        rx.push(unsafe { inb(COM1) });
    }
}

pub fn pop_byte() -> Option<u8> {
    if !PRESENT.load(Ordering::Relaxed) {
        return None;
    }
    crate::arch::gdt_idt::without_interrupts(|| {
        poll_rx_into_buf_irq();
        RX_BUF.lock().pop()
    })
}

pub struct SerialWriter;

impl Write for SerialWriter {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        write_str(s);
        Ok(())
    }
}

#[macro_export]
macro_rules! serial_println {
    ($($arg:tt)*) => {{
        use core::fmt::Write;
        let _ = writeln!($crate::drivers::serial::SerialWriter, $($arg)*);
    }};
}
