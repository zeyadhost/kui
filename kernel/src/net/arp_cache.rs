use alloc::collections::BTreeMap;

/// In-memory IPv4 -> MAC ARP table cache.
pub struct ArpTable {
    entries: BTreeMap<[u8; 4], [u8; 6]>,
}

impl ArpTable {
    pub const fn new() -> Self {
        Self {
            entries: BTreeMap::new(),
        }
    }

    pub fn insert(&mut self, ip: [u8; 4], mac: [u8; 6]) {
        if ip == [0, 0, 0, 0] || mac == [0u8; 6] || (mac[0] & 1) != 0 {
            return;
        }
        self.entries.insert(ip, mac);
    }

    pub fn lookup(&self, ip: [u8; 4]) -> Option<[u8; 6]> {
        self.entries.get(&ip).copied()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }
}
