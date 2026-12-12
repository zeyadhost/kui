//! Eager BSP context switches for x87, MMX, SSE and SSE2. The bare-metal
//! kernel target uses soft float. Keep AVX disabled until XSAVE is supported.
use core::arch::asm;

#[repr(C, align(16))]
#[derive(Clone)]
pub(super) struct State([u8; 512]);

impl State {
    pub fn reset() -> Self {
        let mut state = Self([0; 512]);
        state.0[..2].copy_from_slice(&0x037fu16.to_le_bytes());
        state.0[24..28].copy_from_slice(&0x1f80u32.to_le_bytes());
        state
    }
    pub fn save(&mut self) {
        unsafe { asm!("fxsave64 [{}]",in(reg) self.0.as_mut_ptr(),options(nostack)) };
    }
    pub fn restore(&self) {
        unsafe { asm!("fxrstor64 [{}]",in(reg) self.0.as_ptr(),options(nostack)) };
    }
}
pub(super) fn init() {
    unsafe {
        let (mut cr0, mut cr4): (u64, u64);
        asm!("mov {}, cr0","mov {}, cr4",out(reg) cr0,out(reg) cr4,options(nostack));
        cr0 = (cr0 & !0xc) | 0x22; // clear EM/TS, set MP/NE
        cr4 = (cr4 & !(1 << 18)) | (3 << 9); // OSFXSR and OSXMMEXCPT
        asm!("mov cr0, {}","mov cr4, {}",in(reg) cr0,in(reg) cr4,options(nostack));
    }
    State::reset().restore();
}
