//! A decision covers one immutable, ordered batch of resolved kernel effects.
use crate::{KernelMutation, Value};
use alloc::{collections::BTreeSet, format, string::String, vec::Vec};
use sha2::{Digest, Sha256};

pub type PayloadId = [u8; 32];

/// Resolve the device alias once in shared code so preview and execution agree.
pub enum DriverEffect {
    Speaker(Option<u32>),
    Timer(u32),
    RegisterOnly,
}

impl DriverEffect {
    pub fn resolve(device: &str, config: &Value) -> Self {
        let low = device.to_lowercase();
        if matches!(low.as_str(), "pcspeaker" | "speaker" | "audio" | "synth") {
            let hz = config.get_field("baseHz").as_i64();
            return Self::Speaker((hz > 0).then_some(hz as u32));
        }
        if matches!(low.as_str(), "pit" | "timer") {
            let hz = config.get_field("hz").as_i64();
            if hz >= 20 {
                return Self::Timer(hz as u32);
            }
        }
        Self::RegisterOnly
    }
}

impl KernelMutation {
    pub fn needs_approval(&self) -> bool {
        use KernelMutation::*;
        match self {
            // A palette change affects presentation. Summary is log text only.
            Theme { .. } | Summary(_) => false,
            // File writes, executable code, scheduling and device changes
            // affect resources outside the generated window.
            FsWrite { .. }
            | KernelModule { .. }
            | SyscallDef { .. }
            | KernelTask { .. }
            | HardwareDriver { .. } => true,
        }
    }

    pub fn effect(&self) -> String {
        use KernelMutation::*;
        match self {
            FsWrite { path, content } => {
                let units = if content.len() == 1 { "byte" } else { "bytes" };
                format!("Write {} {units} to {path:?}.", content.len())
            }
            KernelModule { name, kind, code } => format!(
                "Load {kind:?} module {name:?} ({} bytes of code).",
                code.len()
            ),
            // The VM registry is keyed by name and assigns no syscall number.
            SyscallDef { name, code, .. } => format!(
                "Install syscall {name:?} by name (no number, {} bytes of code).",
                code.len()
            ),
            KernelTask { name, hz, module } => {
                format!("Run {module:?} as task {name:?} at {hz} Hz.")
            }
            HardwareDriver { device, config } => match DriverEffect::resolve(device, config) {
                DriverEffect::Speaker(Some(hz)) => {
                    format!("Enable the PC speaker driver for {device:?} and play a {hz} Hz tone.")
                }
                DriverEffect::Speaker(None) => {
                    format!("Enable the PC speaker driver for {device:?}.")
                }
                DriverEffect::Timer(hz) => {
                    format!("Register the PIT driver for {device:?} and set the timer to {hz} Hz.")
                }
                DriverEffect::RegisterOnly => {
                    format!("Register the driver name {device:?} without changing hardware.")
                }
            },
            Theme { .. } => "Change the desktop palette.".into(),
            Summary(_) => "Log a summary.".into(),
        }
    }
}

fn field(hash: &mut Sha256, s: &str) {
    hash.update((s.len() as u64).to_le_bytes());
    hash.update(s.as_bytes());
}

// Hash typed data, never the display text (which rounds numbers and omits code).
fn value(hash: &mut Sha256, v: &Value) {
    match v {
        Value::Null => hash.update([0]),
        Value::Bool(b) => hash.update([1, *b as u8]),
        Value::Num(n) => {
            hash.update([2]);
            hash.update(n.to_bits().to_le_bytes());
        }
        Value::Str(s) => {
            hash.update([3]);
            field(hash, s);
        }
        Value::Array(items) => {
            hash.update([4]);
            hash.update((items.len() as u64).to_le_bytes());
            for item in items {
                value(hash, item);
            }
        }
        Value::Object(items) => {
            hash.update([5]);
            hash.update((items.len() as u64).to_le_bytes());
            for (key, item) in items {
                field(hash, key);
                value(hash, item);
            }
        }
    }
}

fn fingerprint(changes: &[KernelMutation]) -> PayloadId {
    use KernelMutation::*;
    let mut hash = Sha256::new();
    hash.update(b"kui-mutation-batch-v1");
    for change in changes {
        match change {
            HardwareDriver { device, config } => {
                hash.update([0]);
                field(&mut hash, device);
                value(&mut hash, config);
            }
            KernelModule { name, kind, code } => {
                hash.update([1]);
                field(&mut hash, name);
                field(&mut hash, kind);
                field(&mut hash, code);
            }
            SyscallDef {
                name,
                code,
                description,
            } => {
                hash.update([2]);
                field(&mut hash, name);
                field(&mut hash, code);
                field(&mut hash, description);
            }
            KernelTask { name, hz, module } => {
                hash.update([3]);
                field(&mut hash, name);
                hash.update(hz.to_le_bytes());
                field(&mut hash, module);
            }
            FsWrite { path, content } => {
                hash.update([4]);
                field(&mut hash, path);
                field(&mut hash, content);
            }
            Theme { .. } | Summary(_) => unreachable!("only held changes enter a batch"),
        }
    }
    hash.finalize().into()
}

#[derive(Default)]
pub struct Approvals {
    accepted: BTreeSet<PayloadId>,
    serial: u64,
}

pub enum Stage {
    VisualOnly,
    Pending(Pending),
    AlreadyApproved { count: usize, reference: String },
}

pub struct Pending {
    id: PayloadId,
    changes: Vec<KernelMutation>,
}

impl Pending {
    pub fn id(&self) -> PayloadId {
        self.id
    }
    /// Short receipt reference only. Authorization compares all 32 bytes.
    pub fn reference(&self) -> String {
        format!(
            "{:02x}{:02x}{:02x}{:02x}",
            self.id[0], self.id[1], self.id[2], self.id[3]
        )
    }
    pub fn changes(&self) -> &[KernelMutation] {
        &self.changes
    }
}

impl Approvals {
    /// Interactive reviews are single-use. Bind the painted hit to the
    /// request and a fresh instance even if a user clicks the same button.
    pub fn action_id(&mut self, call: &crate::tools::ReviewCall) -> PayloadId {
        self.interaction_id(&call.tool, &call.args)
    }

    /// Bind a native proposal such as a worklist to its frozen contents.
    pub fn interaction_id(&mut self, tool: &str, args: &Value) -> PayloadId {
        self.serial += 1;
        let mut hash = Sha256::new();
        hash.update(b"kui-interactive-v1");
        hash.update(self.serial.to_le_bytes());
        field(&mut hash, tool);
        value(&mut hash, args);
        hash.finalize().into()
    }

    /// Return the immediate effects and one frozen proposal. Replaying an
    /// approved batch must not repeat a write, re-register a device or run code.
    pub fn stage(&self, changes: Vec<KernelMutation>) -> (Vec<KernelMutation>, Stage) {
        let (held, immediate): (Vec<_>, Vec<_>) = changes
            .into_iter()
            .partition(KernelMutation::needs_approval);
        if held.is_empty() {
            return (immediate, Stage::VisualOnly);
        }
        let id = fingerprint(&held);
        let batch = Pending { id, changes: held };
        let stage = if self.accepted.contains(&id) {
            Stage::AlreadyApproved {
                count: batch.changes.len(),
                reference: batch.reference(),
            }
        } else {
            Stage::Pending(batch)
        };
        (immediate, stage)
    }

    /// The caller supplies the identity painted on the control. The proposal
    /// owns its values, so no query, variable or source is read again here.
    pub fn approve(&mut self, pending: Pending, shown: PayloadId) -> Option<Vec<KernelMutation>> {
        if pending.id != shown || !self.accepted.insert(shown) {
            return None;
        }
        Some(pending.changes)
    }
}
