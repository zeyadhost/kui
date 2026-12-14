//! Opt-in, one-shot export after the probe has relinquished DMA. Never
//! invoke the general block layer or discover filesystems on other disks.
mod record;
mod volume;
use super::{block::Request, xhci};
use alloc::format;
use volume::Result;

static RECORD: spin::Mutex<Option<record::Record>> = spin::Mutex::new(None);

pub fn line(msg: &str) {
    if crate::wifi_lab() && crate::boot_argument(b"wifi-log=volume") && !msg.starts_with("lab-log:")
    {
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
                return Err("boot USB read failed");
            }
        }
        Ok(())
    }
    fn write(&self, start: u64, bytes: &[u8]) -> Result<()> {
        for (i, chunk) in bytes.chunks(4096).enumerate() {
            if !self.io(start + i as u64 * 8, Request::Write(chunk)) {
                return Err("boot USB read-only or write failed");
            }
        }
        Ok(())
    }
    fn flush(&self) -> Result<()> {
        self.io(0, Request::Flush)
            .then_some(())
            .ok_or("boot USB flush failed")
    }
}

fn guid(id: limine::file::Uuid) -> [u8; 16] {
    let mut bytes = [0; 16];
    bytes[..4].copy_from_slice(&id.a.to_le_bytes());
    bytes[4..6].copy_from_slice(&id.b.to_le_bytes());
    bytes[6..8].copy_from_slice(&id.c.to_le_bytes());
    bytes[8..].copy_from_slice(&id.d);
    bytes
}

fn export(record: record::Record) -> Result<usize> {
    let file = crate::EXECUTABLE_FILE_REQUEST
        .get_response()
        .ok_or("no boot file")?
        .file();
    let pin = file
        .string()
        .to_bytes()
        .split(|b| b.is_ascii_whitespace())
        .find_map(|s| s.strip_prefix(b"wifi-log-layout="))
        .filter(|s| s.len() == 64)
        .ok_or("use the prepared KUI-LOG USB boot image")?;
    let disk = guid(file.gpt_disk_id().ok_or("no boot disk GUID")?);
    let part = guid(file.gpt_partition_id().ok_or("no boot partition GUID")?);
    if file.partition_idx().map(|i| i.get()) != Some(1) {
        return Err("unexpected boot partition");
    }
    let drives = xhci::volumes();
    let [stick] = drives.as_slice() else {
        return Err("need exactly one USB storage device");
    };
    if !stick.removable || stick.sectors < 2048 + 131072 {
        return Err("need removable KUI-LOG USB stick");
    }
    let time = super::rtc::unix_seconds();
    volume::append(stick, &disk, &part, pin, |seq| {
        Ok(record.finish(
            seq,
            option_env!("KUI_BUILD_SHA").unwrap_or("unknown"),
            crate::boot_argument(b"wifi-wpa2=prompt"),
            time,
        ))
    })
}

pub fn finish(fb: &mut crate::gfx::Framebuffer, row: &mut i32) {
    let Some(record) = RECORD.lock().take() else {
        return;
    };
    if *row + 16 > fb.height {
        fb.clear(0);
        *row = 8;
    }
    match export(record) {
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
