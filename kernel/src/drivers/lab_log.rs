//! Opt-in, one-shot export after the probe has relinquished DMA. Never
//! enumerate internal controllers or follow the boot device.
mod record;
mod volume;
use super::{block::Request, xhci};
use alloc::format;
use volume::Result;

static RECORD: spin::Mutex<Option<record::Record>> = spin::Mutex::new(None);

pub fn line(msg: &str) {
    if crate::wifi_lab() && !msg.starts_with("lab-log:") {
        RECORD
            .lock()
            .get_or_insert_with(record::Record::default)
            .line(msg);
    }
}

impl volume::Media for xhci::Volume {
    fn read(&self, start: u64, bytes: &mut [u8]) -> Result<()> {
        for (i, chunk) in bytes.chunks_mut(4096).enumerate() {
            if !self.io(start + i as u64 * 8, Request::Read(chunk)) {
                return Err("log USB read failed");
            }
        }
        Ok(())
    }
    fn write(&self, start: u64, bytes: &[u8]) -> Result<()> {
        for (i, chunk) in bytes.chunks(4096).enumerate() {
            if !self.io(start + i as u64 * 8, Request::Write(chunk)) {
                return Err("log USB read-only or write failed");
            }
        }
        Ok(())
    }
    fn flush(&self) -> Result<()> {
        self.io(0, Request::Flush)
            .then_some(())
            .ok_or("log USB flush failed")
    }
}

fn export(record: record::Record, drives: &[xhci::Volume]) -> Result<Option<usize>> {
    let mut target = None;
    for stick in drives.iter().filter(|s| s.removable == Some(true)) {
        for (base, sectors) in super::block::log_spans(*stick) {
            if let Some(file) = volume::find(stick, base, sectors)? {
                if target.replace(file).is_some() {
                    return Err("multiple KUI-LOG volumes; attach only one");
                }
            }
        }
    }
    let Some(file) = target else { return Ok(None) };
    let time = super::rtc::unix_seconds();
    file.append(|seq| {
        record.finish(
            seq,
            option_env!("KUI_BUILD_SHA").unwrap_or("unknown"),
            crate::boot_argument(b"wifi-wpa2=prompt"),
            time,
        )
    })
    .map(Some)
}

// Only on a failed lab export. Never buffer volume names in a boot record.
fn inventory(drives: &[xhci::Volume], mut report: impl FnMut(&str)) {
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
    for (index, &stick) in drives.iter().enumerate() {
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
            let description = volume::describe(&stick, base, sectors).unwrap_or_else(|e| e.into());
            report(&format!("USB {id} LBA {base}: {description}"));
        }
    }
}

pub fn finish(fb: &mut crate::gfx::Framebuffer, row: &mut i32) {
    let Some(record) = RECORD.lock().take() else {
        return;
    };
    let drives = xhci::volumes();
    let reason = match export(record, &drives) {
        Ok(Some(n)) => {
            if *row + 16 > fb.height {
                fb.clear(0);
                *row = 8;
            }
            crate::boot_log(fb, row, &format!("lab-log: KUIBOOT.LOG appended {n} bytes"));
            return;
        }
        Ok(None) => "log export failed, no volume matched",
        Err(e) => e,
    };
    // Keep the last few radio messages visible when there is room. Reserve
    // the error banner even if the inventory fills a page.
    if *row + 8 * 16 > fb.height {
        fb.clear(0);
        *row = 8;
    }
    inventory(&drives, |line| {
        if *row + 48 > fb.height {
            fb.clear(0);
            *row = 8;
        }
        crate::boot_log(fb, row, &format!("lab-log: {line}"));
    });
    let message = format!("lab-log: ERROR {reason}");
    fb.fill_rect(0, *row, fb.width, 24, 0x9c1515);
    fb.draw_text(8, *row + 4, &message, 0xffffff, true);
    fb.present();
    crate::serial_println!("{}", message);
    *row += 24;
    crate::boot_log(fb, row, "lab-log: continuing to desktop in 5 seconds");
    let start = crate::arch::pic_pit::uptime_ms();
    for _ in 0..500_000_000 {
        if crate::arch::pic_pit::uptime_ms().saturating_sub(start) >= 5000 {
            break;
        }
        core::hint::spin_loop();
    }
}
