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

fn export(record: record::Record) -> Result<Option<usize>> {
    let drives = xhci::volumes();
    let mut target = None;
    for stick in drives.iter().filter(|s| s.removable) {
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

pub fn finish(fb: &mut crate::gfx::Framebuffer, row: &mut i32) {
    let Some(record) = RECORD.lock().take() else {
        return;
    };
    let result = match export(record) {
        Ok(None) => return,
        Ok(Some(n)) => Ok(n),
        Err(e) => Err(e),
    };
    if *row + 16 > fb.height {
        fb.clear(0);
        *row = 8;
    }
    match result {
        Ok(n) => crate::boot_log(fb, row, &format!("lab-log: KUIBOOT.LOG appended {n} bytes")),
        Err(e) => {
            crate::boot_log(
                fb,
                row,
                &format!("lab-log: ERROR {e}; continuing to desktop"),
            );
            let start = crate::arch::pic_pit::uptime_ms();
            for _ in 0..150_000_000 {
                if crate::arch::pic_pit::uptime_ms().saturating_sub(start) >= 3000 {
                    break;
                }
                core::hint::spin_loop();
            }
        }
    }
}
