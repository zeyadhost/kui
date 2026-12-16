mod s5;

use spin::Once;

use crate::arch::{
    gdt_idt, pic_pit,
    port::{inb, inw, outb, outw},
};

use super::acpi::{u32_at, u64_at, Tables};

use core::sync::atomic::{AtomicBool, Ordering};
static BLANK: AtomicBool = AtomicBool::new(false);
pub fn request_blank() {
    BLANK.store(true, Ordering::Release);
}
pub fn take_blank() -> bool {
    BLANK.swap(false, Ordering::AcqRel)
}

const SCI_ENABLE: u16 = 1;

struct Ports;
impl s5::Registers for Ports {
    fn read8(&mut self, port: u16) -> u8 {
        unsafe { inb(port) }
    }
    fn write8(&mut self, port: u16, value: u8) {
        unsafe { outb(port, value) }
    }
    fn read16(&mut self, port: u16) -> u16 {
        unsafe { inw(port) }
    }
    fn write16(&mut self, port: u16, value: u16) {
        unsafe { outw(port, value) }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Shutdown,
    Restart,
}

impl Action {
    pub fn label(self) -> &'static str {
        match self {
            Self::Shutdown => "Shut down",
            Self::Restart => "Restart",
        }
    }

    pub fn available(self) -> bool {
        match self {
            Self::Shutdown => SLEEP.get().is_some(),
            Self::Restart => true,
        }
    }

    pub fn execute(self) -> Result<(), &'static str> {
        crate::home::with(|fs| fs.sync()).map_err(|_| "Cannot flush home volume")?;
        match self {
            Self::Shutdown => {
                let sleep = SLEEP.get().ok_or("No supported ACPI shutdown registers")?;
                if unsafe { inw(sleep.a) } & SCI_ENABLE == 0 {
                    let (port, value) = sleep.enable.ok_or("ACPI mode is unavailable")?;
                    unsafe { outb(port, value) };
                    if !wait(500, || unsafe { inw(sleep.a) } & SCI_ENABLE != 0) {
                        return Err("Firmware did not enter ACPI mode");
                    }
                }
                #[cfg(feature = "lab-https")]
                crate::iwl8260::desktop::shutdown();
                let saved = gdt_idt::without_interrupts(|| {
                    sleep.events.enter(&mut Ports, sleep.a, sleep.b, sleep.kind)
                });
                // PIT timeouts require interrupts. If S5 failed, restore runtime GPEs.
                wait(1000, || false);
                gdt_idt::without_interrupts(|| sleep.events.restore(&mut Ports, saved));
                Err("Firmware did not power off")
            }
            Self::Restart => {
                #[cfg(feature = "lab-https")]
                crate::iwl8260::desktop::shutdown();
                if let Some(&(port, value)) = RESET.get() {
                    unsafe { outb(port, value) };
                    wait(150, || false);
                }
                if wait(100, || {
                    let status = unsafe { inb(0x64) };
                    status != 0xff && status & 2 == 0
                }) {
                    unsafe { outb(0x64, 0xfe) };
                    wait(150, || false);
                }
                Err("Firmware did not restart")
            }
        }
    }
}

struct Sleep {
    events: s5::WakeEvents,
    a: u16,
    b: Option<u16>,
    enable: Option<(u16, u8)>,
    kind: (u8, u8),
}

static SLEEP: Once<Sleep> = Once::new();
static RESET: Once<(u16, u8)> = Once::new();

pub fn init(tables: &Tables) {
    let fadt = tables.fadt;
    let flags = u32_at(fadt, 112).unwrap_or(0);
    if flags & (1 << 10) != 0 {
        if let Some(port) = gas_io_port(fadt, 116, 8) {
            if let Some(&value) = fadt.get(128) {
                RESET.call_once(|| (port, value));
            }
        }
    }
    if flags & (1 << 20) != 0 || fadt.get(89).copied().unwrap_or(0) < 2 {
        return;
    }
    let pm1a = pm1_port(fadt, 172, 64);
    let pm1b = pm1_port(fadt, 184, 68);
    if let (Some(a), b, Some(kind)) = (pm1a, pm1b, tables.dsdt.and_then(sleep_types)) {
        // If firmware specifies PM1b in an unsupported address space, leave S5 unavailable.
        if b.is_none()
            && (u32_at(fadt, 68).unwrap_or(0) != 0 || u64_at(fadt, 188).unwrap_or(0) != 0)
        {
            return;
        }
        let enable = u32_at(fadt, 48)
            .and_then(|port| u16::try_from(port).ok())
            .zip(fadt.get(52).copied())
            .filter(|&(port, value)| port != 0 && value != 0);
        let reset = RESET.get().map(|&(port, _)| port);
        let Some(events) = s5::WakeEvents::from_fadt(fadt, [Some(a), b], reset) else {
            return;
        };
        SLEEP.call_once(|| Sleep {
            a,
            b,
            enable,
            kind,
            events,
        });
    }
}

fn gas_io_port(table: &[u8], offset: usize, bits: u8) -> Option<u16> {
    let &[space, width, bit_offset, access] = table.get(offset..offset + 4)? else {
        return None;
    };
    if space != 1 || width != bits || bit_offset != 0 || (access != 0 && access != bits / 8) {
        return None;
    }
    u16::try_from(u64_at(table, offset + 4)?)
        .ok()
        .filter(|&port| port != 0)
}

fn pm1_port(table: &[u8], gas: usize, legacy: usize) -> Option<u16> {
    if u64_at(table, gas + 4).unwrap_or(0) != 0 {
        gas_io_port(table, gas, 16)
    } else {
        u16::try_from(u32_at(table, legacy)?)
            .ok()
            .filter(|&port| port != 0)
    }
}

fn sleep_types(dsdt: &[u8]) -> Option<(u8, u8)> {
    // The supported firmware describes S5 as a named constant package.
    let mut result = None;
    for start in 36..dsdt.len() {
        let tail = &dsdt[start..];
        let Some(name) = tail.strip_prefix(b"\x08") else {
            continue;
        };
        let name = name.strip_prefix(b"\\").unwrap_or(name);
        let Some(package) = name.strip_prefix(b"_S5_\x12") else {
            continue;
        };
        let Some(values) = package_values(package) else {
            continue;
        };
        if result.replace(values).is_some() {
            return None;
        }
    }
    result
}

fn package_values(package: &[u8]) -> Option<(u8, u8)> {
    let lead = *package.first()?;
    let extra = usize::from(lead >> 6);
    let length = if extra == 0 {
        usize::from(lead & 63)
    } else {
        package
            .get(1..=extra)?
            .iter()
            .enumerate()
            .fold(usize::from(lead & 15), |n, (i, &b)| {
                n | (usize::from(b) << (4 + 8 * i))
            })
    };
    let bytes = package.get(extra + 1..length)?;
    let (&count, bytes) = bytes.split_first()?;
    if count < 2 {
        return None;
    }
    let (a, rest) = sleep_integer(bytes)?;
    let (b, _) = sleep_integer(rest)?;
    Some((a, b))
}

fn sleep_integer(bytes: &[u8]) -> Option<(u8, &[u8])> {
    let (&op, rest) = bytes.split_first()?;
    if op <= 1 {
        return Some((op, rest));
    }
    let width = match op {
        0x0a => 1,
        0x0b => 2,
        0x0c => 4,
        0x0e => 8,
        _ => return None,
    };
    let (value, tail) = rest.split_at_checked(width)?;
    let (&lo, high) = value.split_first()?;
    (lo <= 7 && high.iter().all(|&v| v == 0)).then_some((lo, tail))
}

fn wait(ms: u64, ready: impl Fn() -> bool) -> bool {
    let start = pic_pit::uptime_ms();
    while pic_pit::uptime_ms().saturating_sub(start) < ms {
        if ready() {
            return true;
        }
        unsafe { core::arch::asm!("hlt", options(nomem, nostack)) };
    }
    ready()
}
