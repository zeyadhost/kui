//! Bare-metal Intel 82540EM (e1000) Gigabit Ethernet NIC driver.
//!
//! Uses polled RX/TX DMA descriptor rings (32 RX + 32 TX, 2048-byte buffers each)
//! allocated from physically contiguous 4 KiB pages via `mm::pmm::alloc_contiguous`
//! and mapped MMIO BAR0 via `mm::paging::map_mmio`.

use alloc::vec::Vec;
use core::sync::atomic::{fence, Ordering};

use spin::Mutex;

use crate::arch::gdt_idt::without_interrupts;
use crate::drivers::pci::PciDevice;
use crate::mm::{paging, phys_to_virt, pmm};

const INTEL_VENDOR_ID: u16 = 0x8086;
const E1000_DEVICE_IDS: [u16; 4] = [0x100E, 0x100F, 0x10D3, 0x1004];

const MMIO_BAR0_SIZE: usize = 128 * 1024;

// Register offsets
const REG_CTRL: u32 = 0x0000;
const REG_STATUS: u32 = 0x0008;
const REG_EERD: u32 = 0x0014;
const REG_ICR: u32 = 0x00C0;
const REG_IMC: u32 = 0x00D8;
const REG_RCTL: u32 = 0x0100;
const REG_TCTL: u32 = 0x0400;
const REG_TIPG: u32 = 0x0410;
const REG_RDBAL: u32 = 0x2800;
const REG_RDBAH: u32 = 0x2804;
const REG_RDLEN: u32 = 0x2808;
const REG_RDH: u32 = 0x2810;
const REG_RDT: u32 = 0x2818;
const REG_TDBAL: u32 = 0x3800;
const REG_TDBAH: u32 = 0x3804;
const REG_TDLEN: u32 = 0x3808;
const REG_TDH: u32 = 0x3810;
const REG_TDT: u32 = 0x3818;
const REG_MTA_BASE: u32 = 0x5200;
const REG_RAL0: u32 = 0x5400;
const REG_RAH0: u32 = 0x5404;

// CTRL register bits
const CTRL_LRST: u32 = 1 << 3;
const CTRL_ASDE: u32 = 1 << 5;
const CTRL_SLU: u32 = 1 << 6;
const CTRL_RST: u32 = 1 << 26;
const CTRL_VME: u32 = 1 << 30;
const CTRL_PHY_RST: u32 = 1 << 31;

// STATUS register bits
const STATUS_LU: u32 = 1 << 1;

// RCTL register bits
const RCTL_EN: u32 = 1 << 1;
const RCTL_SBP: u32 = 1 << 2;
const RCTL_UPE: u32 = 1 << 3;
const RCTL_MPE: u32 = 1 << 4;
const RCTL_BAM: u32 = 1 << 15;
const RCTL_BSIZE_2048: u32 = 0 << 16;
const RCTL_SECRC: u32 = 1 << 26;

// TCTL register bits
const TCTL_EN: u32 = 1 << 1;
const TCTL_PSP: u32 = 1 << 3;
const TCTL_CT_SHIFT: u32 = 4;
const TCTL_COLD_SHIFT: u32 = 12;

// Descriptor ring configuration
const NUM_RX_DESC: usize = 32;
const NUM_TX_DESC: usize = 32;
const BUF_SIZE: usize = 2048;

// Descriptor flags
const RXD_STAT_DD: u8 = 1 << 0;
const TXD_CMD_EOP: u8 = 1 << 0;
const TXD_CMD_IFCS: u8 = 1 << 1;
const TXD_CMD_RS: u8 = 1 << 3;
const TXD_STAT_DD: u8 = 1 << 0;

#[repr(C, align(16))]
#[derive(Clone, Copy)]
struct RxDesc {
    addr: u64,
    length: u16,
    checksum: u16,
    status: u8,
    errors: u8,
    special: u16,
}

#[repr(C, align(16))]
#[derive(Clone, Copy)]
struct TxDesc {
    addr: u64,
    length: u16,
    cso: u8,
    cmd: u8,
    status: u8,
    css: u8,
    special: u16,
}

struct E1000Device {
    mmio_base: u64,
    mac: [u8; 6],
    rx_descs_virt: u64,
    rx_bufs_virt: u64,
    rx_cur: usize,
    tx_descs_virt: u64,
    tx_bufs_phys: u64,
    tx_bufs_virt: u64,
    tx_cur: usize,
}

static E1000: Mutex<Option<E1000Device>> = Mutex::new(None);

#[inline]
unsafe fn mmio_read32(base: u64, offset: u32) -> u32 {
    core::ptr::read_volatile((base + offset as u64) as *const u32)
}

#[inline]
unsafe fn mmio_write32(base: u64, offset: u32, val: u32) {
    core::ptr::write_volatile((base + offset as u64) as *mut u32, val);
}

unsafe fn read_eeprom_word(mmio_base: u64, addr: u8, device_id: u16) -> Option<u16> {
    // 82574L (0x10D3) uses shifted address (bits 15:2) and DONE at bit 1;
    // classic 82540EM/82545EM/82543GC use address at bits 15:8 and DONE at bit 4.
    let (cmd, done_mask) = if device_id == 0x10D3 {
        (((addr as u32) << 2) | 1, 1u32 << 1)
    } else {
        (((addr as u32) << 8) | 1, 1u32 << 4)
    };

    mmio_write32(mmio_base, REG_EERD, cmd);
    for _ in 0..20_000 {
        let val = mmio_read32(mmio_base, REG_EERD);
        if (val & done_mask) != 0 {
            return Some(((val >> 16) & 0xFFFF) as u16);
        }
        core::hint::spin_loop();
    }
    None
}

unsafe fn read_mac(mmio_base: u64, device_id: u16) -> [u8; 6] {
    if let (Some(w0), Some(w1), Some(w2)) = (
        read_eeprom_word(mmio_base, 0, device_id),
        read_eeprom_word(mmio_base, 1, device_id),
        read_eeprom_word(mmio_base, 2, device_id),
    ) {
        let mac = [
            (w0 & 0xFF) as u8,
            (w0 >> 8) as u8,
            (w1 & 0xFF) as u8,
            (w1 >> 8) as u8,
            (w2 & 0xFF) as u8,
            (w2 >> 8) as u8,
        ];
        let all_zero = mac.iter().all(|&b| b == 0x00);
        let all_ff = mac.iter().all(|&b| b == 0xFF);
        if !all_zero && !all_ff {
            return mac;
        }
    }

    // Fallback to RAL0 / RAH0 receive address registers
    let ral = mmio_read32(mmio_base, REG_RAL0);
    let rah = mmio_read32(mmio_base, REG_RAH0);
    [
        (ral & 0xFF) as u8,
        ((ral >> 8) & 0xFF) as u8,
        ((ral >> 16) & 0xFF) as u8,
        ((ral >> 24) & 0xFF) as u8,
        (rah & 0xFF) as u8,
        ((rah >> 8) & 0xFF) as u8,
    ]
}

/// Detects and initializes an Intel e1000 NIC from the enumerated PCI device list.
/// Returns the hardware MAC address if initialization succeeds.
pub fn init(pci_devices: &[PciDevice]) -> Option<[u8; 6]> {
    let dev = pci_devices.iter().find(|d| {
        d.vendor_id == INTEL_VENDOR_ID && E1000_DEVICE_IDS.contains(&d.device_id)
    })?;

    dev.enable_bus_master_mmio();
    let bar0 = dev.read_bar(0);
    if bar0.is_io || bar0.base == 0 {
        crate::serial_println!("[e1000] invalid BAR0 (base={:#x}, is_io={})", bar0.base, bar0.is_io);
        return None;
    }

    let mmio_base = paging::map_mmio(bar0.base, MMIO_BAR0_SIZE);

    // Allocate physically contiguous DMA rings and packet buffers (all zeroed by PMM)
    let rx_descs_phys = pmm::alloc_contiguous(1)?;
    let rx_bufs_pages = (NUM_RX_DESC * BUF_SIZE + pmm::PAGE_SIZE - 1) / pmm::PAGE_SIZE;
    let rx_bufs_phys = pmm::alloc_contiguous(rx_bufs_pages)?;

    let tx_descs_phys = pmm::alloc_contiguous(1)?;
    let tx_bufs_pages = (NUM_TX_DESC * BUF_SIZE + pmm::PAGE_SIZE - 1) / pmm::PAGE_SIZE;
    let tx_bufs_phys = pmm::alloc_contiguous(tx_bufs_pages)?;

    let rx_descs_virt = phys_to_virt(rx_descs_phys) as u64;
    let rx_bufs_virt = phys_to_virt(rx_bufs_phys) as u64;
    let tx_descs_virt = phys_to_virt(tx_descs_phys) as u64;
    let tx_bufs_virt = phys_to_virt(tx_bufs_phys) as u64;

    let mac = unsafe {
        // Mask all interrupts before reset
        mmio_write32(mmio_base, REG_IMC, 0xFFFF_FFFF);

        // Device reset
        let ctrl = mmio_read32(mmio_base, REG_CTRL);
        mmio_write32(mmio_base, REG_CTRL, ctrl | CTRL_RST);
        for _ in 0..100_000 {
            if (mmio_read32(mmio_base, REG_CTRL) & CTRL_RST) == 0 {
                break;
            }
            core::hint::spin_loop();
        }
        for _ in 0..20_000 {
            core::hint::spin_loop();
        }

        // Keep interrupts masked (clean polled RX/TX) and clear any pending ICR bits
        mmio_write32(mmio_base, REG_IMC, 0xFFFF_FFFF);
        let _ = mmio_read32(mmio_base, REG_ICR);

        // Set Link Up + Auto-Speed Detection Enable
        let ctrl = mmio_read32(mmio_base, REG_CTRL);
        mmio_write32(
            mmio_base,
            REG_CTRL,
            (ctrl | CTRL_SLU | CTRL_ASDE) & !(CTRL_LRST | CTRL_VME | CTRL_PHY_RST),
        );

        // Read MAC address from EEPROM (with RAL0/RAH0 fallback)
        let mac = read_mac(mmio_base, dev.device_id);

        // Program RAL0 / RAH0 (AV bit 31 set) and clear Multicast Table Array
        let ral = (mac[0] as u32)
            | ((mac[1] as u32) << 8)
            | ((mac[2] as u32) << 16)
            | ((mac[3] as u32) << 24);
        let rah = (mac[4] as u32) | ((mac[5] as u32) << 8) | (1u32 << 31);
        mmio_write32(mmio_base, REG_RAL0, ral);
        mmio_write32(mmio_base, REG_RAH0, rah);

        for i in 0..128u32 {
            mmio_write32(mmio_base, REG_MTA_BASE + i * 4, 0);
        }

        // Populate RX descriptor ring
        let rx_ring = rx_descs_virt as *mut RxDesc;
        for i in 0..NUM_RX_DESC {
            let desc = RxDesc {
                addr: rx_bufs_phys + (i * BUF_SIZE) as u64,
                length: 0,
                checksum: 0,
                status: 0,
                errors: 0,
                special: 0,
            };
            core::ptr::write_volatile(rx_ring.add(i), desc);
        }

        // Populate TX descriptor ring (mark DD initially so slots are ready to use)
        let tx_ring = tx_descs_virt as *mut TxDesc;
        for i in 0..NUM_TX_DESC {
            let desc = TxDesc {
                addr: tx_bufs_phys + (i * BUF_SIZE) as u64,
                length: 0,
                cso: 0,
                cmd: 0,
                status: TXD_STAT_DD,
                css: 0,
                special: 0,
            };
            core::ptr::write_volatile(tx_ring.add(i), desc);
        }

        fence(Ordering::SeqCst);

        // Configure RX registers
        mmio_write32(mmio_base, REG_RDBAL, (rx_descs_phys & 0xFFFF_FFFF) as u32);
        mmio_write32(mmio_base, REG_RDBAH, (rx_descs_phys >> 32) as u32);
        mmio_write32(mmio_base, REG_RDLEN, (NUM_RX_DESC * core::mem::size_of::<RxDesc>()) as u32);
        mmio_write32(mmio_base, REG_RDH, 0);
        mmio_write32(mmio_base, REG_RDT, (NUM_RX_DESC - 1) as u32);
        mmio_write32(
            mmio_base,
            REG_RCTL,
            RCTL_EN | RCTL_SBP | RCTL_UPE | RCTL_MPE | RCTL_BAM | RCTL_BSIZE_2048 | RCTL_SECRC,
        );

        // Configure TX registers
        mmio_write32(mmio_base, REG_TDBAL, (tx_descs_phys & 0xFFFF_FFFF) as u32);
        mmio_write32(mmio_base, REG_TDBAH, (tx_descs_phys >> 32) as u32);
        mmio_write32(mmio_base, REG_TDLEN, (NUM_TX_DESC * core::mem::size_of::<TxDesc>()) as u32);
        mmio_write32(mmio_base, REG_TDH, 0);
        mmio_write32(mmio_base, REG_TDT, 0);
        mmio_write32(
            mmio_base,
            REG_TCTL,
            TCTL_EN | TCTL_PSP | (0x10 << TCTL_CT_SHIFT) | (0x40 << TCTL_COLD_SHIFT),
        );
        mmio_write32(mmio_base, REG_TIPG, 0x0060_200A);

        // Ensure interrupts remain masked
        mmio_write32(mmio_base, REG_IMC, 0xFFFF_FFFF);

        mac
    };

    without_interrupts(|| {
        *E1000.lock() = Some(E1000Device {
            mmio_base,
            mac,
            rx_descs_virt,
            rx_bufs_virt,
            rx_cur: 0,
            tx_descs_virt,
            tx_bufs_phys,
            tx_bufs_virt,
            tx_cur: 0,
        });
    });

    Some(mac)
}

/// Returns the NIC's 6-byte hardware MAC address if initialized.
pub fn mac() -> Option<[u8; 6]> {
    without_interrupts(|| E1000.lock().as_ref().map(|d| d.mac))
}

/// Returns true if the e1000 hardware reports link-up (`STATUS.LU` bit 1).
pub fn link_up() -> bool {
    without_interrupts(|| {
        let guard = E1000.lock();
        match guard.as_ref() {
            Some(dev) => unsafe { (mmio_read32(dev.mmio_base, REG_STATUS) & STATUS_LU) != 0 },
            None => false,
        }
    })
}

/// Transmits a raw Ethernet frame over the e1000 TX descriptor ring.
pub fn send_frame(frame: &[u8]) -> bool {
    if frame.is_empty() || frame.len() > BUF_SIZE {
        return false;
    }

    without_interrupts(|| {
        let mut guard = E1000.lock();
        let Some(dev) = guard.as_mut() else {
            return false;
        };

        let idx = dev.tx_cur;
        let desc_ptr = unsafe { (dev.tx_descs_virt as *mut TxDesc).add(idx) };

        // Wait briefly for the current TX descriptor to complete if the ring wrapped
        let mut ready = false;
        for _ in 0..100_000 {
            let status = unsafe { core::ptr::read_volatile(core::ptr::addr_of!((*desc_ptr).status)) };
            if (status & TXD_STAT_DD) != 0 {
                ready = true;
                break;
            }
            core::hint::spin_loop();
        }
        if !ready {
            return false;
        }

        unsafe {
            let buf_dst = (dev.tx_bufs_virt + (idx * BUF_SIZE) as u64) as *mut u8;
            core::ptr::copy_nonoverlapping(frame.as_ptr(), buf_dst, frame.len());

            core::ptr::write_volatile(
                core::ptr::addr_of_mut!((*desc_ptr).addr),
                dev.tx_bufs_phys + (idx * BUF_SIZE) as u64,
            );
            core::ptr::write_volatile(core::ptr::addr_of_mut!((*desc_ptr).length), frame.len() as u16);
            core::ptr::write_volatile(core::ptr::addr_of_mut!((*desc_ptr).cso), 0);
            core::ptr::write_volatile(
                core::ptr::addr_of_mut!((*desc_ptr).cmd),
                TXD_CMD_EOP | TXD_CMD_IFCS | TXD_CMD_RS,
            );
            core::ptr::write_volatile(core::ptr::addr_of_mut!((*desc_ptr).status), 0);
            core::ptr::write_volatile(core::ptr::addr_of_mut!((*desc_ptr).css), 0);
            core::ptr::write_volatile(core::ptr::addr_of_mut!((*desc_ptr).special), 0);

            fence(Ordering::SeqCst);

            dev.tx_cur = (idx + 1) % NUM_TX_DESC;
            mmio_write32(dev.mmio_base, REG_TDT, dev.tx_cur as u32);
        }

        true
    })
}

/// Polls the e1000 RX descriptor ring and returns the next received Ethernet frame, if any.
pub fn recv_frame() -> Option<Vec<u8>> {
    without_interrupts(|| {
        let mut guard = E1000.lock();
        let dev = guard.as_mut()?;

        for _ in 0..NUM_RX_DESC {
            fence(Ordering::SeqCst);
            let idx = dev.rx_cur;
            let desc_ptr = unsafe { (dev.rx_descs_virt as *mut RxDesc).add(idx) };
            let status = unsafe { core::ptr::read_volatile(core::ptr::addr_of!((*desc_ptr).status)) };
            if (status & RXD_STAT_DD) == 0 {
                return None;
            }

            let length = unsafe { core::ptr::read_volatile(core::ptr::addr_of!((*desc_ptr).length)) } as usize;
            let errors = unsafe { core::ptr::read_volatile(core::ptr::addr_of!((*desc_ptr).errors)) };

            let packet = if errors == 0 && length > 0 && length <= BUF_SIZE {
                let mut buf = Vec::with_capacity(length);
                unsafe {
                    let src = (dev.rx_bufs_virt + (idx * BUF_SIZE) as u64) as *const u8;
                    buf.extend_from_slice(core::slice::from_raw_parts(src, length));
                }
                Some(buf)
            } else {
                None
            };

            // Recycle descriptor back to hardware
            unsafe {
                core::ptr::write_volatile(core::ptr::addr_of_mut!((*desc_ptr).status), 0);
                core::ptr::write_volatile(core::ptr::addr_of_mut!((*desc_ptr).errors), 0);
                core::ptr::write_volatile(core::ptr::addr_of_mut!((*desc_ptr).length), 0);
                fence(Ordering::SeqCst);

                dev.rx_cur = (idx + 1) % NUM_RX_DESC;
                mmio_write32(dev.mmio_base, REG_RDT, idx as u32);
            }

            if packet.is_some() {
                return packet;
            }
        }

        None
    })
}
