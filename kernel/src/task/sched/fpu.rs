//! Save x87/MMX/SSE on every
//! switch, plus YMM upper halves on CPUs with standard-format XSAVE and AVX.
use core::arch::{
    asm,
    x86_64::{__cpuid, __cpuid_count},
};
use core::sync::atomic::{AtomicBool, Ordering::Relaxed};

static AVX: AtomicBool = AtomicBool::new(false);
const MASK: u32 = 7; // x87, SSE and AVX. Do not enable larger optional components.
const YMM_OFFSET: usize = 576;
const YMM_BYTES: usize = 256;

#[repr(C, align(64))]
#[derive(Clone)]
pub(super) struct State([u8; YMM_OFFSET + YMM_BYTES]);

impl State {
    pub fn reset() -> Self {
        let mut state = Self([0; YMM_OFFSET + YMM_BYTES]);
        state.0[..2].copy_from_slice(&0x037fu16.to_le_bytes());
        state.0[24..28].copy_from_slice(&0x1f80u32.to_le_bytes());
        // XSTATE_BV and the rest of the XSAVE header stay zero until a save.
        state
    }
    pub fn save(&mut self) {
        unsafe {
            if AVX.load(Relaxed) {
                asm!("xsave64 [{}]", in(reg) self.0.as_mut_ptr(), in("eax") MASK,in("edx") 0u32,options(nostack))
            } else {
                asm!("fxsave64 [{}]",in(reg) self.0.as_mut_ptr(),options(nostack))
            }
        }
    }
    pub fn restore(&self) {
        unsafe {
            if AVX.load(Relaxed) {
                asm!("xrstor64 [{}]", in(reg) self.0.as_ptr(), in("eax") MASK,in("edx") 0u32,options(nostack))
            } else {
                asm!("fxrstor64 [{}]",in(reg) self.0.as_ptr(),options(nostack))
            }
        }
    }
}
pub(super) fn init() {
    configure(true);
}
pub(crate) fn configure(bsp: bool) {
    unsafe {
        let (mut cr0, mut cr4): (u64, u64);
        asm!("mov {}, cr0","mov {}, cr4",out(reg) cr0,out(reg) cr4,options(nostack));
        cr0 = (cr0 & !0xc) | 0x22; // clear EM/TS, set MP/NE
        cr4 = (cr4 & !(1 << 18)) | (3 << 9); // OSFXSR and OSXMMEXCPT
        let features = (1 << 26) | (1 << 28);
        let avx = __cpuid(0).eax >= 13
            && __cpuid(1).ecx & features == features
            && __cpuid_count(13, 0).eax & MASK == MASK
            && {
                let component = __cpuid_count(13, 2);
                component.ebx as usize == YMM_OFFSET && component.eax as usize == YMM_BYTES
            };
        if avx {
            cr4 |= 1 << 18;
        }
        asm!("mov cr0, {}","mov cr4, {}",in(reg) cr0,in(reg) cr4,options(nostack));
        if avx {
            asm!("xsetbv",in("ecx")0u32,in("eax") MASK,in("edx")0u32,options(nostack));
        }
        if !bsp {
            return;
        }
        AVX.store(avx, Relaxed);
        crate::serial_println!("[fpu] {}", if avx { "XSAVE + AVX" } else { "FXSAVE + SSE" });
    }
    State::reset().restore();
}
