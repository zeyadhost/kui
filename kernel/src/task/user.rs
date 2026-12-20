//! Fixed-layout, private address spaces for the built-in userspace programs.
use alloc::sync::Arc;
use core::arch::{asm, global_asm, x86_64::__cpuid};
use core::mem::size_of;
use core::sync::atomic::{AtomicU64, Ordering};
use core::ptr::{addr_of, copy_nonoverlapping};

use crate::arch::gdt_idt::{TrapFrame, USER_CS, USER_SS};
use crate::mm::{paging, phys_to_virt, pmm};

const CODE: u64 = 0x0040_0000;
const DATA: u64 = 0x0040_1000;
pub(super) const STACK: u64 = 0x7fff_f000;
const STACK_PAGES: usize = 4;
pub(super) const PAGE_SIZE: u64 = pmm::PAGE_SIZE as u64;
const USER_END: u64 = 0x0000_8000_0000_0000;

pub(super) enum Program<'a> {
    Counter,
    Heartbeat,
    Stopwatch,
    Linux {
        bytes: &'a [u8],
        argv: &'a [&'a str],
    },
}

// All branches and calls stay inside the copied image. Each decimal routine
// takes RAX and advances RDI past the unpadded decimal digits it writes.
global_asm!(r#"
    .pushsection .text.kui_user,"ax",@progbits
    .macro decimal name
    \name:
        mov esi, 10
        xor ecx, ecx
    1:
        xor edx, edx
        div rsi
        add dl, '0'
        push rdx
        inc ecx
        test rax, rax
        jnz 1b
    2:
        pop rdx
        mov byte ptr [rdi], dl
        inc rdi
        dec ecx
        jnz 2b
        ret
    .endm

    .global kui_counter_start, kui_counter_end
    kui_counter_start:
        mov ebx, {data}
        mov dword ptr [rbx], 0x6e756f63  // "coun"
        mov word ptr [rbx+4], 0x3d74     // "t="
        xor r12d, r12d
    .Lcount:
        inc r12d
        mov eax, {ticks}
        int 0x80
        mov r13, rax
        lea rdi, [rbx+6]
        mov eax, r12d
        call .Lcounter_decimal
        mov dword ptr [rdi], 0x63697420  // " tic"
        mov word ptr [rdi+4], 0x3d6b     // "k="
        add rdi, 6
        mov rax, r13
        call .Lcounter_decimal
        mov rsi, rdi
        sub rsi, rbx
        mov rdi, rbx
        mov eax, {write}
        int 0x80

        // Wait three PIT ticks, spanning the two-tick preemption quantum.
    .Lpoll_tick:
        mov ecx, 256
    .Lspin:
        pause
        dec ecx
        jnz .Lspin
        mov eax, {ticks}
        int 0x80
        sub rax, r13
        cmp rax, 3
        jb .Lpoll_tick
        mov eax, {yield_cpu}
        int 0x80
        jmp .Lcount
        decimal .Lcounter_decimal
    kui_counter_end:

    .global kui_heartbeat_start, kui_heartbeat_end
    kui_heartbeat_start:
        mov ebx, {data}
    .Lbeat:
        mov eax, {ticks}
        int 0x80
        mov eax, {getpid}
        int 0x80
        mov dword ptr [rbx], 0x3d646970  // "pid="
        lea rdi, [rbx+4]
        call .Lheartbeat_decimal
        mov dword ptr [rdi], 0x696c6120  // " ali"
        mov word ptr [rdi+4], 0x6576     // "ve"
        lea rsi, [rdi+6]
        sub rsi, rbx
        mov rdi, rbx
        mov eax, {write}
        int 0x80
        mov eax, {yield_cpu}
        int 0x80
        jmp .Lbeat
        decimal .Lheartbeat_decimal
    kui_heartbeat_end:
    .popsection
"#,
    data = const DATA,
    ticks = const super::SYS_TICKS,
    write = const super::SYS_WRITE,
    yield_cpu = const super::SYS_YIELD,
    getpid = const super::SYS_GETPID,
);

extern "C" {
    static kui_counter_start: u8;
    static kui_counter_end: u8;
    static kui_heartbeat_start: u8;
    static kui_heartbeat_end: u8;
    static kui_stopwatch_start: u8;
    static kui_stopwatch_end: u8;
}

fn enable_nx() -> bool {
    if __cpuid(0x8000_0000).eax < 0x8000_0001 || __cpuid(0x8000_0001).edx & (1 << 20) == 0 {
        return false;
    }
    const EFER: u32 = 0xc000_0080;
    const NXE: u32 = 1 << 11;
    unsafe {
        let (lo, hi): (u32, u32);
        asm!("rdmsr", in("ecx") EFER, out("eax") lo, out("edx") hi, options(nostack));
        if lo & NXE == 0 {
            asm!("wrmsr", in("ecx") EFER, in("eax") lo | NXE, in("edx") hi, options(nostack));
        }
    }
    true
}

pub(super) struct AddressSpace(u64);

impl AddressSpace {
    pub(super) fn cr3(&self) -> u64 {
        self.0
    }

    pub(super) fn map_fresh(&self, virt: u64, writable: bool, executable: bool) -> Option<u64> {
        let phys = pmm::alloc_user_frame()?;
        if paging::map_user_page(self.0, virt, phys, writable, executable) {
            Some(phys)
        } else {
            pmm::free_contiguous(phys, 1);
            None
        }
    }

    pub(super) fn map_anonymous(&self, virt: u64) -> Option<()> {
        paging::map_anonymous(self.0, virt, 3, false)
    }

    pub(super) fn map_eager(&self, virt: u64, writable: bool, executable: bool) -> Option<()> {
        paging::remove_user_leaf(self.0, virt);
        let phys = pmm::alloc_user_frame()?;
        unsafe { phys_to_virt(phys).write_bytes(0, 4096) };
        if paging::map_user_page(self.0, virt, phys, writable, executable) {
            Some(())
        } else {
            pmm::free_contiguous(phys, 1);
            None
        }
    }

    // The hardware checks U/S and Present at every level. Use the same checks
    // before copying through the supervisor direct map; SMAP can stay enabled.
    pub(super) fn translate_user(&self, addr: u64) -> Option<u64> {
        self.translate(addr, false)
    }

    fn translate(&self, addr: u64, writable: bool) -> Option<u64> {
        paging::translate_user(self.0, addr, writable)
    }
}

impl Drop for AddressSpace {
    fn drop(&mut self) {
        unsafe { paging::free_user_space(self.0) };
    }
}

pub(super) struct UserImage {
    pub(super) space: Arc<AddressSpace>,
    kernel_stack_phys: u64,
    mmap_hint: AtomicU64,
}

impl UserImage {
    pub(super) fn new(program: Program<'_>) -> Option<Self> {
        Self::new_with_env(program, &[], None)
    }

    pub(super) fn new_with_env(
        program: Program<'_>,
        env: &[&str],
        local_uid: Option<u32>,
    ) -> Option<Self> {
        if !enable_nx() {
            return None;
        }
        let space = Arc::new(AddressSpace(paging::create_user_address_space()?));
        let (rip, rsp) = if let Program::Linux { bytes, argv } = program {
            super::elf::load_elf(&space, bytes, argv, env, local_uid)?
        } else {
            Self::load_builtin(&space, program)?;
            (CODE, STACK + PAGE_SIZE - 32)
        };
        let image = Self {
            space,
            kernel_stack_phys: pmm::alloc_user_contiguous(STACK_PAGES)?,
            mmap_hint: AtomicU64::new(0),
        };
        let frame = image.initial_frame() as *mut TrapFrame;
        unsafe {
            frame.write(TrapFrame {
                rip,
                cs: USER_CS,
                rflags: 0x202,
                rsp,
                ss: USER_SS,
                ..TrapFrame::default()
            });
        }
        Some(image)
    }

    fn child(space: Arc<AddressSpace>, mut frame: TrapFrame) -> Option<Self> {
        let image = Self {
            space,
            kernel_stack_phys: pmm::alloc_user_contiguous(STACK_PAGES)?,
            mmap_hint: AtomicU64::new(0),
        };
        frame.rax = 0;
        unsafe { (image.initial_frame() as *mut TrapFrame).write(frame) };
        Some(image)
    }

    pub(super) fn fork(&self, frame: &TrapFrame) -> Option<Self> {
        let root = paging::fork_user_space(self.cr3())?;
        Self::child(Arc::new(AddressSpace(root)), *frame)
    }

    pub(super) fn thread(&self, frame: &TrapFrame, rsp: u64) -> Option<Self> {
        self.space.translate(rsp.checked_sub(1)?, true)?;
        if rsp >= USER_END {
            return None;
        }
        Self::child(self.space.clone(), TrapFrame { rsp, ..*frame })
    }

    fn load_builtin(space: &AddressSpace, program: Program<'_>) -> Option<()> {
        let (start, end) = match program {
            Program::Counter => (addr_of!(kui_counter_start), addr_of!(kui_counter_end)),
            Program::Heartbeat => (addr_of!(kui_heartbeat_start), addr_of!(kui_heartbeat_end)),
            Program::Stopwatch => (addr_of!(kui_stopwatch_start), addr_of!(kui_stopwatch_end)),
            Program::Linux { .. } => return None,
        };
        let len = (end as usize).checked_sub(start as usize)?;
        if len == 0 || len > pmm::PAGE_SIZE {
            return None;
        }
        let code = space.map_fresh(CODE, false, true)?;
        space.map_fresh(DATA, true, false)?;
        space.map_fresh(STACK, true, false)?;
        unsafe { copy_nonoverlapping(start, phys_to_virt(code), len) };
        Some(())
    }

    pub(super) fn cr3(&self) -> u64 {
        self.space.0
    }

    pub(super) fn mmap_hint(&self) -> &AtomicU64 {
        &self.mmap_hint
    }

    pub(super) fn kernel_stack_top(&self) -> u64 {
        phys_to_virt(self.kernel_stack_phys) as u64 + STACK_PAGES as u64 * PAGE_SIZE
    }

    pub(super) fn initial_frame(&self) -> u64 {
        self.kernel_stack_top() - size_of::<TrapFrame>() as u64
    }

    pub(super) fn copy_from_user(&self, addr: u64, mut dst: &mut [u8]) -> bool {
        if addr >= USER_END || dst.len() as u64 > USER_END - addr {
            return false;
        }
        let mut va = addr;
        while !dst.is_empty() {
            let Some(pa) = self.space.translate_user(va) else {
                return false;
            };
            let n = dst.len().min((PAGE_SIZE - (va & (PAGE_SIZE - 1))) as usize);
            unsafe { copy_nonoverlapping(phys_to_virt(pa), dst.as_mut_ptr(), n) };
            dst = &mut dst[n..];
            va += n as u64;
        }
        true
    }

    pub(super) fn copy_to_user(&self, addr: u64, src: &[u8]) -> Option<()> {
        if src.is_empty() {
            return Some(());
        }
        let end = addr.checked_add(src.len() as u64)?;
        if end > USER_END {
            return None;
        }
        // Validate all pages before writing any bytes to the process.
        for va in ((addr & !(PAGE_SIZE - 1))..end).step_by(PAGE_SIZE as usize) {
            self.space.translate(va, true)?;
        }
        let mut va = addr;
        let mut rest = src;
        while !rest.is_empty() {
            let pa = self.space.translate(va, true)?;
            let len = rest
                .len()
                .min((PAGE_SIZE - (va & (PAGE_SIZE - 1))) as usize);
            unsafe { copy_nonoverlapping(rest.as_ptr(), phys_to_virt(pa), len) };
            rest = &rest[len..];
            va += len as u64;
        }
        Some(())
    }
}

impl Drop for UserImage {
    fn drop(&mut self) {
        pmm::free_contiguous(self.kernel_stack_phys, STACK_PAGES);
    }
}
