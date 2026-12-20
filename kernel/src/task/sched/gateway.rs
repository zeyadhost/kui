//! The immutable /bin/gateway is the only client of /dev/ai0. Its writes
//! are desktop input, never a serial port, tty, process log or host command.
use super::*;
use crate::home;

pub enum Exit {
    Code(u8),
    Signal(u8),
    Fault(u8),
    Killed,
}

impl core::fmt::Display for Exit {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Code(n) => write!(f, "exit {n}"),
            Self::Signal(n) => write!(f, "signal {n}"),
            Self::Fault(n) => write!(f, "CPU fault {n}"),
            Self::Killed => f.write_str("task killed"),
        }
    }
}

struct Channel {
    pid: Option<u32>,
    queue: VecDeque<String>,
    exit: Option<Exit>,
    fault_detail: Option<(u64, u64, u64, u64)>,
    // Private Wat streams must never enter the general desktop evaluator.
    wat: bool,
    cards: VecDeque<String>,
    pairing: bool,
    cancelled: bool,
}
static CHANNEL: Mutex<Channel> = Mutex::new(Channel {
    pid: None,
    queue: VecDeque::new(),
    exit: None,
    fault_detail: None,
    wat: false,
    cards: VecDeque::new(),
    pairing: false,
    cancelled: false,
});

// Keep ownership through the final drain. An old pairing exit must never
// terminate a Run submitted between process exit and the next desktop tick.
pub fn take() -> (VecDeque<String>, Option<Exit>, Option<(u64, u64, u64, u64)>) {
    gdt_idt::without_interrupts(|| {
        let mut ch = CHANNEL.lock();
        (
            core::mem::take(&mut ch.queue),
            ch.exit.take(),
            ch.fault_detail.take(),
        )
    })
}
pub fn take_cards() -> VecDeque<String> {
    gdt_idt::without_interrupts(|| core::mem::take(&mut CHANNEL.lock().cards))
}
pub fn busy() -> bool {
    gdt_idt::without_interrupts(|| {
        let ch = CHANNEL.lock();
        ch.pid.is_some() || ch.exit.is_some()
    })
}
pub fn cancel_setup() {
    gdt_idt::without_interrupts(|| {
        let mut ch = CHANNEL.lock();
        ch.cancelled = ch.pairing;
    });
}
pub(super) fn claim(pid: u32) -> Result<(), i64> {
    let mut ch = CHANNEL.lock();
    if ch.exit.is_some() || ch.pid.is_some_and(|p| p != pid) {
        return Err(-16);
    }
    ch.pid = Some(pid);
    Ok(())
}
pub(super) fn finish(task: &TaskSlot) {
    let mut ch = CHANNEL.lock();
    if ch.pid == Some(task.pid) {
        if ch.wat {
            ch.cards.push_back(String::from("EXIT"));
            ch.wat = false;
        } else {
            ch.exit = Some(match (task.fault, task.process.signal, task.exit_code) {
                (Some(vector), _, _) => Exit::Fault(vector),
                (_, signal, _) if signal != 0 => Exit::Signal(signal),
                (_, _, Some(code)) => Exit::Code(code),
                _ => Exit::Killed,
            });
            ch.fault_detail = task.fault_detail;
        }
        ch.pid = None;
        ch.pairing = false;
        ch.cancelled = false;
    }
}
pub fn launch(cmd: &str, input: Vec<u8>) -> bool {
    if input.len() > 16384 || !LINUX_ABI.load(Ordering::Acquire) {
        return false;
    }
    let Ok(alloc::borrow::Cow::Borrowed(bytes)) =
        home::with(|fs| fs.executable("/bin/gateway", 1000))
    else {
        return false;
    };
    gdt_idt::without_interrupts(|| {
        let mut sched = SCHED.lock();
        let wat = matches!(cmd, "wat" | "wat-nebius");
        let unavailable = {
            let ch = CHANNEL.lock();
            ch.pid.is_some() || ch.exit.is_some() || (wat && !ch.cards.is_empty())
        };
        if unavailable {
            return false;
        }
        let Some(pid) = sched.spawn(
            "gateway",
            Program::Linux {
                bytes,
                argv: &["gateway", cmd],
            },
        ) else {
            return false;
        };
        let t = sched.tasks.iter_mut().find(|t| t.pid == pid).unwrap();
        let mut f = Files::new(None);
        f.local = true;
        f.gateway = true;
        if matches!(cmd, "nebius" | "wat-nebius") {
            f.provider = Some(home::Provider::Nebius);
        }
        t.files = Some(f);
        t.private_output = true;
        t.stdin = input;
        let mut ch = CHANNEL.lock();
        ch.pid = Some(pid);
        ch.wat = wat;
        ch.pairing = cmd == "pair";
        true
    })
}
pub(super) fn io(pid: u32, img: &UserImage, f: &TrapFrame) -> Result<i64, i64> {
    if CHANNEL.lock().pid != Some(pid) {
        return Err(-1);
    }
    if f.rax == 1 {
        let n = f.rdx as usize;
        if !(2..=4097).contains(&n) {
            return Err(-22);
        }
        let mut b = alloc::vec![0;n];
        if !img.copy_from_user(f.rsi, &mut b) {
            return Err(-14);
        }
        let line = core::str::from_utf8(&b)
            .map_err(|_| -22i64)?
            .strip_suffix('\n')
            .ok_or(-22i64)?;
        if line.contains(['\r', '\n', '\0']) {
            return Err(-22);
        }
        let mut ch = CHANNEL.lock();
        let queue = if ch.wat { &mut ch.cards } else { &mut ch.queue };
        // Preserve room for one error and END under statement backpressure.
        let limit = if line == "KUI_END" { 64 } else if line.starts_with("KUI_ERR:") { 63 } else { 62 };
        if queue.len() >= limit {
            return Err(-11);
        }
        queue.push_back(String::from(line));
        return Ok(n as i64);
    }
    // ioctl(LOAD/STORE) copies at most a 32-byte wrapping key and one
    // nonce + 4096-byte ciphertext + tag. No arbitrary path or root fd.
    match f.rsi {
        0x4b10 => {
            let mut bytes = home::with(|fs| fs.gateway_record())?;
            let len = bytes.len();
            let ok = len == 0 || img.copy_to_user(f.rdx, &bytes).is_some();
            bytes.fill(0);
            if ok {
                Ok(len as i64)
            } else {
                Err(-14)
            }
        }
        0x4b11 => {
            if CHANNEL.lock().cancelled {
                return Err(-4);
            }
            if f.r10 > home::MAX_RECORD as u64 {
                return Err(-22);
            }
            let mut bytes = alloc::vec![0;f.r10 as usize];
            if !img.copy_from_user(f.rdx, &mut bytes) {
                return Err(-14);
            }
            let r = home::with(|fs| {
                #[cfg(feature = "lab-https")]
                if crate::wifi_desktop() && fs.status() != "persistent" {
                    return Err(-19);
                }
                fs.gateway_store(&bytes)
            });
            bytes.fill(0);
            r.map(|_| 0)
        }
        0x4b12 => home::with(|fs| fs.gateway_forget()).map(|_| 0),
        0x4b13 => home::with(|fs| Ok(i64::from(fs.status() == "persistent"))),
        // A fresh private scalar and raw little-endian public u-coordinate.
        // No session secret survives here between publish and fetch.
        0x4b14 => {
            let mut pair = [0u8; 64];
            fill_random(&mut pair[..32])?;
            let public = x25519_dalek::x25519(
                pair[..32].try_into().unwrap(),
                x25519_dalek::X25519_BASEPOINT_BYTES,
            );
            pair[32..].copy_from_slice(&public);
            let result = img.copy_to_user(f.rdx, &pair).ok_or(-14i64);
            for b in &mut pair[..32] {
                unsafe {
                    core::ptr::write_volatile(b, 0);
                }
            }
            result.map(|_| 0)
        }
        0x4b15 => Ok(i64::from(CHANNEL.lock().cancelled)),
        // Only launch() can mark this PID's channel as a Wat session.
        0x4b18 => Ok(i64::from(CHANNEL.lock().wat)),
        // NET_INTERFACE returns only a fixed driver label, never MAC or SSID.
        0x4b17 => {
            let name = crate::net::gateway_interface().as_bytes();
            if name.len() >= 32 || img.copy_to_user(f.rdx, name).is_none() {
                return Err(-14);
            }
            Ok(name.len() as i64)
        }
        // NET_STATE in userspace/gateway.c. Static SLIRP fallback can
        // still carry traffic. Report a missing lease only if it fails.
        0x4b16 => {
            use crate::drivers::i219;
            let net = crate::net::stats();
            Ok(if crate::net::adapter_name() == "Intel 8260" && !net.link_up {
                2
            } else if !net.present {
                match i219::probe_failure() {
                    Some(i219::NO_LINK) => 2,
                    Some(_) => 4,
                    None => 1,
                }
            } else if !net.link_up {
                2
            } else if !net.dhcp_bound {
                3
            } else if net.dns == [0; 4] {
                5
            } else {
                0
            })
        }
        _ => Err(-25),
    }
}
