//! Online takes a snapshot before shutdown. USB runs only after DMA stops. Never
//! enumerate internal controllers or follow the boot device.
mod record;
mod volume;
use super::{block::Request, xhci};
use alloc::format;
use volume::Result;

static RECORD: spin::Mutex<Option<record::Record>> = spin::Mutex::new(None);

// A redacted replay must not obscure instructions on the live prompt.
pub fn line(msg: &str) -> Option<&str> {
    if crate::wifi_lab() && !msg.starts_with("lab-log:") {
        RECORD
            .lock()
            .get_or_insert_with(record::Record::default)
            .line(msg);
        let safe = record::sanitize(msg);
        return (safe != msg).then_some(safe);
    }
    None
}

// Only the online recorder is transactional. F1 history and USB retain
// the whole boot. Never hold the recorder lock across input or radio I/O.
pub fn online_checkpoint() -> Option<record::Checkpoint> {
    if !cfg!(feature = "lab-https") || !crate::boot_argument(b"wifi-log=online") {
        return None;
    }
    Some(
        RECORD
            .lock()
            .get_or_insert_with(record::Record::default)
            .checkpoint(),
    )
}

pub fn rewind_online(mark: Option<record::Checkpoint>) {
    if let Some(mark) = mark {
        if let Some(record) = RECORD.lock().as_mut() {
            record.rewind(mark);
        }
    }
}

struct Drive {
    usb: xhci::Volume,
    failed: core::cell::Cell<Option<(u64, usize)>>,
}

impl volume::Media for Drive {
    fn read(&self, start: u64, bytes: &mut [u8]) -> Result<()> {
        for (i, chunk) in bytes.chunks_mut(4096).enumerate() {
            if !self.usb.io(start + i as u64 * 8, Request::Read(chunk)) {
                self.failed.set(Some((start + i as u64 * 8, chunk.len())));
                return Err("log USB read failed");
            }
        }
        Ok(())
    }
    fn write(&self, start: u64, bytes: &[u8]) -> Result<()> {
        for (i, chunk) in bytes.chunks(4096).enumerate() {
            if !self.usb.io(start + i as u64 * 8, Request::Write(chunk)) {
                self.failed.set(Some((start + i as u64 * 8, chunk.len())));
                return Err("log USB read-only or write failed");
            }
        }
        Ok(())
    }
    fn flush(&self) -> Result<()> {
        self.usb
            .io(0, Request::Flush)
            .then_some(())
            .ok_or("log USB flush failed")
    }
}

fn discover<'a>(
    drives: &'a [Drive],
    mut report: impl FnMut(&str),
) -> Result<Option<volume::Target<'a, Drive>>> {
    let mut target = None;
    for (index, stick) in drives
        .iter()
        .enumerate()
        .filter(|(_, s)| s.usb.removable == Some(true))
    {
        report(&format!(
            "USB {}: {} sectors, reported sector size={} B",
            index + 1,
            stick.usb.sectors,
            stick.usb.block_size
        ));
        for (base, sectors) in super::block::log_spans(stick.usb, &mut report) {
            if let Some(file) = volume::find(stick, base, sectors)? {
                report(&format!(
                    "USB {} LBA {base}: FAT32 KUI-LOG selected",
                    index + 1
                ));
                if target.replace(file).is_some() {
                    return Err("multiple KUI-LOG volumes; attach only one");
                }
            }
        }
    }
    Ok(target)
}

fn append(file: volume::Target<'_, Drive>, record: record::Record) -> Result<usize> {
    let time = super::rtc::unix_seconds();
    file.append(|seq| {
        record.finish(
            seq,
            option_env!("KUI_BUILD_SHA").unwrap_or("unknown"),
            crate::boot_argument(b"wifi-wpa2=prompt"),
            time,
        )
    })
}

// Only on a failed lab export. Never buffer volume names in a boot record.
fn inventory(drives: &[Drive], mut report: impl FnMut(&str)) {
    let usb = xhci::info();
    report(&format!(
        "seeking FAT32 label=\"KUI-LOG\" on removable USB. xHCI running={} connected={} storage={}",
        usb.running,
        usb.connected_ports,
        drives.len()
    ));
    if drives.is_empty() {
        report("no USB mass storage identified before export");
    }
    for (index, drive) in drives.iter().enumerate() {
        let stick = drive.usb;
        let id = index + 1;
        match stick.removable {
            None => {
                report(&format!("USB {id}: INQUIRY failed, skipped"));
                continue;
            }
            Some(false) => {
                report(&format!("USB {id}: fixed media, skipped"));
                continue;
            }
            Some(true) => report(&format!("USB {id}: removable, {} sectors", stick.sectors)),
        }
        let Some(spans) = super::block::usb_inventory(stick) else {
            report("partition table unreadable or invalid");
            continue;
        };
        if spans.is_empty() {
            report("no partition spans found");
        }
        for (base, sectors) in spans {
            let description = volume::describe(drive, base, sectors).unwrap_or_else(|e| e.into());
            report(&format!("USB {id} LBA {base}: {description}"));
        }
    }
}

#[cfg(feature = "lab-https")]
pub fn online_body() -> Option<alloc::vec::Vec<u8>> {
    let record = RECORD.lock().take()?;
    Some(record.online())
}

pub fn finish(mut report: impl FnMut(&str)) {
    let Some(record) = RECORD.lock().take() else {
        return;
    };
    if !crate::boot_argument(b"wifi-log=usb") || crate::boot_argument(b"wifi-log=online") {
        return;
    }
    // Retry discovery only. Even an unsuccessful write may have touched
    // the FAT or a record, so never replay the append.
    const ATTEMPTS: usize = 4;
    let mut drives;
    let mut attempt = 1;
    let mut attempted_append = false;
    let reason = loop {
        if attempt > 1 {
            pause_ms(350);
            xhci::rescan_for_lab_log();
        }
        drives = xhci::volumes()
            .into_iter()
            .map(|usb| Drive {
                usb,
                failed: Default::default(),
            })
            .collect::<alloc::vec::Vec<_>>();
        let found = discover(&drives, |line| report(&format!("lab-log: {line}")));
        let outcome = match &found {
            Ok(Some(_)) => "KUI-LOG found",
            Ok(None) => "no matching volume",
            Err(e) => e,
        };
        report(&format!(
            "lab-log: discovery {attempt}/{ATTEMPTS} storage={} {outcome}",
            drives.len()
        ));
        match found {
            Ok(None) if attempt < ATTEMPTS => attempt += 1,
            Ok(None) => break "log export failed, no volume matched",
            Err(e) => break e,
            Ok(Some(file)) => {
                attempted_append = true;
                match append(file, record) {
                    Ok(n) => {
                        report(&format!("lab-log: KUIBOOT.LOG appended {n} bytes"));
                        return;
                    }
                    Err(e) => break e,
                }
            }
        }
    };
    for (i, drive) in drives.iter().enumerate() {
        if let Some((lba, len)) = drive.failed.get() {
            report(&format!(
                "lab-log: USB {} failed transfer LBA={lba} bytes={len}",
                i + 1
            ));
        }
    }
    if attempted_append {
        report("lab-log: append failed after volume discovery. Check the stick before reuse.");
    } else {
        inventory(&drives, |line| report(&format!("lab-log: {line}")));
    }
    report(&format!("lab-log: ERROR {reason}"));
    report("lab-log: continuing to desktop in 5 seconds. Press F1 there to review the boot log.");
    pause_ms(5000);
}

fn pause_ms(ms: u64) {
    let start = crate::arch::pic_pit::uptime_ms();
    for _ in 0..ms * 100_000 {
        if crate::arch::pic_pit::uptime_ms().saturating_sub(start) >= ms {
            break;
        }
        core::hint::spin_loop();
    }
}
