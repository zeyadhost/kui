//! Bounded, single-LUN SCSI transparent / USB bulk-only transport.
//! Keep the validated capacity and command sequence for single-sector I/O.
use super::usb_desc::ConfigInfo;
use alloc::{format, string::String};

#[derive(Debug, Clone, Copy)]
pub struct Pipes {
    input: u8,
    output: u8,
    interface: u8,
}

impl Pipes {
    pub fn input(self) -> u8 {
        self.input
    }

    pub fn output(self) -> u8 {
        self.output
    }

    pub fn interface(self) -> u8 {
        self.interface
    }
}

pub fn pipes(cfg: &ConfigInfo) -> Option<Pipes> {
    let [iface] = cfg.interfaces.as_slice() else {
        return None;
    };
    if cfg.config_value == 0
        || cfg.interface_count != 1
        || (iface.alternate, iface.class, iface.subclass, iface.protocol) != (0, 8, 6, 0x50)
        || iface.endpoints.len() != 2
    {
        return None;
    }
    let endpoint = |input| {
        let ep = iface.endpoints.iter().find(|ep| ep.is_in() == input)?;
        (ep.number() != 0 && ep.address & 0x70 == 0 && ep.attributes == 2 && ep.max_packet == 512)
            .then_some(ep.address)
    };
    Some(Pipes {
        input: endpoint(true)?,
        output: endpoint(false)?,
        interface: iface.number,
    })
}

type Result<T> = core::result::Result<T, &'static str>;

struct Disk<F> {
    endpoints: Pipes,
    tag: u32,
    transfer: F,
}

impl<F: FnMut(u8, &mut [u8]) -> Option<usize>> Disk<F> {
    // Bulk wrappers are little endian, SCSI command fields and replies big endian.
    // Data reads go through a full 512-byte buffer so a drive that skips the data
    // phase and returns a 13-byte CSW directly never overflows an 8-byte request.
    fn read_command(&mut self, cdb: &[u8], bytes: &mut [u8]) -> Result<bool> {
        self.command(cdb, bytes, false)
    }

    fn command(&mut self, cdb: &[u8], bytes: &mut [u8], output: bool) -> Result<bool> {
        if cdb.is_empty() || cdb.len() > 16 || bytes.len() > 512 {
            return Err("unsupported command");
        }
        self.tag = self.tag.wrapping_add(1);
        let tag_bytes = self.tag.to_le_bytes();
        let mut cbw = [0; 31];
        cbw[..4].copy_from_slice(b"USBC");
        cbw[4..8].copy_from_slice(&tag_bytes);
        cbw[8..12].copy_from_slice(&(bytes.len() as u32).to_le_bytes());
        cbw[12] = if output || bytes.is_empty() { 0 } else { 0x80 };
        cbw[14] = cdb.len() as u8;
        cbw[15..15 + cdb.len()].copy_from_slice(cdb);
        if (self.transfer)(self.endpoints.output, &mut cbw) != Some(31) {
            return Err("command failed");
        }

        let mut csw = [0u8; 13];
        let mut n_data = 0usize;
        let mut got_csw = false;
        if output {
            if (self.transfer)(self.endpoints.output, bytes) != Some(bytes.len()) {
                return Err("USB data write failed");
            }
            n_data = bytes.len();
        } else if !bytes.is_empty() {
            let mut scratch = [0u8; 512];
            let n = (self.transfer)(self.endpoints.input, &mut scratch)
                .ok_or("data failed")?
                .min(512);
            // USB Mass Storage BOT: on a failed command the device may skip the
            // data stage and send the CSW immediately.
            if n == 13 && &scratch[..4] == b"USBS" && scratch[4..8] == tag_bytes {
                csw.copy_from_slice(&scratch[..13]);
                got_csw = true;
            } else {
                n_data = n.min(bytes.len());
                bytes[..n_data].copy_from_slice(&scratch[..n_data]);
                for b in &mut bytes[n_data..] {
                    *b = 0;
                }
            }
        }
        if !got_csw {
            let n_csw = (self.transfer)(self.endpoints.input, &mut csw).ok_or("bad status")?;
            if n_csw != 13 {
                return Err("bad status");
            }
        }
        if &csw[..4] != b"USBS" || csw[4..8] != tag_bytes {
            return Err("bad status");
        }
        let residue = u32::from_le_bytes(csw[8..12].try_into().unwrap());
        match csw[12] {
            0 if got_csw => Err("missing data"),
            0 if n_data == bytes.len() && residue == 0 => Ok(true),
            0 => Err("short read"),
            1 => Ok(false),
            _ => Err("phase error"),
        }
    }

    fn sense(&mut self, delay_ms: &mut dyn FnMut(u64)) -> bool {
        delay_ms(20);
        let mut sense = [0u8; 18];
        matches!(
            self.read_command(&[3, 0, 0, 0, 18, 0], &mut sense),
            Ok(true) | Ok(false)
        )
    }
}

pub enum Request<'a> {
    Read(u32, &'a mut [u8; 512]),
    Write(u32, &'a [u8; 512]),
    Flush,
}

#[derive(Debug)]
pub struct Device {
    pub sectors: u32,
    endpoints: Pipes,
    tag: u32,
    offline: bool,
}

impl Device {
    pub fn io(
        &mut self,
        request: Request<'_>,
        transfer: impl FnMut(u8, &mut [u8]) -> Option<usize>,
    ) -> Result<()> {
        use Request::*;
        if self.offline {
            return Err("USB transport lost. Restart with the drive connected.");
        }
        let mut disk = Disk {
            endpoints: self.endpoints,
            tag: self.tag,
            transfer,
        };
        let mut cdb = [0u8; 10];
        if let Read(lba, _) | Write(lba, _) = &request {
            if *lba >= self.sectors {
                return Err("Sector outside USB disk");
            }
            cdb[2..6].copy_from_slice(&lba.to_be_bytes());
            cdb[8] = 1;
        }
        let (result, error) = match request {
            Read(_, out) => {
                cdb[0] = 0x28;
                (disk.read_command(&cdb, out), "USB disk read failed")
            }
            Write(_, data) => {
                cdb[0] = 0x2a;
                let mut buffer = *data;
                (
                    disk.command(&cdb, &mut buffer, true),
                    "USB disk write failed",
                )
            }
            Flush => {
                cdb[0] = 0x35; // SYNCHRONIZE CACHE(10), wait for completion.
                (
                    disk.read_command(&cdb, &mut []),
                    "USB drive could not flush writes",
                )
            }
        };
        // A failed bulk phase may leave the device waiting for payload.
        // Never send another CBW until the controller has been reset.
        self.offline = result.is_err();
        self.tag = disk.tag;
        if matches!(result, Ok(true)) {
            Ok(())
        } else {
            Err(error)
        }
    }
}

pub fn inspect(
    endpoints: Pipes,
    transfer: impl FnMut(u8, &mut [u8]) -> Option<usize>,
    mut delay_ms: impl FnMut(u64),
) -> Result<(String, Device)> {
    let mut disk = Disk {
        endpoints,
        tag: 0,
        transfer,
    };
    // Standard read-only SCSI bring-up: INQUIRY, then TEST UNIT READY to clear
    // any power-on unit attention before asking for capacity. Both are
    // best-effort because some USB bridges reject one of them.
    let mut inquiry = [0u8; 36];
    let _ = disk.read_command(&[0x12, 0, 0, 0, 36, 0], &mut inquiry);
    for _ in 0..3 {
        match disk.read_command(&[0, 0, 0, 0, 0, 0], &mut []) {
            Ok(true) => break,
            _ => {
                let _ = disk.sense(&mut delay_ms);
            }
        }
    }

    let mut capacity = [0u8; 8];
    let read_capacity = [0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    if !matches!(disk.read_command(&read_capacity, &mut capacity), Ok(true)) {
        // A newly reset drive may report unit attention once.
        if !disk.sense(&mut delay_ms)
            || !matches!(disk.read_command(&read_capacity, &mut capacity), Ok(true))
        {
            return Err("media not ready");
        }
    }
    let last = u32::from_be_bytes(capacity[0..4].try_into().unwrap());
    let size = u32::from_be_bytes(capacity[4..8].try_into().unwrap());
    if last == u32::MAX || size != 512 {
        return Err("unsupported capacity or block size");
    }
    let mut sector = [0; 512];
    if !matches!(
        disk.read_command(&[0x28, 0, 0, 0, 0, 0, 0, 0, 1, 0], &mut sector),
        Ok(true)
    ) {
        return Err("sector 0 unavailable");
    }
    let sig = if sector[510..] == [0x55, 0xaa] {
        "55aa"
    } else {
        "none"
    };
    Ok((
        format!("{} MiB, sector 0 read, signature {sig}", (last + 1) / 2048),
        Device {
            sectors: last + 1,
            endpoints,
            tag: disk.tag,
            offline: false,
        },
    ))
}
