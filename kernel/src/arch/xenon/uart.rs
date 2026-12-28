//! Xbox 360 SMC / Xenon serial UART console (`0xEA001014` TX, `0xEA001018` status).

use core::fmt::{self, Write};
use core::ptr;

const UART_TX_REG: *mut u32 = 0xEA00_1014 as *mut u32;
const UART_STATUS_REG: *const u32 = 0xEA00_1018 as *const u32;
const UART_TX_READY: u32 = 0x0200_0000;
// Real SMC UART drains a byte at ~87 us (115200 baud); on a 3.2 GHz PPE that is
// ~280k cycles. Give a generous bounded budget so characters are never dropped.
const TX_SPIN_LIMIT: u32 = 2_000_000;

/// Returns `true` when the Xenon SMC UART status register responds as ready.
/// On QEMU `-machine none` unmapped reads return `0`, so this cleanly returns `false`.
static AVAILABLE: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

pub fn present() -> bool {
    let status = unsafe {
        core::arch::asm!("sync", options(nostack));
        ptr::read_volatile(UART_STATUS_REG)
    };
    let ok = status != 0xFFFF_FFFF && (status & UART_TX_READY) != 0;
    AVAILABLE.store(ok, core::sync::atomic::Ordering::Relaxed);
    ok
}

pub fn write_byte(byte: u8) {
    if !AVAILABLE.load(core::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let mut left = TX_SPIN_LIMIT;
    unsafe {
        while {
            core::arch::asm!("eieio", options(nostack));
            ptr::read_volatile(UART_STATUS_REG)
        } & UART_TX_READY
            == 0
        {
            left -= 1;
            if left == 0 {
                return;
            }
        }
        ptr::write_volatile(UART_TX_REG, u32::from(byte) << 24);
        core::arch::asm!("eieio", options(nostack));
    }
}

pub fn write_bytes(bytes: &[u8]) {
    let mut prev = 0u8;
    for &b in bytes {
        if b == b'\n' && prev != b'\r' {
            write_byte(b'\r');
        }
        write_byte(b);
        prev = b;
    }
}

pub struct UartWriter;

impl Write for UartWriter {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        write_bytes(s.as_bytes());
        Ok(())
    }
}

pub fn _print(args: fmt::Arguments<'_>) {
    let _ = UartWriter.write_fmt(args);
}

#[macro_export]
macro_rules! xenon_print {
    ($($arg:tt)*) => {
        $crate::arch::xenon::uart::_print(format_args!($($arg)*))
    };
}

#[macro_export]
macro_rules! xenon_println {
    () => { $crate::xenon_print!("\n") };
    ($($arg:tt)*) => {
        $crate::arch::xenon::uart::_print(format_args!("{}\n", format_args!($($arg)*)))
    };
}
