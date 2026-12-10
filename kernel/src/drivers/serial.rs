use core::fmt::{self, Write};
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

pub fn init() {
    unsafe {
        outb(COM1 + 1, 0x00); // Disable interrupts during setup
        outb(COM1 + 3, 0x80); // Enable DLAB
        outb(COM1 + 0, 0x01); // 115200 baud (divisor 1)
        outb(COM1 + 1, 0x00);
        outb(COM1 + 3, 0x03); // 8N1
        outb(COM1 + 2, 0xC7); // Enable FIFO, clear, 14-byte threshold
        outb(COM1 + 4, 0x0B); // IRQs enabled, RTS/DSR set
        outb(COM1 + 1, 0x01); // Enable RX data available interrupt
    }
}

pub fn write_byte(b: u8) {
    unsafe {
        let mut spins = 0;
        while (inb(COM1 + 5) & 0x20) == 0 && spins < 50_000 {
            spins += 1;
        }
        outb(COM1, b);
    }
}

pub fn write_str(s: &str) {
    for b in s.bytes() {
        write_byte(b);
    }
}

/// Called from IRQ4 only (interrupts already masked).
pub fn poll_rx_into_buf_irq() {
    unsafe {
        let mut rx = RX_BUF.lock();
        while (inb(COM1 + 5) & 0x01) != 0 {
            let b = inb(COM1);
            rx.push(b);
        }
    }
}

pub fn pop_byte() -> Option<u8> {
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
