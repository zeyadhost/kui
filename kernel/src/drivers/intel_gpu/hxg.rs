//! Pure GuC HXG and CTB protocol framing. No MMIO or kernel services: every
//! function operates on dword slices so host tests can drive them directly.

// HXG dword0 fields.
pub const ORIGIN: u32 = 1 << 31;
pub const ORIGIN_HOST: u32 = 0;
pub const ORIGIN_GUC: u32 = 1;
pub const TYPE: u32 = 0x7 << 28;
pub const TYPE_REQUEST: u32 = 0;
pub const TYPE_EVENT: u32 = 1;
pub const TYPE_FAST_REQUEST: u32 = 2;
pub const TYPE_NO_RESPONSE_BUSY: u32 = 3;
pub const TYPE_NO_RESPONSE_RETRY: u32 = 5;
pub const TYPE_RESPONSE_FAILURE: u32 = 6;
pub const TYPE_RESPONSE_SUCCESS: u32 = 7;
pub const AUX: u32 = 0x0fff_ffff;
pub const ACTION_MASK: u32 = 0xffff;
pub const FAILURE_HINT: u32 = 0xfff << 16;
pub const FAILURE_ERROR: u32 = 0xffff;
pub const RESPONSE_DATA0: u32 = 0x0fff_ffff;

// CTB message header fields.
pub const CTB_MSG_0_FENCE: u32 = 0xffff << 16;
pub const CTB_MSG_0_FORMAT: u32 = 0xf << 12;
pub const CTB_FORMAT_HXG: u32 = 0;
pub const CTB_MSG_0_NUM_DWORDS: u32 = 0xff;
pub const CTB_HDR_LEN: u32 = 1;
pub const CTB_MAX_DWORDS: u32 = 255;

// CT buffer geometry shared with the firmware.
pub const CTB_DESC_SIZE: usize = 2048;
// Byte offsets of the fields inside one descriptor, from the CTB ABI: the
// consumer owns head, the producer owns tail, both read status. H2G has the
// host producing and the GuC consuming; G2H is the reverse. Publishing to the
// wrong field either hides consumed space from the peer or corrupts its
// produce position - the offsets below are shared by the read and write
// paths so the two can never drift apart.
pub const CTB_DESC_HEAD: usize = 0;
pub const CTB_DESC_TAIL: usize = 4;
pub const CTB_DESC_STATUS: usize = 8;
pub const CTB_H2G_BUFFER_OFFSET: usize = CTB_DESC_SIZE * 2;
pub const CTB_G2H_BUFFER_OFFSET: usize = CTB_DESC_SIZE * 2;
pub const CTB_H2G_BUFFER_SIZE: usize = 16 * 1024;
pub const CTB_G2H_BUFFER_SIZE: usize = 128 * 1024;
pub const CTB_H2G_BUFFER_DWORDS: u32 = (CTB_H2G_BUFFER_SIZE / 4) as u32;
pub const CTB_G2H_BUFFER_DWORDS: u32 = (CTB_G2H_BUFFER_SIZE / 4) as u32;
pub const G2H_ROOM_BUFFER_DWORDS: u32 = CTB_G2H_BUFFER_DWORDS / 2;
pub const H2G_BYTES: usize = CTB_H2G_BUFFER_OFFSET + CTB_H2G_BUFFER_SIZE;
pub const G2H_BYTES: usize = CTB_G2H_BUFFER_OFFSET + CTB_G2H_BUFFER_SIZE;

pub const CTB_STATUS_NO_ERROR: u32 = 0;
pub const CTB_STATUS_OVERFLOW: u32 = 1;
pub const CTB_STATUS_UNDERFLOW: u32 = 1 << 1;
pub const CTB_STATUS_MISMATCH: u32 = 1 << 2;
pub const CTB_STATUS_DISABLED: u32 = 1 << 3;

// Action codes exercised by the bring-up.
pub const ACTION_HOST2GUC_SELF_CFG: u32 = 0x0508;
pub const ACTION_HOST2GUC_CONTROL_CTB: u32 = 0x4509;
pub const ACTION_SCHED_CONTEXT: u32 = 0x1000;
pub const ACTION_SCHED_CONTEXT_MODE_SET: u32 = 0x1001;
pub const ACTION_SCHED_CONTEXT_MODE_DONE: u32 = 0x1002;
pub const ACTION_CONTEXT_RESET: u32 = 0x1008;
pub const ACTION_ENGINE_FAILURE: u32 = 0x1009;
pub const ACTION_HOST2GUC_UPDATE_CONTEXT_POLICIES: u32 = 0x100b;
pub const ACTION_GET_HWCONFIG: u32 = 0x4100;
pub const ACTION_REGISTER_CONTEXT: u32 = 0x4502;
pub const ACTION_DEREGISTER_CONTEXT: u32 = 0x4503;

pub const CTB_CONTROL_DISABLE: u32 = 0;
pub const CTB_CONTROL_ENABLE: u32 = 1;

// Self-config KLV keys.
pub const KLV_H2G_CTB_ADDR: u16 = 0x0902;
pub const KLV_H2G_CTB_DESCRIPTOR_ADDR: u16 = 0x0903;
pub const KLV_H2G_CTB_SIZE: u16 = 0x0904;
pub const KLV_G2H_CTB_ADDR: u16 = 0x0905;
pub const KLV_G2H_CTB_DESCRIPTOR_ADDR: u16 = 0x0906;
pub const KLV_G2H_CTB_SIZE: u16 = 0x0907;

// Context registration flags and scheduler constants.
pub const CONTEXT_REGISTRATION_FLAG_KMD: u32 = 1;
pub const CONTEXT_REGISTRATION_FLAG_TYPE: u32 = 0x3 << 1;
pub const GUC_CONTEXT_DISABLE: u32 = 0;
pub const GUC_CONTEXT_ENABLE: u32 = 1;
pub const CLIENT_PRIORITY_KMD_HIGH: u32 = 0;
pub const CLIENT_PRIORITY_KMD_NORMAL: u32 = 2;

pub const POLICY_EXECUTION_QUANTUM: u16 = 0x2001;
pub const POLICY_PREEMPTION_TIMEOUT: u16 = 0x2002;
pub const POLICY_SCHEDULING_PRIORITY: u16 = 0x2003;
pub const POLICY_SLPM_GT_FREQUENCY: u16 = 0x2005;

/// Encode HXG dword0 for a host-originated message.
pub fn hxg_header(msg_type: u32, action: u32) -> u32 {
    (msg_type << 28) | (action & ACTION_MASK)
}

/// MMIO self-config request: 4 dwords as written to VF_SW_FLAG(0..3).
pub fn self_cfg(key: u16, len: u16, value: u64) -> [u32; 4] {
    [
        hxg_header(TYPE_REQUEST, ACTION_HOST2GUC_SELF_CFG),
        (u32::from(key) << 16) | u32::from(len),
        value as u32,
        (value >> 32) as u32,
    ]
}

pub fn self_cfg32(key: u16, value: u32) -> [u32; 4] {
    self_cfg(key, 1, u64::from(value))
}

pub fn self_cfg64(key: u16, value: u64) -> [u32; 4] {
    self_cfg(key, 2, value)
}

/// MMIO control-CTB request enabling or disabling the channels.
pub fn control_ctb(enable: bool) -> [u32; 4] {
    [
        hxg_header(TYPE_REQUEST, ACTION_HOST2GUC_CONTROL_CTB),
        if enable {
            CTB_CONTROL_ENABLE
        } else {
            CTB_CONTROL_DISABLE
        },
        0,
        0,
    ]
}

/// MMIO GET_HWCONFIG request; a zero address/size pair queries the table size.
pub fn get_hwconfig(ggtt_addr: u64, size: u32) -> [u32; 4] {
    [
        hxg_header(TYPE_REQUEST, ACTION_GET_HWCONFIG),
        ggtt_addr as u32,
        (ggtt_addr >> 32) as u32,
        size,
    ]
}

pub fn origin_of(dword0: u32) -> u32 {
    (dword0 & ORIGIN) >> 31
}

pub fn type_of(dword0: u32) -> u32 {
    (dword0 & TYPE) >> 28
}

pub fn response_data0(dword0: u32) -> u32 {
    dword0 & RESPONSE_DATA0
}

/// Decoded CTB descriptor (16 dwords, though only the first three are live).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Desc {
    pub head: u32,
    pub tail: u32,
    pub status: u32,
}

impl Desc {
    pub fn read_from(mem: &[u32]) -> Self {
        Self {
            head: mem[0],
            tail: mem[1],
            status: mem[2],
        }
    }

    pub fn write_head_to(&self, mem: &mut [u32]) {
        mem[0] = self.head;
    }

    pub fn write_tail_to(&self, mem: &mut [u32]) {
        mem[1] = self.tail;
    }
}

/// Host-to-GuC circular buffer writer state. Offsets are in dwords.
#[derive(Clone, Copy, Debug)]
pub struct H2g {
    pub tail: u32,
    pub size: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WriteError {
    /// Message plus header exceeds the buffer capacity.
    TooLong,
}

impl H2g {
    pub fn new() -> Self {
        Self {
            tail: 0,
            size: CTB_H2G_BUFFER_DWORDS,
        }
    }

    /// Encode one message (CTB header + HXG header + payload) into `out`.
    /// Returns total dwords written. Does not touch ring state.
    pub fn encode(&self, out: &mut [u32], action: &[u32], fence: u16, want_response: bool) -> u32 {
        let len = action.len() as u32;
        let hxg_type = if want_response {
            TYPE_REQUEST
        } else {
            TYPE_FAST_REQUEST
        };
        out[0] = (u32::from(fence) << 16) | (CTB_FORMAT_HXG << 12) | (len & CTB_MSG_0_NUM_DWORDS);
        out[1] = hxg_header(hxg_type, action[0]);
        for (i, &dword) in action[1..].iter().enumerate() {
            out[2 + i] = dword;
        }
        len + CTB_HDR_LEN
    }

    /// True when a message of `full_len` dwords fits without wrapping.
    pub fn fits(&self, full_len: u32) -> bool {
        self.tail + full_len <= self.size
    }

    /// Advance the tail past a written message, with wrap.
    pub fn advance(&mut self, full_len: u32) -> u32 {
        self.tail = (self.tail + full_len) % self.size;
        self.tail
    }

    /// Reset the tail for a wrap: caller zeroes the slack first.
    pub fn wrap_reset(&mut self) {
        self.tail = 0;
    }

    /// Append one message using full ring memory; the host-test reference
    /// path. On wrap the slack is zeroed, tail 0 is reported for publication,
    /// and the caller retries.
    pub fn write(
        &mut self,
        cmds: &mut [u32],
        action: &[u32],
        fence: u16,
        want_response: bool,
    ) -> Result<WriteOutcome, WriteError> {
        let len = action.len() as u32;
        let full_len = len + CTB_HDR_LEN;
        if full_len > CTB_MAX_DWORDS + CTB_HDR_LEN {
            return Err(WriteError::TooLong);
        }
        if !self.fits(full_len) {
            for slot in self.tail..self.size {
                cmds[slot as usize] = 0;
            }
            self.wrap_reset();
            return Ok(WriteOutcome::Wrapped { published_tail: 0 });
        }
        let mut window = [0u32; 260];
        let written = self.encode(&mut window, action, fence, want_response);
        for i in 0..written {
            cmds[(self.tail + i) as usize] = window[i as usize];
        }
        let published = self.advance(full_len);
        Ok(WriteOutcome::Written {
            published_tail: published,
        })
    }

    /// Circular space available given the consumer head from the descriptor.
    pub fn space(&self, head: u32) -> u32 {
        (head.wrapping_sub(self.tail).wrapping_sub(1)) % self.size
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WriteOutcome {
    Written { published_tail: u32 },
    Wrapped { published_tail: u32 },
}

/// GuC-to-host circular buffer reader state.
#[derive(Clone, Copy, Debug)]
pub struct G2h {
    pub head: u32,
    pub size: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Message {
    pub fence: u16,
    pub len_dwords: u32,
}

impl G2h {
    pub fn new() -> Self {
        Self {
            head: 0,
            size: CTB_G2H_BUFFER_DWORDS,
        }
    }

    /// Pop one message if the descriptor tail shows data. `out` receives the
    /// HXG dword0 and payload (without the CTB header). Returns the message
    /// metadata and the head to publish, or None when empty.
    pub fn read(
        &mut self,
        cmds: &[u32],
        desc_tail: u32,
        out: &mut [u32],
    ) -> Option<(Message, u32)> {
        if desc_tail >= self.size || self.head >= self.size || cmds.len() < self.size as usize {
            return None;
        }
        let mut avail = desc_tail.wrapping_sub(self.head) as i32;
        if avail == 0 {
            return None;
        }
        if avail < 0 {
            avail += self.size as i32;
        }
        let header = cmds[self.head as usize];
        let len = (header & CTB_MSG_0_NUM_DWORDS) + CTB_HDR_LEN;
        if header & CTB_MSG_0_FORMAT != 0 || len == CTB_HDR_LEN
            || len as i32 > avail || len as usize > out.len() + 1
        {
            return None;
        }
        let mut head = (self.head + 1) % self.size;
        let mut remaining = len - 1;
        let mut written = 0usize;
        while remaining > 0 {
            let contiguous = (self.size - head).min(remaining);
            for i in 0..contiguous {
                out[written] = cmds[(head + i) as usize];
                written += 1;
            }
            head = (head + contiguous) % self.size;
            remaining -= contiguous;
        }
        self.head = head;
        Some((
            Message {
                fence: (header >> 16) as u16,
                len_dwords: len - 1,
            },
            self.head,
        ))
    }
}

/// REGISTER_CONTEXT action payload for a simple KMD context. The layout
/// mirrors the twelve dwords xe sends: work-queue fields stay zero because
/// kernel contexts submit through the LRC image directly.
pub fn register_context_action(
    guc_id: u32,
    guc_class: u32,
    submit_mask: u32,
    lrc_descriptor: u64,
) -> [u32; 12] {
    [
        ACTION_REGISTER_CONTEXT,
        CONTEXT_REGISTRATION_FLAG_KMD, // TYPE = 0 (GUC_CONTEXT_NORMAL)
        guc_id,
        guc_class,
        submit_mask,
        0,
        0,
        0,
        0,
        0,
        lrc_descriptor as u32,
        (lrc_descriptor >> 32) as u32,
    ]
}

/// UPDATE_CONTEXT_POLICIES action with the four KLVs xe always sends.
/// Returns the dword count used in `out`.
pub fn update_policies_action(
    guc_id: u32,
    priority: u32,
    quantum_us: u32,
    preemption_timeout_us: u32,
    out: &mut [u32; 12],
) -> usize {
    fn klv(key: u16, value: u32) -> [u32; 2] {
        [((key as u32) << 16) | 1, value]
    }
    out[0] = ACTION_HOST2GUC_UPDATE_CONTEXT_POLICIES;
    out[1] = guc_id;
    let mut n = 2;
    for [k, v] in [
        klv(POLICY_SCHEDULING_PRIORITY, priority),
        klv(POLICY_EXECUTION_QUANTUM, quantum_us),
        klv(POLICY_PREEMPTION_TIMEOUT, preemption_timeout_us),
        klv(POLICY_SLPM_GT_FREQUENCY, 0),
    ] {
        out[n] = k;
        out[n + 1] = v;
        n += 2;
    }
    n
}

pub fn sched_context_mode_set_action(guc_id: u32, enable: bool) -> [u32; 3] {
    [
        ACTION_SCHED_CONTEXT_MODE_SET,
        guc_id,
        if enable {
            GUC_CONTEXT_ENABLE
        } else {
            GUC_CONTEXT_DISABLE
        },
    ]
}

pub fn sched_context_action(guc_id: u32) -> [u32; 2] {
    [ACTION_SCHED_CONTEXT, guc_id]
}

/// Only a GuC event for this context can acknowledge MODE_SET. Firmware
/// reports both enable and disable through the same action.
pub fn enable_result(payload: &[u32], guc_id: u32) -> Option<Result<(), u32>> {
    let &[header, id, state, ..] = payload else { return None; };
    (origin_of(header) == ORIGIN_GUC && type_of(header) == TYPE_EVENT
        && header & ACTION_MASK == ACTION_SCHED_CONTEXT_MODE_DONE && id == guc_id)
        .then_some(if state == GUC_CONTEXT_ENABLE { Ok(()) } else { Err(state) })
}

/// A fast request can fail asynchronously, including after MODE_DONE.
pub fn submission_error(header: u32) -> bool {
    origin_of(header) == ORIGIN_GUC && (type_of(header) == TYPE_RESPONSE_FAILURE
        || (type_of(header) == TYPE_EVENT
            && matches!(header & ACTION_MASK, ACTION_CONTEXT_RESET | ACTION_ENGINE_FAILURE)))
}
