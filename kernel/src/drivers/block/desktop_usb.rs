//! Only the self-contained 8260 desktop entry selects this layout. The
//! existing /home driver sees a 4 MiB disk with its marker at logical LBA 0.
//! Keep all writes within partition 2, even on a much larger physical stick.
use super::{
    super::xhci::{self, Volume},
    Disk, Request, Transport, HOME, SECTOR,
};

const ESP_START: u32 = 2048;
const ESP_SIZE: u32 = 131072;
pub(super) const START: u64 = (ESP_START + ESP_SIZE) as u64;
const SECTORS: u32 = 8192;

pub(super) fn requested() -> bool {
    crate::wifi_desktop() && crate::boot_argument(b"home=desktop-usb")
}

// Require the exact MBR emitted by make-lab-usb.py, including both types,
// no extended/overlapping partitions and no overflow past the device.
// Recheck this and the normal tagged-home marker before each write batch.
pub(super) fn layout(usb: &Volume) -> bool {
    let mut mbr = [0; SECTOR];
    usb.sectors >= START + u64::from(SECTORS)
        && usb.io(0, Request::Read(&mut mbr))
        && mbr[510..] == [0x55, 0xaa]
        && mbr[450] == 0xef
        && mbr[454..458] == ESP_START.to_le_bytes()
        && mbr[458..462] == ESP_SIZE.to_le_bytes()
        && mbr[466] == 0xda
        && mbr[470..474] == (START as u32).to_le_bytes()
        && mbr[474..478] == SECTORS.to_le_bytes()
        && mbr[478..510] == [0; 32]
}

pub(super) fn bind() {
    for attempt in 0..4 {
        if attempt != 0 {
            xhci::retry_storage_discovery();
        }
        let mut found = None;
        for usb in xhci::volumes() {
            let mut disk = Disk::new(SECTORS.into(), Transport::DesktopUsb(usb));
            if disk.accepts() && found.replace(disk).is_some() {
                crate::serial_println!("[block] multiple desktop USB homes, refusing both");
                return;
            }
        }
        if let Some(disk) = found {
            crate::serial_println!("[block] home={} sectors={}", disk.name(), disk.sectors);
            *HOME.lock() = Some(disk);
            return;
        }
    }
    crate::serial_println!("[block] no tagged desktop USB home");
}
