//! Minimal polling USB OHCI 1.0a host controller driver for Xbox 360 (Xenon).
//!
//! - Two southbridge OHCI controllers at physical `0xEA002000` and `0xEA004000`.
//! - Runs with MMU off (real mode), so pointer values equal physical bus addresses.
//! - Descriptors in RAM are little-endian; CPU CSRs are native-endian `u32`.
//! - Every DMA structure and buffer owns whole 128-byte cache lines.
//! - Every hardware wait has a timebase deadline. Emulator register stubs that do
//!   not self-clear `HCR` are detected and excluded from DMA safely.

pub const OHCI_TARGETS: [usize; 2] = [0xEA00_2000, 0xEA00_4000];
/// Secondary-bus PCI config space bases for OHCI0 (bus 1, dev 4, fn 0) and OHCI1 (dev 5, fn 0).
pub const OHCI_PCI_CONFIG: [usize; 2] = [0xD012_0000, 0xD012_8000];

pub const REG_REVISION: usize = 0x00;
pub const REG_CONTROL: usize = 0x04;
pub const REG_CMDSTATUS: usize = 0x08;
pub const REG_INTSTATUS: usize = 0x0C;
pub const REG_INTDISABLE: usize = 0x14;
pub const REG_HCCA: usize = 0x18;
pub const REG_PERCURRENTED: usize = 0x1C;
pub const REG_CONTROLHEADED: usize = 0x20;
pub const REG_CONTROLCURRENTED: usize = 0x24;
pub const REG_BULKHEADED: usize = 0x28;
pub const REG_BULKCURRENTED: usize = 0x2C;
pub const REG_FMINTERVAL: usize = 0x34;
pub const REG_PERIODICSTART: usize = 0x40;
pub const REG_RHDESCRA: usize = 0x48;
pub const REG_RHSTATUS: usize = 0x50;
pub const REG_RHPORTSTATUS_BASE: usize = 0x54;

pub const CMD_HCR: u32 = 1 << 0;
pub const CMD_CLF: u32 = 1 << 1;

pub const CTRL_PLE: u32 = 1 << 2;
pub const CTRL_CLE: u32 = 1 << 4;
pub const CTRL_BLE: u32 = 1 << 5;
pub const CTRL_HCFS_MASK: u32 = 3 << 6;
pub const CTRL_HCFS_RESET: u32 = 0;
pub const CTRL_HCFS_OPERATIONAL: u32 = 2 << 6;
pub const CTRL_CBSR_41: u32 = 3;

pub const RH_STATUS_LPSC: u32 = 1 << 16;

pub const PORT_CCS: u32 = 1 << 0;
pub const PORT_PES: u32 = 1 << 1;
pub const PORT_PRS: u32 = 1 << 4;
pub const PORT_PPS: u32 = 1 << 8;
pub const PORT_LSDA: u32 = 1 << 9;
pub const PORT_CSC: u32 = 1 << 16;
pub const PORT_PESC: u32 = 1 << 17;
pub const PORT_OCIC: u32 = 1 << 19;
pub const PORT_PRSC: u32 = 1 << 20;
pub const PORT_CHANGE_BITS: u32 = PORT_CSC | PORT_PESC | (1 << 18) | PORT_OCIC | PORT_PRSC;

pub const ED_DIR_FROMTD: u32 = 0;
pub const ED_DIR_OUT: u32 = 1;
pub const ED_DIR_IN: u32 = 2;
pub const ED_LOW_SPEED: u32 = 1 << 13;
pub const ED_SKIP: u32 = 1 << 14;

pub const TD_PID_SETUP: u32 = 0 << 19;
pub const TD_PID_OUT: u32 = 1 << 19;
pub const TD_PID_IN: u32 = 2 << 19;
pub const TD_SHORTOK: u32 = 1 << 18;
pub const TD_NOINT: u32 = 7 << 21;
pub const TD_DT_DATA0: u32 = 2 << 24;
pub const TD_DT_DATA1: u32 = 3 << 24;
pub const TD_CC_NOT_ACCESSED: u32 = 0xF << 28;

pub fn port_status_reg(port: u8) -> usize {
    REG_RHPORTSTATUS_BASE + (usize::from(port).saturating_sub(1)) * 4
}

pub fn is_stall(cc: u32) -> bool {
    cc == 4
}

#[cfg(target_arch = "powerpc64")]
mod hw {
    use super::*;

    #[derive(Debug, Default, Clone)]
    pub struct UsbStatusSummary {
        pub controllers_ok: usize,
        pub controllers_present: usize,
        pub root_ports: usize,
        pub devices: usize,
        pub keyboards: usize,
        pub mice: usize,
        pub pads: usize,
        pub usb_ports: usize,
        pub usb_connected: usize,
        pub details: alloc::vec::Vec<alloc::string::String>,
    }

    #[derive(Debug, Default)]
    pub struct UsbPoll {
        pub dx: i32,
        pub dy: i32,
        pub wheel: i32,
        pub left: bool,
        pub right: bool,
        pub middle: bool,
        pub keys: alloc::vec::Vec<crate::arch::xenon::usb_hid::InputKey>,
        pub mouse_present: bool,
        pub kb_present: bool,
    }
    use alloc::vec::Vec;
    use core::cell::UnsafeCell;
    use core::ptr;

    use crate::arch::xenon::timebase;
    use crate::arch::xenon::usb_desc::{
        is_wired_pad, is_wireless_receiver, parse_config_descriptor, parse_device_descriptor,
        EndpointInfo, SetupPacket, DESC_CONFIG, DESC_DEVICE, HID_CLASS,
    };
    use crate::arch::xenon::usb_hid::{
        decode_pad_report, map_pad_to_keys, parse_mouse_report, KeyboardDecoder,
        PadPacket, PadState,
    };

    const CACHE_LINE: usize = 128;
    const MAX_PORTS: u8 = 8;
    const MAX_DEVICES: usize = 8;
    const MAX_PIPES: usize = 32;
    const CONTROL_TDS: usize = 8;
    const MAX_POLL_KEYS: usize = 64;

    #[repr(C, align(256))]
    struct HccaBlock([u8; 256]);
    #[repr(C, align(128))]
    #[derive(Clone, Copy)]
    struct EdLine([u32; 4]);
    #[repr(C, align(128))]
    #[derive(Clone, Copy)]
    struct TdLine([u32; 4]);
    #[repr(C, align(128))]
    #[derive(Clone, Copy)]
    struct BufLine([u8; 128]);
    #[repr(C, align(128))]
    struct DataBuffer([u8; 512]);

    impl EdLine {
        fn get(&self, i: usize) -> u32 {
            u32::from_le(self.0[i])
        }
        fn set(&mut self, i: usize, v: u32) {
            self.0[i] = v.to_le();
        }
    }
    impl TdLine {
        fn get(&self, i: usize) -> u32 {
            u32::from_le(self.0[i])
        }
        fn set(&mut self, i: usize, v: u32) {
            self.0[i] = v.to_le();
        }
    }

    fn flush_line(p: *const u8) {
        unsafe {
            core::arch::asm!("dcbst 0, {0}", in(reg) p, options(nostack));
            core::arch::asm!("sync", options(nostack));
        }
    }

    fn inval_line(p: *const u8) {
        unsafe {
            core::arch::asm!("sync", options(nostack));
            core::arch::asm!("dcbf 0, {0}", in(reg) p, options(nostack));
            core::arch::asm!("sync", options(nostack));
        }
    }

    fn flush_bytes(p: *const u8, len: usize) {
        let first = p as usize & !(CACHE_LINE - 1);
        let end = (p as usize + len + CACHE_LINE - 1) & !(CACHE_LINE - 1);
        let mut cur = first;
        while cur < end {
            flush_line(cur as *const u8);
            cur += CACHE_LINE;
        }
    }

    struct DmaArena {
        hcca: HccaBlock,
        control_ed: EdLine,
        sentinel_td: TdLine,
        control_tds: [TdLine; CONTROL_TDS],
        setup_buf: BufLine,
        data_buf: DataBuffer,
        pipe_eds: [EdLine; MAX_PIPES],
        pipe_tds: [TdLine; MAX_PIPES],
        pipe_bufs: [BufLine; MAX_PIPES],
    }

    impl DmaArena {
        const fn new() -> Self {
            Self {
                hcca: HccaBlock([0; 256]),
                control_ed: EdLine([0; 4]),
                sentinel_td: TdLine([0; 4]),
                control_tds: [TdLine([0; 4]); CONTROL_TDS],
                setup_buf: BufLine([0; 128]),
                data_buf: DataBuffer([0; 512]),
                pipe_eds: [EdLine([0; 4]); MAX_PIPES],
                pipe_tds: [TdLine([0; 4]); MAX_PIPES],
                pipe_bufs: [BufLine([0; 128]); MAX_PIPES],
            }
        }
    }

    struct GlobalDma(UnsafeCell<DmaArena>);
    unsafe impl Sync for GlobalDma {}
    static DMA_ARENAS: [GlobalDma; 2] = [
        GlobalDma(UnsafeCell::new(DmaArena::new())),
        GlobalDma(UnsafeCell::new(DmaArena::new())),
    ];

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum DeviceKind {
        None,
        Keyboard,
        Mouse,
        WiredPad,
        WirelessReceiver,
    }

    #[derive(Clone, Copy)]
    struct Pipe {
        used: bool,
        dir_in: bool,
        pending: bool,
        device_idx: usize,
        kind: DeviceKind,
        wired_attached: bool,
        ep_addr: u8,
        mps: u16,
        toggle_data1: bool,
        arm_ms: u64,
        pad_prev: PadState,
    }

    impl Pipe {
        const fn empty() -> Self {
            Self {
                used: false,
                dir_in: true,
                pending: false,
                device_idx: 0,
                kind: DeviceKind::None,
                wired_attached: false,
                ep_addr: 0,
                mps: 8,
                toggle_data1: false,
                arm_ms: 0,
                pad_prev: PadState::new(),
            }
        }
    }

    struct DeviceSlot {
        used: bool,
        port: u8,
        address: u8,
        low_speed: bool,
        mps0: u16,
        kind: DeviceKind,
        keyboard: KeyboardDecoder,
    }

    impl DeviceSlot {
        const fn empty() -> Self {
            Self {
                used: false,
                port: 0,
                address: 0,
                low_speed: false,
                mps0: 8,
                kind: DeviceKind::None,
                keyboard: KeyboardDecoder::new(),
            }
        }
    }

    pub struct UsbController {
        index: usize,
        regs: usize,
        ready: bool,
        ndp: u8,
        next_addr: u8,
        last_scan_ms: u64,
        arena_ptr: *mut DmaArena,
        devices: [DeviceSlot; MAX_DEVICES],
        pipes: [Pipe; MAX_PIPES],
    }

    impl UsbController {
        fn new(index: usize, regs: usize) -> Self {
            Self {
                index,
                regs,
                ready: false,
                ndp: 0,
                next_addr: 1,
                last_scan_ms: 0,
                arena_ptr: DMA_ARENAS[index].0.get(),
                devices: core::array::from_fn(|_| DeviceSlot::empty()),
                pipes: [Pipe::empty(); MAX_PIPES],
            }
        }

        unsafe fn csr_read(&self, off: usize) -> u32 {
            let raw = ptr::read_volatile((self.regs + off) as *const u32);
            core::arch::asm!("eieio", options(nostack));
            u32::from_le(raw)
        }

        unsafe fn csr_write(&self, off: usize, value: u32) {
            ptr::write_volatile((self.regs + off) as *mut u32, value.to_le());
            core::arch::asm!("sync", options(nostack));
        }

        fn delay_ms(&self, ms: u64) {
            timebase::delay_ms(ms);
        }

        fn port_status(&self, port: u8) -> u32 {
            unsafe { self.csr_read(port_status_reg(port)) }
        }

        fn init(&mut self) {
            // Disable all OHCI interrupts: our model is strictly polled.
            unsafe {
                self.csr_write(REG_INTDISABLE, 0x8000_007F);
                self.csr_write(REG_CONTROL, CTRL_HCFS_RESET);
                self.csr_write(REG_INTSTATUS, 0x8000_007F);
            }
            self.delay_ms(2);

            let rev = unsafe { self.csr_read(REG_REVISION) } & 0xFF;
            let mut ctrl = unsafe { self.csr_read(REG_CONTROL) };
            ctrl = (ctrl & !CTRL_HCFS_MASK) | CTRL_HCFS_RESET;
            unsafe { self.csr_write(REG_CONTROL, ctrl) };
            self.delay_ms(2);

            unsafe { self.csr_write(REG_CMDSTATUS, CMD_HCR) };
            let mut hcr_budget: u32 = 2_000_000;
            while unsafe { self.csr_read(REG_CMDSTATUS) } & CMD_HCR != 0 {
                hcr_budget = hcr_budget.saturating_sub(1);
                if hcr_budget == 0 {
                    break;
                }
            }
            let hcr_cleared = unsafe { self.csr_read(REG_CMDSTATUS) } & CMD_HCR == 0;
            let desc_a = unsafe { self.csr_read(REG_RHDESCRA) };
            let ndp = (desc_a & 0xFF) as u8;

            // Real OHCI 1.x reports revision 0x10 and self-clears HCR; emulator stubs do not.
            if rev == 0xFF || !hcr_cleared || ndp == 0 || ndp > MAX_PORTS {
                self.ready = false;
                return;
            }

            let fi = {
                let raw = unsafe { self.csr_read(REG_FMINTERVAL) } & 0x3FFF;
                if raw == 0 { 0x2EDF } else { raw }
            };
            let fsmps = ((fi - 210) * 6 / 7).max(1);

            unsafe {
                // Zero HCCA and link interrupt table buckets to our static pipe ED chain.
                ptr::write_bytes(ptr::addr_of_mut!((*self.arena_ptr).hcca.0).cast::<u8>(), 0, 256);
                let pipe0_phys = ptr::addr_of!((*self.arena_ptr).pipe_eds[0]) as usize as u32;
                let hcca_words = ptr::addr_of_mut!((*self.arena_ptr).hcca.0).cast::<u32>();
                for i in 0..32 {
                    ptr::write_volatile(hcca_words.add(i), pipe0_phys.to_le());
                }

                let sentinel = ptr::addr_of!((*self.arena_ptr).sentinel_td) as usize as u32;
                (*self.arena_ptr).sentinel_td.set(0, TD_CC_NOT_ACCESSED);
                (*self.arena_ptr).sentinel_td.set(1, 0);
                (*self.arena_ptr).sentinel_td.set(2, 0);
                (*self.arena_ptr).sentinel_td.set(3, 0);

                // Build fixed chain of interrupt EDs, all initially SKIP'd.
                for i in 0..MAX_PIPES {
                    let next = if i + 1 < MAX_PIPES {
                        ptr::addr_of!((*self.arena_ptr).pipe_eds[i + 1]) as usize as u32
                    } else {
                        0
                    };
                    let ed = &mut (*self.arena_ptr).pipe_eds[i];
                    ed.set(0, ED_SKIP | (ED_DIR_IN << 11) | (8 << 16));
                    ed.set(1, sentinel);
                    ed.set(2, sentinel);
                    ed.set(3, next);
                }

                // Control ED permanently linked into control list head.
                let control_ed_phys = ptr::addr_of!((*self.arena_ptr).control_ed) as usize as u32;
                {
                    let ced = &mut (*self.arena_ptr).control_ed;
                    ced.set(0, 8 << 16); // FA=0, EN=0, DIR=FROMTD
                    ced.set(1, sentinel);
                    ced.set(2, sentinel);
                    ced.set(3, 0);
                }

                self.csr_write(REG_HCCA, ptr::addr_of!((*self.arena_ptr).hcca) as usize as u32);
                self.csr_write(REG_CONTROLHEADED, control_ed_phys);
                self.csr_write(REG_CONTROLCURRENTED, 0);
                self.csr_write(REG_BULKHEADED, 0);
                self.csr_write(REG_BULKCURRENTED, 0);
                self.csr_write(REG_PERCURRENTED, 0);

                // Periodic start before leaving reset (OHCI 4.4.2).
                let cur_fm = self.csr_read(REG_FMINTERVAL);
                let fit = (cur_fm & (1 << 31)) ^ (1 << 31);
                self.csr_write(REG_FMINTERVAL, fit | ((fsmps & 0x7FFF) << 16) | (fi & 0x3FFF));
                self.csr_write(REG_PERIODICSTART, fi * 9 / 10);

                self.csr_write(
                    REG_CONTROL,
                    CTRL_CBSR_41 | CTRL_PLE | CTRL_CLE | CTRL_BLE | CTRL_HCFS_OPERATIONAL,
                );
            }
            self.delay_ms(10);

            // Power root hub ports.
            if desc_a & (1 << 9) == 0 && desc_a & (1 << 8) != 0 {
                // Individual power switching: set PPS per port.
                for p in 1..=ndp {
                    unsafe { self.csr_write(port_status_reg(p), PORT_PPS) };
                }
            } else {
                unsafe { self.csr_write(REG_RHSTATUS, RH_STATUS_LPSC) };
            }
            let potpgt_ms = (((desc_a >> 24) & 0xFF) * 2).clamp(20, 100) as u64;
            self.delay_ms(potpgt_ms);

            // Set every HCCA interrupt bucket to point to pipe_eds[0] chain and flush HCCA.
            unsafe {
                for i in 0..32 {
                    let hcca_words = ptr::addr_of_mut!((*self.arena_ptr).hcca.0).cast::<u32>();
                    let pipe0_phys = ptr::addr_of!((*self.arena_ptr).pipe_eds[0]) as usize as u32;
                    ptr::write_volatile(hcca_words.add(i), pipe0_phys.to_le());
                }
            }
            let hcca_ptr = unsafe { ptr::addr_of!((*self.arena_ptr).hcca.0) as *const u8 };
            flush_line(hcca_ptr);
            flush_line(unsafe { hcca_ptr.add(128) });

            self.ndp = ndp;
            self.ready = true;
            self.rescan_ports(0, true);
        }

        fn allocate_control_td(&self, slot: usize) -> *mut TdLine {
            unsafe { ptr::addr_of_mut!((*self.arena_ptr).control_tds[slot]) }
        }

        fn control_xfer(
            &mut self,
            dev_addr: u8,
            mps: u16,
            low_speed: bool,
            setup: &SetupPacket,
            buf: &mut [u8],
        ) -> Result<usize, u32> {
            if !self.ready {
                return Err(99);
            }
            let data_len = buf.len().min(512);
            let is_in = setup.bytes[0] & 0x80 != 0;
            if !is_in && data_len > 0 {
                // Copy OUT payload from `buf` into DMA data buffer.
                unsafe {
                    ptr::copy_nonoverlapping(
                        buf.as_ptr(),
                        ptr::addr_of_mut!((*self.arena_ptr).data_buf.0).cast::<u8>(),
                        data_len,
                    );
                }
            }

            let setup_ptr = unsafe { ptr::addr_of_mut!((*self.arena_ptr).setup_buf.0).cast::<u8>() };
            unsafe { ptr::copy_nonoverlapping(setup.bytes.as_ptr(), setup_ptr, 8) };
            flush_line(setup_ptr.cast::<u8>());
            let data_ptr = unsafe { ptr::addr_of_mut!((*self.arena_ptr).data_buf.0) as *mut u8 };
            flush_bytes(data_ptr.cast::<u8>(), data_len.max(1));

            let sentinel = unsafe { ptr::addr_of!((*self.arena_ptr).sentinel_td) } as usize as u32;

            // Determine stage TD indices: slot 0 = setup, slot 1 = data (if any), slot 2 = status.
            let (td0_phys, td1_phys, td2_phys, setup_phys) = unsafe {
                (
                    ptr::addr_of!((*self.arena_ptr).control_tds[0]) as usize as u32,
                    ptr::addr_of!((*self.arena_ptr).control_tds[1]) as usize as u32,
                    ptr::addr_of!((*self.arena_ptr).control_tds[2]) as usize as u32,
                    ptr::addr_of!((*self.arena_ptr).setup_buf) as usize as u32,
                )
            };

            let setup_td = unsafe { &mut *self.allocate_control_td(0) };
            setup_td.set(0, TD_CC_NOT_ACCESSED | TD_NOINT | TD_DT_DATA0 | TD_PID_SETUP);
            setup_td.set(1, setup_phys);
            setup_td.set(
                2,
                if data_len > 0 { td1_phys } else { td2_phys },
            );
            setup_td.set(3, setup_phys + 7);

            if data_len > 0 {
                let tdd = unsafe { &mut *self.allocate_control_td(1) };
                let pid = if is_in { TD_PID_IN } else { TD_PID_OUT };
                let shortok = if is_in { TD_SHORTOK } else { 0 };
                tdd.set(0, TD_CC_NOT_ACCESSED | TD_NOINT | TD_DT_DATA1 | pid | shortok);
                tdd.set(1, data_ptr as u32);
                tdd.set(2, td2_phys);
                tdd.set(3, data_ptr as u32 + data_len as u32 - 1);
            }

            let st_td = unsafe { &mut *self.allocate_control_td(2) };
            let st_pid = if is_in { TD_PID_OUT } else { TD_PID_IN };
            st_td.set(0, TD_CC_NOT_ACCESSED | TD_NOINT | TD_DT_DATA1 | st_pid);
            st_td.set(1, 0);
            st_td.set(2, sentinel);
            st_td.set(3, 0);

            let ed_control_base = (usize::from(dev_addr & 0x7F) as u32)
                | (ED_DIR_FROMTD << 11)
                | (u32::from(mps.clamp(8, 64)) << 16)
                | if low_speed { ED_LOW_SPEED } else { 0 };

            unsafe {
                let ced = &mut (*self.arena_ptr).control_ed;
                // Skip while programming descriptors, then enqueue from head.
                ced.set(0, ed_control_base | ED_SKIP);
                flush_line(ptr::addr_of!(*ced).cast::<u8>());
                ced.set(1, sentinel);
                ced.set(2, sentinel);
                ced.set(3, 0);
                flush_line(ptr::addr_of!(*ced).cast::<u8>());

                for s in 0..3 {
                    let p = self.allocate_control_td(s) as *const u8;
                    flush_line(p);
                }

                // Enqueue and clear SKIP last.
                ced.set(2, td0_phys);
                ced.set(1, sentinel);
                flush_line(ptr::addr_of!(*ced).cast::<u8>());
                ced.set(0, ed_control_base);
                flush_line(ptr::addr_of!(*ced).cast::<u8>());
                self.csr_write(REG_CMDSTATUS, CMD_CLF);
            }

            // Poll status TD for completion with timebase + hard iteration bound.
            let mut poll_budget: u64 = 25_000_000;
            loop {
                poll_budget = poll_budget.saturating_sub(1);
                let st_ptr = self.allocate_control_td(2) as *const u8;
                inval_line(st_ptr);
                let st_ctrl = unsafe { &*st_ptr.cast::<TdLine>() }.get(0);
                if (st_ctrl >> 28) & 0xF != 0xF {
                    let mut result: Result<usize, u32> = Ok(data_len);
                    for s in 0..3 {
                        if s == 1 && data_len == 0 {
                            continue;
                        }
                        let tdp = self.allocate_control_td(s) as *const u8;
                        inval_line(tdp);
                        let td = unsafe { &*tdp.cast::<TdLine>() };
                        let cc = (td.get(0) >> 28) & 0xF;
                        if cc != 0 {
                            result = Err(cc);
                            break;
                        }
                    }
                    // Leave ED in idle state.
                    unsafe {
                        let ced = &mut (*self.arena_ptr).control_ed;
                        ced.set(2, sentinel);
                        flush_line(ptr::addr_of!(*ced).cast::<u8>());
                    }
                    return match result {
                        Ok(_) => {
                            if is_in && data_len > 0 {
                                inval_line(data_ptr.cast::<u8>());
                                for l in 1..((data_len + 127) / 128).max(1) {
                                    inval_line(unsafe { data_ptr.add(l * 128) });
                                }
                                let cbp = unsafe { (*self.allocate_control_td(1)).get(1) };
                                let start = data_ptr as u32;
                                let got = if cbp >= start && cbp <= start + data_len as u32 {
                                    (cbp - start) as usize
                                } else {
                                    data_len
                                };
                                // Copy DMA result into caller buffer before any further DMA reuses it.
                                unsafe { ptr::copy_nonoverlapping(data_ptr.cast::<u8>(), buf.as_mut_ptr(), got.min(buf.len())) };
                                Ok(got.min(buf.len()))
                            } else {
                                Ok(data_len)
                            }
                        }
                        Err(cc) => Err(cc),
                    };
                }
                if poll_budget == 0 {
                    // Timed out: unlink and reset queue.
                    unsafe {
                        let ced = &mut (*self.arena_ptr).control_ed;
                        ced.set(0, ed_control_base | ED_SKIP);
                        flush_line(ptr::addr_of!(*ced).cast::<u8>());
                        ced.set(2, sentinel);
                        flush_line(ptr::addr_of!(*ced).cast::<u8>());
                    }
                    return Err(0x55);
                }
            }
        }

        fn control_out_no_data(&mut self, addr: u8, mps: u16, ls: bool, setup: &SetupPacket) -> bool {
            let mut scratch = [0u8; 1];
            self.control_xfer(addr, mps, ls, setup, &mut scratch).is_ok()
        }

        fn reset_port(&mut self, port: u8) -> bool {
            // Clear change bits first.
            unsafe { self.csr_write(port_status_reg(port), PORT_CHANGE_BITS) };
            // Set port reset.
            unsafe { self.csr_write(port_status_reg(port), PORT_PRS) };
            let mut prs_budget: u32 = 8_000_000;
            loop {
                let st = self.port_status(port);
                if st & PORT_PRS == 0 {
                    break;
                }
                prs_budget = prs_budget.saturating_sub(1);
                if prs_budget == 0 {
                    return false;
                }
            }
            unsafe {
                self.csr_write(port_status_reg(port), PORT_PRSC | PORT_CSC);
                self.csr_write(port_status_reg(port), PORT_PESC);
            }
            self.delay_ms(10);
            let st = self.port_status(port);
            if st & PORT_CCS != 0 && st & PORT_PES == 0 {
                unsafe { self.csr_write(port_status_reg(port), PORT_PES) };
            }
            let st = self.port_status(port);
            st & PORT_CCS != 0
        }

        fn alloc_pipe(&mut self) -> Option<usize> {
            self.pipes.iter().position(|p| !p.used)
        }

        fn setup_interrupt_pipe(
            &mut self,
            dev_idx: usize,
            address: u8,
            low_speed: bool,
            ep: EndpointInfo,
            dir_in: bool,
            kind: DeviceKind,
            ) -> bool {
            if ep.max_packet == 0 || ep.max_packet > 128 {
                return false;
            }
            let Some(idx) = self.alloc_pipe() else { return false; };
            self.pipes[idx] = Pipe {
                used: true,
                dir_in,
                pending: false,
                device_idx: dev_idx,
                kind,
                wired_attached: kind != DeviceKind::Keyboard && kind != DeviceKind::Mouse,
                ep_addr: ep.address,
                mps: ep.max_packet,
                toggle_data1: false,
                arm_ms: 0,
                pad_prev: PadState::new(),
            };
            // Configure ED registers (leave SKIP set until first arm).
            let sentinel = unsafe { ptr::addr_of!((*self.arena_ptr).sentinel_td) } as usize as u32;
            let dir_bits = (if dir_in { ED_DIR_IN } else { ED_DIR_OUT }) << 11;
            let ls = if low_speed { ED_LOW_SPEED } else { 0 };
            unsafe {
                let ed = &mut (*self.arena_ptr).pipe_eds[idx];
                let next_ed = ed.get(3);
                ed.set(
                    0,
                    u32::from(address & 0x7F)
                        | (u32::from(ep.number()) << 7)
                        | dir_bits
                        | ls
                        | (u32::from(ep.max_packet) << 16)
                        | ED_SKIP,
                );
                ed.set(1, sentinel);
                ed.set(2, sentinel);
                ed.set(3, next_ed);
                flush_line(ptr::addr_of!(*ed).cast::<u8>());
            }
            true
        }

        fn attach_device(&mut self, port: u8, low_speed: bool) -> bool {
            let mut dev_buf = [0u8; 64];
            // Initial read of 8 bytes to learn EP0 max packet.
            let s8 = SetupPacket::get_descriptor(DESC_DEVICE, 0, 8);
            if self.control_xfer(0, 8, low_speed, &s8, &mut dev_buf[..8]).is_err() {
                return false;
            }
            let mps0 = u16::from(dev_buf[7]).max(8).min(64);
            // Assign address.
            let addr = self.next_addr.max(1);
            self.next_addr = (self.next_addr % 120) + 1;
            let saddr = SetupPacket::set_address(addr);
            if self.control_xfer(0, mps0, low_speed, &saddr, &mut []).is_err() {
                return false;
            }
            self.delay_ms(10);

            let sfull = SetupPacket::get_descriptor(DESC_DEVICE, 0, 18);
            if self.control_xfer(0, mps0, low_speed, &sfull, &mut dev_buf[..18]).is_err() {
                return false;
            }
            let Some(desc): Option<_> = parse_device_descriptor(&dev_buf[..18]) else {
                return false;
            };

            // Read config header (9 bytes) to learn total length.
            let shead = SetupPacket::get_descriptor(DESC_CONFIG, 0, 9);
            let mut cfg_buf = [0u8; 512];
            if self.control_xfer(0, mps0, low_speed, &shead, &mut cfg_buf[..9]).is_err() {
                return false;
            }
            let total = u16::from_le_bytes([cfg_buf[2], cfg_buf[3]]).min(512);
            let sall = SetupPacket::get_descriptor(DESC_CONFIG, 0, total);
            let read_len = self.control_xfer(0, mps0, low_speed, &sall, &mut cfg_buf[..usize::from(total)]);
            let cfg_bytes = match read_len {
                Ok(n) if n >= 9 => &cfg_buf[..n],
                _ => return false,
            };
            let Some(cfg) = parse_config_descriptor(cfg_bytes) else {
                return false;
            };
            if !self.control_out_no_data(0, mps0, low_speed, &SetupPacket::set_configuration(cfg.config_value)) {
                return false;
            }
            self.delay_ms(10);

            let Some(dev_idx) = self.devices.iter().position(|d| !d.used) else {
                return false;
            };

            if is_wireless_receiver(desc.vid, desc.pid) {
                self.devices[dev_idx] = DeviceSlot {
                    used: true,
                    port,
                    address: addr,
                    low_speed,
                    mps0,
                    kind: DeviceKind::WirelessReceiver,
                    keyboard: KeyboardDecoder::new(),
                    };
                // Wireless receiver exposes per-slot interfaces/endpoints.
                let mut found_any = false;
                let mut slot = 0u8;
                for iface in &cfg.interfaces {
                    if iface.alternate != 0 {
                        continue;
                    }
                    let Some(in_ep) = iface.interrupt_in() else { continue; };
                    if slot >= 4 {
                        break;
                    }
                    let out_ep = iface.interrupt_out();
                    if self.setup_interrupt_pipe(dev_idx, addr, low_speed, in_ep, true, DeviceKind::WirelessReceiver) {
                        found_any = true;
                    }
                    if let Some(out) = out_ep {
                        self.setup_interrupt_pipe(dev_idx, addr, low_speed, out, false, DeviceKind::WirelessReceiver);
                    }
                    slot += 1;
                }
                if !found_any {
                    self.devices[dev_idx] = DeviceSlot::empty();
                    return false;
                }
                return true;
            }

            if is_wired_pad(desc.vid, desc.pid, &cfg.interfaces) {
                if let Some(iface) = cfg.interfaces.iter().find(|i| i.subclass == 0x5D || i.class == 0xFF) {
                    if let Some(ep) = iface.interrupt_in() {
                        if self.setup_interrupt_pipe(dev_idx, addr, low_speed, ep, true, DeviceKind::WiredPad) {
                            self.devices[dev_idx] = DeviceSlot {
                                used: true,
                                port,
                                address: addr,
                                low_speed,
                                mps0,
                                kind: DeviceKind::WiredPad,
                                keyboard: KeyboardDecoder::new(),
                                            };
                            return true;
                        }
                    }
                }
            }

            // HID interfaces (boot keyboard, boot mouse, or fallback class HID).
            let mut bound = false;
            for iface in cfg.interfaces.iter().filter(|i| i.class == HID_CLASS) {
                if let Some(ep) = iface.interrupt_in() {
                    let is_kb = iface.is_boot_keyboard();
                    let is_mouse = iface.is_boot_mouse();
                    if !is_kb && !is_mouse {
                        continue;
                    }
                    let kind = if is_kb { DeviceKind::Keyboard } else { DeviceKind::Mouse };
                    let slot_idx = if bound {
                        // Additional HID interfaces (e.g. keyboard + mouse combo): store under new slot.
                        self.devices.iter().position(|d| !d.used)
                    } else {
                        Some(dev_idx)
                    };
                    let Some(sidx) = slot_idx else { continue; };
                    if self.setup_interrupt_pipe(sidx, addr, low_speed, ep, true, kind) {
                        self.devices[sidx] = DeviceSlot {
                            used: true,
                            port,
                            address: addr,
                            low_speed,
                            mps0,
                            kind,
                            keyboard: KeyboardDecoder::new(),
                                    };
                        // Best-effort boot protocol and idle=0 so keyboards emit changes promptly.
                        let _ = self.control_out_no_data(addr, mps0, low_speed, &SetupPacket::hid_set_boot_protocol(iface.number));
                        let _ = self.control_out_no_data(addr, mps0, low_speed, &SetupPacket::hid_set_idle(iface.number));
                        bound = true;
                    }
                }
            }
            bound
        }

        fn detach_device(&mut self, idx: usize) {
            if !self.devices[idx].used {
                return;
            }
            let port = self.devices[idx].port;
            self.devices[idx] = DeviceSlot::empty();
            let mut released_pipe = false;
            unsafe {
                for (pidx, pipe) in self.pipes.iter_mut().enumerate() {
                    if pipe.used && pipe.device_idx == idx {
                        let ed = &mut (*self.arena_ptr).pipe_eds[pidx];
                        ed.set(0, ed.get(0) | ED_SKIP);
                        let sentinel = ptr::addr_of!((*self.arena_ptr).sentinel_td) as usize as u32;
                        ed.set(2, sentinel);
                        flush_line(ptr::addr_of!(*ed).cast::<u8>());
                        *pipe = Pipe::empty();
                        released_pipe = true;
                    }
                }
            }
            if released_pipe {
                self.last_scan_ms = 0;
            }
            // Re-enable root port for future plug events.
            unsafe { self.csr_write(port_status_reg(port), PORT_CSC) };
        }

        fn port_has_live_device(&self, port: u8) -> bool {
            self.devices.iter().any(|d| d.used && d.port == port)
        }

        fn rescan_ports(&mut self, now_ms: u64, force: bool) {
            if !self.ready {
                return;
            }
            if !force && now_ms.saturating_sub(self.last_scan_ms) < 500 {
                return;
            }
            self.last_scan_ms = now_ms;
            let ndp = self.ndp.min(MAX_PORTS);
            for port in 1..=ndp {
                let st = self.port_status(port);
                if st & PORT_CSC != 0 {
                    unsafe { self.csr_write(port_status_reg(port), PORT_CSC) };
                }
                if st & PORT_CCS == 0 {
                    // No device attached on this root port: clean up stale devices.
                    for i in 0..self.devices.len() {
                        if self.devices[i].used && self.devices[i].port == port {
                            self.detach_device(i);
                        }
                    }
                    continue;
                }
                if self.port_has_live_device(port) {
                    continue;
                }
                let ls = st & PORT_LSDA != 0;
                if self.reset_port(port) {
                    let after = self.port_status(port);
                    let ls_now = after & PORT_LSDA != 0 || ls;
                    let _ = self.attach_device(port, ls_now);
                }
            }
        }

        fn service_interrupt_pipe(&mut self, idx: usize, now_ms: u64, out: &mut UsbPoll, pads: &mut Vec<PadState>) {
            if !self.pipes[idx].used {
                return;
            }
            let dev_idx = self.pipes[idx].device_idx;
            if dev_idx >= MAX_DEVICES || !self.devices[dev_idx].used {
                return;
            }
            let address = self.devices[dev_idx].address;

            let (ep_addr, mps, pending, kind, dir_in, arm_ms) = {
                let p = &self.pipes[idx];
                (p.ep_addr, p.mps, p.pending, p.kind, p.dir_in, p.arm_ms)
            };

            if pending {
                let ed_ptr = unsafe { ptr::addr_of!((*self.arena_ptr).pipe_eds[idx]) as *const u8 };
                let td_ptr = unsafe { ptr::addr_of!((*self.arena_ptr).pipe_tds[idx]) as *const u8 };
                inval_line(ed_ptr);
                inval_line(td_ptr);
                let ed_head = unsafe { &*ed_ptr.cast::<EdLine>() }.get(2);
                let td_ctrl = unsafe { &*td_ptr.cast::<TdLine>() }.get(0);
                let sentinel = unsafe { ptr::addr_of!((*self.arena_ptr).sentinel_td) as usize as u32 };
                let done = (td_ctrl >> 28) != 0xF || (ed_head & !3) == sentinel;

                if done {
                    let cc = (td_ctrl >> 28) & 0xF;
                    let cbp = unsafe { &*td_ptr.cast::<TdLine>() }.get(1);
                    let buf_base = unsafe { ptr::addr_of!((*self.arena_ptr).pipe_bufs[idx]) as usize as u32 };
                    let max_len = usize::from(mps.min(128));
                    let mut len = if cbp >= buf_base && cbp <= buf_base + max_len as u32 {
                        (cbp - buf_base) as usize
                    } else {
                        max_len
                    };
                    len = len.min(128);
                    let mut packet = [0u8; 128];
                    if cc == 0 {
                        let buf_ptr = unsafe { ptr::addr_of!((*self.arena_ptr).pipe_bufs[idx]) as *const u8 };
                        inval_line(buf_ptr);
                        unsafe { ptr::copy_nonoverlapping(buf_ptr, packet.as_mut_ptr(), len) };
                    }

                    // Reset ED head back to tail and clear Halt before re-arming.
                    unsafe {
                        let ed = &mut (*self.arena_ptr).pipe_eds[idx];
                        ed.set(2, sentinel);
                        ed.set(0, ed.get(0) & !0x1); // clear Halt if set
                        flush_line(ptr::addr_of!(*ed).cast::<u8>());
                    }
                    self.pipes[idx].pending = false;

                    if cc == 0 {
                        match kind {
                            DeviceKind::Keyboard if dir_in => {
                                for key in self.devices[dev_idx].keyboard.feed(&packet[..len]) {
                                    if out.keys.len() < MAX_POLL_KEYS {
                                        out.keys.push(key);
                                    }
                                }
                            }
                            DeviceKind::Mouse if dir_in => {
                                if let Some(m) = parse_mouse_report(&packet[..len]) {
                                    out.dx = out.dx.saturating_add(m.dx);
                                    out.dy = out.dy.saturating_add(m.dy);
                                    out.wheel = out.wheel.saturating_add(m.wheel);
                                    out.left |= m.left;
                                    out.right |= m.right;
                                    out.middle |= m.middle;
                                    out.mouse_present = true;
                                }
                            }
                            DeviceKind::WiredPad if dir_in => {
                                if let Some(PadPacket::State(p)) = decode_pad_report(&packet[..len], false) {
                                    out.keys.extend(map_pad_to_keys(&self.pipes[idx].pad_prev, &p));
                                    pads.push(p);
                                    self.pipes[idx].pad_prev = p;
                                }
                            }
                            DeviceKind::WirelessReceiver if dir_in => {
                                // Track per-slot last pad state inside pipe's pad_prev for key edges.
                                match decode_pad_report(&packet[..len], true) {
                                    Some(PadPacket::State(p)) => {
                                        self.pipes[idx].wired_attached = true;
                                        out.keys.extend(map_pad_to_keys(&self.pipes[idx].pad_prev, &p));
                                        pads.push(p);
                                        self.pipes[idx].pad_prev = p;
                                    }
                                    Some(PadPacket::Disconnected) => {
                                        self.pipes[idx].wired_attached = false;
                                    }
                                    None => {}
                                }
                            }
                            _ => {}
                        }
                    } else if cc == 5 {
                        // Device not responding: drop and rescan soon.
                        self.detach_device(dev_idx);
                        return;
                    } else if cc != 9 {
                        // Data underrun (9) is benign on short HID reads; clear halt on other errors.
                        if is_stall(cc) {
                            // STALL: best-effort CLEAR_FEATURE on endpoint + reset data toggle.
                            let halt = SetupPacket::new(0x02, crate::arch::xenon::usb_desc::REQ_CLEAR_FEATURE, 0, u16::from(ep_addr), 0);
                            let _ = self.control_out_no_data(address, self.devices[dev_idx].mps0, self.devices[dev_idx].low_speed, &halt);
                            self.pipes[idx].toggle_data1 = false;
                        }
                        unsafe {
                            let ed = &mut (*self.arena_ptr).pipe_eds[idx];
                            ed.set(2, sentinel);
                            flush_line(ptr::addr_of!(*ed).cast::<u8>());
                        }
                    }
                } else if now_ms.saturating_sub(arm_ms) > 2000 {
                    // Stuck TD watchdog: disable ED until next port scan.
                    unsafe {
                        let ed = &mut (*self.arena_ptr).pipe_eds[idx];
                        ed.set(0, ed.get(0) | ED_SKIP);
                        ed.set(2, sentinel);
                        flush_line(ptr::addr_of!(*ed).cast::<u8>());
                    }
                    self.pipes[idx].pending = false;
                    self.pipes[idx].used = false;
                    return;
                }
            }

            if self.pipes[idx].pending || !self.pipes[idx].used {
                return;
            }
            // Re-check device still connected on its root port.
            let port = self.devices[dev_idx].port;
            if self.port_status(port) & PORT_CCS == 0 {
                self.detach_device(dev_idx);
                return;
            }

            // Prepare next TD.
            let buf_ptr = unsafe { ptr::addr_of!((*self.arena_ptr).pipe_bufs[idx]) as *mut u8 };
            if !dir_in {
                // Wireless poll packet (12 bytes, byte 3 = 0x40).
                unsafe { ptr::write_bytes(buf_ptr, 0, 128) };
                unsafe { *buf_ptr.add(3) = 0x40 };
                flush_line(buf_ptr.cast::<u8>());
            }
            let toggle = if self.pipes[idx].toggle_data1 { TD_DT_DATA1 } else { TD_DT_DATA0 };
            let td_ctrl = TD_CC_NOT_ACCESSED | TD_NOINT | toggle
                | (if dir_in { TD_PID_IN | TD_SHORTOK } else { TD_PID_OUT });
            let len = usize::from(mps.min(128));
            unsafe {
                let td = &mut (*self.arena_ptr).pipe_tds[idx];
                td.set(0, td_ctrl);
                td.set(1, buf_ptr as u32);
                td.set(2, ptr::addr_of!((*self.arena_ptr).sentinel_td) as usize as u32);
                td.set(3, if dir_in { buf_ptr as u32 + len as u32 - 1 } else { 0 });
                flush_line(ptr::addr_of!(*td).cast::<u8>());

                let ed = &mut (*self.arena_ptr).pipe_eds[idx];
                ed.set(2, ptr::addr_of!((*self.arena_ptr).pipe_tds[idx]) as usize as u32);
                flush_line(ptr::addr_of!(*ed).cast::<u8>());
            }
            self.pipes[idx].toggle_data1 = !self.pipes[idx].toggle_data1;
            self.pipes[idx].pending = true;
            self.pipes[idx].arm_ms = now_ms;
        }

        fn poll(&mut self, now_ms: u64, out: &mut UsbPoll, pads: &mut Vec<PadState>) {
            if !self.ready {
                return;
            }
            for i in 0..MAX_PIPES {
                self.service_interrupt_pipe(i, now_ms, out, pads);
            }
            self.rescan_ports(now_ms, false);
        }

        pub fn summary(&self, out: &mut UsbStatusSummary) {
            out.controllers_present += 1;
            if self.ready {
                out.controllers_ok += 1;
                out.root_ports += usize::from(self.ndp);
                out.usb_ports += usize::from(self.ndp);
            }
            for d in self.devices.iter().filter(|d| d.used) {
                out.usb_connected += 1;
                out.devices += 1;
                match d.kind {
                    DeviceKind::Keyboard => out.keyboards += 1,
                    DeviceKind::Mouse => out.mice += 1,
                    DeviceKind::WiredPad => out.pads += 1,
                    DeviceKind::WirelessReceiver => {}
                    DeviceKind::None => {}
                }
            }
            if self.ready {
                out.details.push(alloc::format!(
                    "ohci{}: {} ports ready",
                    self.index,
                    self.ndp
                ));
            } else {
                out.details.push(alloc::format!(
                    "ohci{}: MMIO present (no DMA controller / stub)",
                    self.index
                ));
            }
        }
    }

    struct GlobalUsb(UnsafeCell<Option<Vec<UsbController>>>);
    unsafe impl Sync for GlobalUsb {}
    static USB: GlobalUsb = GlobalUsb(UnsafeCell::new(None));

    fn pci_cfg_read32(addr: usize) -> u32 {
        unsafe {
            let raw = ptr::read_volatile(addr as *const u32);
            core::arch::asm!("sync", options(nostack));
            u32::from_le(raw)
        }
    }

    fn pci_cfg_write32(addr: usize, value: u32) {
        unsafe {
            ptr::write_volatile(addr as *mut u32, value.to_le());
            core::arch::asm!("sync", options(nostack));
        }
    }

    fn pci_cfg_read16(addr: usize) -> u16 {
        unsafe {
            let raw = ptr::read_volatile(addr as *const u16);
            core::arch::asm!("sync", options(nostack));
            u16::from_le(raw)
        }
    }

    fn pci_cfg_write16(addr: usize, value: u16) {
        unsafe {
            ptr::write_volatile(addr as *mut u16, value.to_le());
            core::arch::asm!("sync", options(nostack));
        }
    }

    /// Finds each southbridge OHCI controller on PCI bus 1 (dev 4 fn 0 / dev 5 fn 0),
    /// assigns its BAR0 inside the secondary-bus MMIO window if firmware did not,
    /// and enables PCI memory space + bus mastering (disabling legacy INTx).
    fn discover_ohci_bars() -> Vec<usize> {
        let mut bars = Vec::new();
        for (idx, &cfg) in OHCI_PCI_CONFIG.iter().enumerate() {
            let id = pci_cfg_read32(cfg);
            let vendor = id & 0xFFFF;
            if vendor != 0x1414 {
                continue;
            }
            let mut bar0 = pci_cfg_read32(cfg + 0x10) & 0xFFFF_FFF0;
            if bar0 == 0 || bar0 < 0x0200_0000 {
                bar0 = OHCI_TARGETS[idx] as u32;
                for off in [0x14usize, 0x18, 0x1C, 0x20, 0x24, 0x30] {
                    pci_cfg_write32(cfg + off, 0);
                }
                pci_cfg_write32(cfg + 0x10, bar0);
            }
            let cmd = pci_cfg_read16(cfg + 0x04) | 0x0406; // memorySpace | busMaster | INTx disable
            pci_cfg_write16(cfg + 0x04, cmd);
            bars.push(bar0 as usize);
        }
        bars
    }

    pub fn init(_tb_hz: u64) -> UsbStatusSummary {
            let bars = discover_ohci_bars();
        let mut list = Vec::new();
        for (i, &base) in bars.iter().enumerate() {
            let mut hc = UsbController::new(i, base);
            hc.init();
            list.push(hc);
        }
        let mut summary = UsbStatusSummary::default();
        for hc in &list {
            hc.summary(&mut summary);
        }
        unsafe { *USB.0.get() = Some(list) };
        summary
    }


    pub fn poll(now_ms: u64) -> UsbPoll {
        let mut out = UsbPoll::default();
        let mut pads: Vec<PadState> = Vec::new();
        let controllers: &mut Vec<UsbController> = unsafe {
            match (*USB.0.get()).as_mut() {
                Some(v) => v,
                None => return out,
            }
        };
        // Merge mouse button ORs across controllers: accumulate per-controller local results.
        let mut merged_dx = 0i32;
        let mut merged_dy = 0i32;
        let mut merged_wheel = 0i32;
        let mut any_left = false;
        let mut any_right = false;
        let mut any_middle = false;
        let mut mouse_present = false;
        let mut kb_present = false;

        for hc in controllers.iter_mut() {
            let mut local = UsbPoll::default();
            hc.poll(now_ms, &mut local, &mut pads);
            merged_dx = merged_dx.saturating_add(local.dx);
            merged_dy = merged_dy.saturating_add(local.dy);
            merged_wheel = merged_wheel.saturating_add(local.wheel);
            any_left |= local.left;
            any_right |= local.right;
            any_middle |= local.middle;
            mouse_present |= local.mouse_present || hc.devices.iter().any(|d| d.used && d.kind == DeviceKind::Mouse);
            kb_present |= local.kb_present || hc.devices.iter().any(|d| d.used && d.kind == DeviceKind::Keyboard);
            out.keys.extend(local.keys);
        }
        // Aggregate controller buttons for cursor + click.
        for p in &pads {
            // Apply stick deltas scaled to ~16ms frame.
            let lx = crate::arch::xenon::usb_hid::stick_delta(p.lx);
            let ly = crate::arch::xenon::usb_hid::stick_delta(p.ly);
            merged_dx = merged_dx.saturating_add(lx);
            merged_dy = merged_dy.saturating_add(-ly);
            any_left |= p.a;
            any_right |= p.x;
        }
        out.dx = merged_dx.clamp(-64, 64);
        out.dy = merged_dy.clamp(-64, 64);
        out.wheel = merged_wheel.clamp(-16, 16);
        out.left = any_left;
        out.right = any_right;
        out.middle = any_middle;
        out.mouse_present = mouse_present;
        out.kb_present = kb_present;
        out
    }

    pub fn summary_now() -> UsbStatusSummary {
        let mut summary = UsbStatusSummary::default();
        if let Some(list) = unsafe { (*USB.0.get()).as_ref() } {
            for hc in list {
                hc.summary(&mut summary);
            }
        }
        summary
    }

}

#[cfg(target_arch = "powerpc64")]
pub use hw::{init, poll, summary_now, UsbPoll, UsbStatusSummary};
