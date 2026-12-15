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

fn discover(drives: &[xhci::Volume]) -> Result<Option<volume::Target<'_, xhci::Volume>>> {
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
    Ok(target)
}

fn append(file: volume::Target<'_, xhci::Volume>, record: record::Record) -> Result<usize> {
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
    // Retry discovery only. Even an unsuccessful write may have touched
    // the FAT or a record, so never replay the append.
    const ATTEMPTS: usize = 4;
    let mut drives;
    let mut attempt = 1;
    let reason = loop {
        if attempt > 1 {
            pause_ms(350);
            xhci::rescan_for_lab_log();
        }
        drives = xhci::volumes();
        let found = discover(&drives);
        let outcome = match &found {
            Ok(Some(_)) => "KUI-LOG found",
            Ok(None) => "no matching volume",
            Err(e) => e,
        };
        if *row + 16 > fb.height {
            fb.clear(0);
            *row = 8;
        }
        crate::boot_log(
            fb,
            row,
            &format!(
                "lab-log: discovery {attempt}/{ATTEMPTS} storage={} {outcome}",
                drives.len()
            ),
        );
        match found {
            Ok(None) if attempt < ATTEMPTS => attempt += 1,
            Ok(None) => break "log export failed, no volume matched",
            Err(e) => break e,
            Ok(Some(file)) => match append(file, record) {
                Ok(n) => {
                    if *row + 16 > fb.height {
                        fb.clear(0);
                        *row = 8;
                    }
                    crate::boot_log(fb, row, &format!("lab-log: KUIBOOT.LOG appended {n} bytes"));
                    return;
                }
                Err(e) => break e,
            },
        }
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
