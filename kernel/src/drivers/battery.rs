//! Embedded-controller battery telemetry for the Latitude 5450 firmware profile.
use core::sync::atomic::{AtomicU32, Ordering};
use limine::response::MemoryMapResponse;
use spin::Mutex;

use crate::arch::{
    pic_pit,
    port::{inb, inw, outb, outw},
};
use crate::mm::phys_to_virt;

use super::acpi::{fadt_pointer, physical, u32_at, Tables};

const PROFILE_SIZE: usize = 557_912;
const PROFILE_FINGERPRINT: u64 = 0x7a77_af9c_f667_4027;
const EC_DATA: u16 = 0x930;
const EC_STATUS: u16 = 0x934;
const EC_OUTPUT_FULL: u8 = 1;
const EC_INPUT_FULL: u8 = 2;

#[derive(Clone, Copy)]
pub struct Battery {
    pub percent: u8,
    pub charging: bool,
}

#[derive(Clone, Copy)]
struct EmbeddedController {
    global_lock: u64,
    pm1_control: u16,
}

struct BatteryState {
    controller: Option<EmbeddedController>,
    next_sample: u64,
    reading: Option<Battery>,
}

static STATE: Mutex<BatteryState> = Mutex::new(BatteryState {
    controller: None,
    next_sample: 0,
    reading: None,
});

pub fn init(tables: &Tables, memory: &MemoryMapResponse) {
    let found = discover(tables, memory);
    crate::serial_println!(
        "[BATTERY] {}",
        if found.is_some() {
            "Latitude 5450 EC profile matched"
        } else {
            "No supported battery firmware"
        }
    );
    STATE.lock().controller = found;
}

fn discover(tables: &Tables, memory: &MemoryMapResponse) -> Option<EmbeddedController> {
    let dsdt = tables.dsdt?;
    let fadt = tables.fadt;
    if !matches_profile(dsdt) {
        return None;
    }
    let facs = fadt_pointer(fadt, 132, 36)?;
    let header = physical(memory, facs, 8, true)?;
    if &header[..4] != b"FACS" || u32_at(header, 4)? < 64 || facs & 3 != 0 {
        return None;
    }
    let pm1_control = u16::try_from(u32_at(fadt, 64)?)
        .ok()
        .filter(|&port| port == 0x1804)?;
    if u32_at(fadt, 68)? != 0 || *fadt.get(89)? < 2 {
        return None;
    }
    let global_lock = facs.checked_add(16)?;
    physical(memory, global_lock, 4, true)?;
    Some(EmbeddedController {
        global_lock,
        pm1_control,
    })
}

pub(super) fn matches_profile(dsdt: &[u8]) -> bool {
    // The battery register map is firmware specific. Match the DSDT inspected on
    // the Latitude 5450 BIOS 1.24.0 before touching its embedded controller.
    dsdt.len() == PROFILE_SIZE
        && &dsdt[10..24] == b"DELL  Dell Inc"
        && dsdt.iter().fold(0xcbf2_9ce4_8422_2325u64, |hash, &byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        }) == PROFILE_FINGERPRINT
}

pub fn poll() {
    let mut state = STATE.lock();
    let Some(controller) = state.controller else {
        return;
    };
    let now = pic_pit::uptime_ms();
    if now < state.next_sample {
        return;
    }
    state.next_sample = now.saturating_add(5000);
    let reading = controller.sample();
    if let Some(battery) = reading {
        if state.reading.map(|old| (old.percent, old.charging))
            != Some((battery.percent, battery.charging))
        {
            crate::serial_println!(
                "[BATTERY] {}%{}",
                battery.percent,
                if battery.charging { " charging" } else { "" }
            );
        }
    } else if state.reading.is_some() || now < 5000 {
        crate::serial_println!("[BATTERY] EC sample unavailable");
    }
    state.reading = reading;
}

pub fn reading() -> Option<Battery> {
    STATE.lock().reading
}

impl EmbeddedController {
    fn sample(self) -> Option<Battery> {
        // Respect the ACPI FACS global lock around the same battery-slot selection
        // and EC reads used by the firmware's _STA, _BIX, and _BST methods.
        const PENDING: u32 = 1;
        const OWNED: u32 = 2;
        let lock = unsafe { AtomicU32::from_ptr(phys_to_virt(self.global_lock).cast::<u32>()) };
        let previous = lock.load(Ordering::Relaxed);
        if previous & OWNED != 0 {
            return None;
        }
        lock.compare_exchange(
            previous,
            (previous & !PENDING) | OWNED,
            Ordering::Acquire,
            Ordering::Relaxed,
        )
        .ok()?;
        let result = Self::read_pack();
        let previous = lock.fetch_and(!(PENDING | OWNED), Ordering::Release);
        if previous & PENDING != 0 {
            unsafe {
                outw(
                    self.pm1_control,
                    (inw(self.pm1_control) & !(1 << 13)) | (1 << 2),
                )
            };
        }
        result
    }

    fn read_pack() -> Option<Battery> {
        if ec_read(0x06)? & 2 == 0 {
            return None;
        }
        ec_send(EC_STATUS, 0x81)?;
        ec_send(EC_DATA, 0x03)?;
        ec_send(EC_DATA, 1)?; // Select BAT0 as documented by the matched firmware.
        wait(EC_INPUT_FULL, 0)?;
        let flags = ec_read(0x10)?;
        let remaining = ec_word(0x16)?;
        let full = ec_word(0x1E)?;
        from_capacity(flags, remaining, full)
    }
}

fn from_capacity(flags: u8, remaining: u16, full: u16) -> Option<Battery> {
    if full == 0 || full == u16::MAX || remaining == u16::MAX || flags & !7 != 0 {
        return None;
    }
    let percent = (u32::from(remaining) * 100 / u32::from(full)).min(100) as u8;
    Some(Battery {
        percent,
        charging: flags & 2 != 0,
    })
}

fn ec_word(index: u8) -> Option<u16> {
    Some(u16::from_le_bytes([ec_read(index)?, ec_read(index + 1)?]))
}

fn ec_read(index: u8) -> Option<u8> {
    wait(EC_INPUT_FULL | EC_OUTPUT_FULL, 0)?;
    ec_send(EC_STATUS, 0x80)?;
    ec_send(EC_DATA, index)?;
    wait(EC_OUTPUT_FULL, EC_OUTPUT_FULL)?;
    Some(unsafe { inb(EC_DATA) })
}

fn ec_send(port: u16, byte: u8) -> Option<()> {
    wait(EC_INPUT_FULL, 0)?;
    unsafe { outb(port, byte) };
    Some(())
}

fn wait(mask: u8, expected: u8) -> Option<()> {
    let start = pic_pit::uptime_ms();
    for _ in 0..100_000 {
        let status = unsafe { inb(EC_STATUS) };
        if status == 0xFF || pic_pit::uptime_ms().saturating_sub(start) > 30 {
            return None;
        }
        if status & mask == expected {
            return Some(());
        }
        core::hint::spin_loop();
    }
    None
}
