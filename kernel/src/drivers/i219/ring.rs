//! Queue zero in legacy mode. RX and TX each occupy 1024 bytes in the
//! first DMA page. The following pages hold fixed 2 KiB buffers, RX first.
//! The NIC sees physical addresses. Never follow an address from writeback.

pub const COUNT: usize = 64;
pub const BUFFER: usize = 2048;
pub const RING_BYTES: usize = COUNT * 16;
pub const DMA_PAGES: usize = 1 + 2 * COUNT * BUFFER / 4096;
pub const DD: u8 = 1;
const EOP: u8 = 2;
const _: () = assert!(2 * RING_BYTES <= 4096 && RING_BYTES % 128 == 0);

// Little endian. NIC writes length/checksum at 8..12, DD/EOP at 12,
// errors at 13 and VLAN at 14..16. RCTL strips the four-byte FCS.
#[repr(C, align(16))]
#[derive(Clone, Copy, Default)]
pub struct Rx {
    pub addr: u64,
    pub len: u16,
    pub checksum: u16,
    pub status: u8,
    pub errors: u8,
    pub vlan: u16,
}

// Length at 8, checksum offset at 10, command at 11. RS requests DD at 12.
#[repr(C, align(16))]
#[derive(Clone, Copy, Default)]
pub struct Tx {
    pub addr: u64,
    pub len: u16,
    pub cso: u8,
    pub cmd: u8,
    pub status: u8,
    pub css: u8,
    pub vlan: u16,
}
const _: () = assert!(size_of::<Rx>() == 16 && size_of::<Tx>() == 16);

pub fn buffer(base: u64, index: usize, tx: bool) -> u64 {
    base + 4096 + ((index + if tx { COUNT } else { 0 }) * BUFFER) as u64
}

pub fn next(index: usize) -> usize {
    (index + 1) % COUNT
}

impl Tx {
    pub fn packet(addr: u64, len: usize) -> Option<Self> {
        (14..=1518).contains(&len).then_some(Self {
            addr,
            len: len as u16,
            cmd: 1 | 2 | 8, // EOP, insert FCS, report status
            ..Self::default()
        })
    }
}

#[derive(Default)]
pub struct Producer {
    pub tail: usize,
    pub oldest: usize,
}

impl Producer {
    // Leave a gap so that TDT == TDH always means empty. Reclaim just one
    // completed slot when full. Never spin waiting for a stalled transmitter.
    pub fn reserve(&mut self, done: impl FnOnce(usize) -> bool) -> Option<usize> {
        let slot = self.tail;
        let new_tail = next(slot);
        if new_tail == self.oldest {
            if !done(self.oldest) {
                return None;
            }
            self.oldest = next(self.oldest);
        }
        self.tail = new_tail;
        Some(slot)
    }
}

#[derive(Default)]
pub struct Consumer {
    pub head: usize,
    dropping: bool,
}

impl Consumer {
    // Called only for DD descriptors. Discard *all* fragments through EOP,
    // including when a split packet crosses a ring wrap or a poll boundary.
    pub fn consume(&mut self, desc: Rx, capacity: usize) -> Option<usize> {
        let len = desc.len as usize;
        let valid = !self.dropping
            && desc.status & EOP != 0
            && desc.errors == 0
            && (14..=1518).contains(&len)
            && len <= capacity;
        self.dropping = desc.status & EOP == 0;
        self.head = next(self.head);
        valid.then_some(len)
    }
}

// The PCH loads receive address zero from platform configuration. Unlike
// 8254x, there is no discrete EEPROM to poll with the old EERD protocol.
pub fn mac(ral: u32, rah: u32) -> Option<[u8; 6]> {
    let [a, b, c, d] = ral.to_le_bytes();
    let addr = [a, b, c, d, rah as u8, (rah >> 8) as u8];
    (rah != u32::MAX && rah & (1 << 31) != 0 && a & 1 == 0 && addr != [0; 6]).then_some(addr)
}

pub fn link(status: u32) -> Option<(u16, &'static str)> {
    if status == u32::MAX || status & 2 == 0 {
        return None;
    }
    let speed = match (status >> 6) & 3 {
        0 => 10,
        1 => 100,
        _ => 1000,
    };
    Some((speed, if status & 1 != 0 { "full" } else { "half" }))
}
