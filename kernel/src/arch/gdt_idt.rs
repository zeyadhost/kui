use core::arch::{asm, global_asm};
use core::mem::size_of;
use core::ptr::{addr_of, addr_of_mut};

#[inline(always)]
pub fn interrupts_enabled() -> bool {
    let flags: u64;
    unsafe { asm!("pushfq; pop {}", out(reg) flags, options(preserves_flags)) };
    flags & (1 << 9) != 0
}

#[inline(always)]
pub fn enable_interrupts() {
    // Also act as compiler barriers around IRQ-protected memory accesses.
    unsafe { asm!("sti", options(nostack)) };
}

#[inline(always)]
pub fn disable_interrupts() {
    unsafe { asm!("cli", options(nostack)) };
}

#[inline(always)]
pub fn without_interrupts<F: FnOnce() -> R, R>(f: F) -> R {
    let was_enabled = interrupts_enabled();
    if was_enabled {
        disable_interrupts();
    }
    let res = f();
    if was_enabled {
        enable_interrupts();
    }
    res
}

pub const USER_CS: u64 = 0x23;
pub const USER_SS: u64 = 0x1B;
const LINUX_SYSCALL_VECTOR: u64 = 256;

#[repr(C, packed)]
struct DescriptorTablePtr {
    limit: u16,
    base: u64,
}

// LTR writes the busy bit. Keep the GDT writable and set Accessed on the segments.
static mut GDT: [u64; 7] = [
    0,
    0x0020_9B00_0000_0000, // kernel code
    0x0000_9300_0000_0000, // kernel data
    0x0000_F300_0000_0000, // user data
    0x0020_FB00_0000_0000, // user code
    0,
    0, // 16-byte TSS descriptor
];

#[repr(C, packed)]
struct Tss64 {
    reserved0: u32,
    rsp0: u64,
    rsp1: u64,
    rsp2: u64,
    reserved1: u64,
    ist: [u64; 7],
    reserved2: u64,
    reserved3: u16,
    iomap_base: u16,
}
const _: () = assert!(size_of::<Tss64>() == 104);
static mut TSS: Tss64 = Tss64 {
    reserved0: 0,
    rsp0: 0,
    rsp1: 0,
    rsp2: 0,
    reserved1: 0,
    ist: [0; 7],
    reserved2: 0,
    reserved3: 0,
    iomap_base: 104,
};

#[repr(C, align(16))]
struct InterruptStack([u8; 16 * 1024]);
static mut INITIAL_STACK: InterruptStack = InterruptStack([0; 16 * 1024]);
static mut DOUBLE_FAULT_STACK: InterruptStack = InterruptStack([0; 16 * 1024]);
static mut NMI_STACK: InterruptStack = InterruptStack([0; 16 * 1024]);
static mut SYSCALL_STACK_TOP: u64 = 0;
static mut SYSCALL_USER_RSP: u64 = 0;

pub fn initial_rsp0() -> u64 {
    addr_of!(INITIAL_STACK) as u64 + size_of::<InterruptStack>() as u64
}

/// The BSP updates its privilege-transition stack with interrupts masked.
pub fn set_tss_rsp0(rsp0: u64) {
    unsafe {
        addr_of_mut!(TSS.rsp0).write_unaligned(rsp0);
        addr_of_mut!(SYSCALL_STACK_TOP).write(rsp0);
    }
}

pub fn init_syscall() -> bool {
    setup_syscall(linux_syscall_entry as *const () as u64)
}
fn setup_syscall(entry: u64) -> bool {
    use core::arch::x86_64::__cpuid;
    if __cpuid(0x8000_0000).eax < 0x8000_0001 || __cpuid(0x8000_0001).edx & (1 << 11) == 0 {
        return false;
    }
    unsafe fn write_msr(msr: u32, value: u64) {
        asm!("wrmsr", in("ecx") msr, in("eax") value as u32, in("edx") (value >> 32) as u32, options(nostack));
    }
    unsafe {
        write_msr(0xc000_0081, 0x08 << 32); // STAR: enter kernel CS 0x08, SS 0x10.
        write_msr(0xc000_0082, entry);
        write_msr(
            0xc000_0084,
            (1 << 8) | (1 << 9) | (1 << 10) | (1 << 14) | (1 << 18),
        );
        let (lo, hi): (u32, u32);
        asm!("rdmsr", in("ecx") 0xc000_0080u32, out("eax") lo, out("edx") hi, options(nostack));
        write_msr(0xc000_0080, (u64::from(hi) << 32) | u64::from(lo | 1));
    }
    true
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct TrapFrame {
    pub r15: u64,
    pub r14: u64,
    pub r13: u64,
    pub r12: u64,
    pub r11: u64,
    pub r10: u64,
    pub r9: u64,
    pub r8: u64,
    pub rdi: u64,
    pub rsi: u64,
    pub rbp: u64,
    pub rdx: u64,
    pub rcx: u64,
    pub rbx: u64,
    pub rax: u64,
    pub vector: u64,
    pub err_code: u64,
    pub rip: u64,
    pub cs: u64,
    pub rflags: u64,
    pub rsp: u64,
    pub ss: u64,
}
const _: () = assert!(size_of::<TrapFrame>() == 22 * 8);

#[repr(C, packed)]
#[derive(Clone, Copy)]
struct IdtEntry {
    offset_low: u16,
    selector: u16,
    ist: u8,
    type_attr: u8,
    offset_mid: u16,
    offset_high: u32,
    zero: u32,
}

impl IdtEntry {
    const fn new(handler: u64, type_attr: u8, ist: u8) -> Self {
        Self {
            offset_low: handler as u16,
            selector: 0x08,
            ist,
            type_attr,
            offset_mid: (handler >> 16) as u16,
            offset_high: (handler >> 32) as u32,
            zero: 0,
        }
    }
}

static mut WORKER_IDT: [IdtEntry; 256] = [IdtEntry::new(0, 0, 0); 256];
static mut IDT: [IdtEntry; 256] = [IdtEntry::new(0, 0, 0); 256];

global_asm!(
    r#"
    .text
    .macro ISR_NOERR num
    .global isr_stub_\num
    isr_stub_\num:
        push 0
        push \num
        jmp isr_common_stub
    .endm

    .macro ISR_ERR num
    .global isr_stub_\num
    isr_stub_\num:
        push \num
        jmp isr_common_stub
    .endm

    .irp n, 8,10,11,12,13,14,17,21,29,30
        ISR_ERR \n
    .endr
    .irp n, 0,1,2,3,4,5,6,7,9,15,16,18,19,20,22,23,24,25,26,27,28,31
        ISR_NOERR \n
    .endr
    .irp n, 32,33,34,35,36,37,38,39,40,41,42,43,44,45,46,47
        ISR_NOERR \n
    .endr
    ISR_NOERR 128
    ISR_NOERR 65
    ISR_NOERR {lapic_timer}
    ISR_NOERR {lapic_spurious}

    .global linux_syscall_entry
    linux_syscall_entry:
        // BSP fast path. Do not touch the user stack after SYSCALL.
        mov [rip + {user_rsp}], rsp
        mov rsp, [rip + {stack_top}]
        push {user_ss}
        push qword ptr [rip + {user_rsp}]
        push r11
        push {user_cs}
        push rcx
        push 0
        push {linux_vector}

    isr_common_stub:
        push rax
        push rbx
        push rcx
        push rdx
        push rbp
        push rsi
        push rdi
        push r8
        push r9
        push r10
        push r11
        push r12
        push r13
        push r14
        push r15
        cld
        // Only the coordinator can service syscalls and resolve faults.
        cmp qword ptr [rsp + 120], 64
        je .Lcheck_worker
        cmp qword ptr [rsp + 120], 32
        jae .Lnormal_trap
        cmp qword ptr [rsp + 120], 2
        je .Lnormal_trap
    .Lcheck_worker:
        sub rsp, 16
        sidt [rsp]
        mov rax, [rsp + 2]
        add rsp, 16
        lea rdx, [rip + {worker_idt}]
        cmp rax, rdx
        jne .Lnormal_trap
        test byte ptr [rsp + 144], 3
        jnz kui_worker_save
        // A deadline pending when a syscall left the slice can arrive
        // after the worker has returned to its idle loop.
        cmp qword ptr [rsp + 120], 64
        jne .Lnormal_trap
        mov qword ptr [rsp + 120], 65
    .Lnormal_trap:
        mov rdi, rsp
        and rsp, -16
        call rust_isr_dispatch
        mov rsp, rax
    .global kui_restore_frame
    kui_restore_frame:
        pop r15
        pop r14
        pop r13
        pop r12
        pop r11
        pop r10
        pop r9
        pop r8
        pop rdi
        pop rsi
        pop rbp
        pop rdx
        pop rcx
        pop rbx
        pop rax
        add rsp, 16
        iretq

    .pushsection .rodata.kui_isr,"a",@progbits
    .balign 8
    .global kui_isr_handlers
    kui_isr_handlers:
    .irp n, 0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31,32,33,34,35,36,37,38,39,40,41,42,43,44,45,46,47
        .quad isr_stub_\n
    .endr
    .popsection
"#,
    worker_idt = sym WORKER_IDT,
    user_rsp = sym SYSCALL_USER_RSP,
    stack_top = sym SYSCALL_STACK_TOP,
    user_ss = const USER_SS,
    user_cs = const USER_CS,
    linux_vector = const LINUX_SYSCALL_VECTOR,
    lapic_timer = const super::lapic::TIMER_VECTOR,
    lapic_spurious = const super::lapic::SPURIOUS_VECTOR,
);

extern "C" {
    static kui_isr_handlers: [unsafe extern "C" fn(); 48];
    fn isr_stub_128();
    fn isr_stub_64();
    fn isr_stub_65();
    fn isr_stub_255();
    fn linux_syscall_entry();
}

#[no_mangle]
extern "C" fn rust_isr_dispatch(frame_rsp: u64) -> u64 {
    let frame = unsafe { &*(frame_rsp as *const TrapFrame) };
    match frame.vector {
        2 => return frame_rsp, // NMI runs on its own stack during a syscall transition.
        0..=31 => {
            let cr2: u64;
            unsafe { asm!("mov {}, cr2", out(reg) cr2, options(nomem, nostack)) };
            if frame.cs & 3 == 3 {
                if frame.vector == 14 && crate::task::sched::resolve_fault(cr2, frame.err_code) {
                    return frame_rsp;
                }
                crate::serial_println!(
                    "[kui] Ring-3 fault pid={} vec={} rip={:#x} cr2={:#x} rdi={:#x} rsi={:#x} rdx={:#x} rcx={:#x} rax={:#x} rsp={:#x}",
                    crate::task::sched::current_pid(),
                    frame.vector,
                    frame.rip,
                    cr2,
                    frame.rdi,
                    frame.rsi,
                    frame.rdx,
                    frame.rcx,
                    frame.rax,
                    frame.rsp
                );
                let mut stack = [0u8; 96];
                if crate::task::sched::current_user_bytes(frame.rsp, &mut stack) {
                    for q in stack.chunks_exact(8) {
                        crate::serial_println!("[kui] stack word {:#x}", u64::from_le_bytes(q.try_into().unwrap()));
                    }
                }
                return crate::task::sched::kill_current_and_switch(frame_rsp, frame.vector as u8);
            }
            crate::fatal(format_args!(
                "exception: vector={} error={:#x} rip={:#x} cr2={:#x}",
                frame.vector, frame.err_code, frame.rip, cr2
            ));
        }
        32 => {
            crate::arch::pic_pit::on_timer_irq();
            crate::arch::pic_pit::send_eoi(0);
            return crate::task::sched::on_timer_tick(frame_rsp);
        }
        33 => {
            crate::drivers::ps2::poll();
            crate::arch::pic_pit::send_eoi(1);
        }
        35 => {
            crate::drivers::serial::radio_irq();
            crate::arch::pic_pit::send_eoi(3);
        }
        36 => {
            crate::drivers::serial::poll_rx_into_buf_irq();
            crate::arch::pic_pit::send_eoi(4);
        }
        44 => {
            crate::drivers::ps2::poll();
            crate::arch::pic_pit::send_eoi(12);
        }
        32..=47 => crate::arch::pic_pit::send_eoi((frame.vector - 32) as u8),
        64 => {
            crate::arch::pic_pit::on_lapic_timer_irq();
            return crate::task::sched::on_timer_tick(frame_rsp);
        }
        65 => super::lapic::eoi(),
        128 => return crate::task::sched::on_syscall(frame_rsp),
        LINUX_SYSCALL_VECTOR => return crate::task::sched::on_linux_syscall(frame_rsp),
        _ => {}
    }
    frame_rsp
}

pub fn init() {
    without_interrupts(|| unsafe {
        set_tss_rsp0(initial_rsp0());
        let ist1 = addr_of!(DOUBLE_FAULT_STACK) as u64 + size_of::<InterruptStack>() as u64;
        let ist2 = addr_of!(NMI_STACK) as u64 + size_of::<InterruptStack>() as u64;
        addr_of_mut!(TSS.ist).cast::<u64>().write_unaligned(ist1);
        addr_of_mut!(TSS.ist)
            .cast::<u64>()
            .add(1)
            .write_unaligned(ist2);

        let base = addr_of!(TSS) as u64;
        GDT[5] = (size_of::<Tss64>() as u64 - 1)
            | ((base & 0x00FF_FFFF) << 16)
            | (0x89 << 40)
            | (((base >> 24) & 0xFF) << 56);
        GDT[6] = base >> 32;
        let gdt_ptr = DescriptorTablePtr {
            limit: (size_of::<[u64; 7]>() - 1) as u16,
            base: addr_of!(GDT) as u64,
        };
        asm!(
            "lgdt [{ptr}]",
            "push 0x08",
            "lea rax, [rip + 2f]",
            "push rax",
            "retfq",
            "2:",
            "mov ax, 0x10",
            "mov ds, ax",
            "mov es, ax",
            "mov fs, ax",
            "mov gs, ax",
            "mov ss, ax",
            "mov ax, 0x28",
            "ltr ax",
            ptr = in(reg) &gdt_ptr,
            lateout("rax") _,
        );

        for (vec, handler) in kui_isr_handlers.iter().enumerate() {
            if vec < 32 {
                WORKER_IDT[vec] = IdtEntry::new(*handler as usize as u64, 0x8E, 0);
            }
            let ist = match vec {
                8 => 1,
                2 => 2,
                _ => 0,
            };
            IDT[vec] = IdtEntry::new(*handler as usize as u64, 0x8E, ist);
        }
        IDT[128] = IdtEntry::new(isr_stub_128 as *const () as u64, 0xEE, 0);
        IDT[usize::from(super::lapic::TIMER_VECTOR)] =
            IdtEntry::new(isr_stub_64 as *const () as u64, 0x8E, 0);
        IDT[usize::from(super::lapic::SPURIOUS_VECTOR)] =
            IdtEntry::new(isr_stub_255 as *const () as u64, 0x8E, 0);
        WORKER_IDT[usize::from(super::lapic::WORK_VECTOR)] =
            IdtEntry::new(isr_stub_65 as *const () as u64, 0x8E, 0);
        WORKER_IDT[64] = IDT[64];
        WORKER_IDT[255] = IDT[255];
        WORKER_IDT[128] = IdtEntry::new(
            super::worker::kui_worker_return as *const () as u64,
            0xEE,
            0,
        );
        let idt_ptr = DescriptorTablePtr {
            limit: (size_of::<[IdtEntry; 256]>() - 1) as u16,
            base: addr_of!(IDT) as u64,
        };
        asm!("lidt [{ptr}]", ptr = in(reg) &idt_ptr);
    });
}

// Each LTR requires its own descriptor because the CPU sets the busy bit.
pub(super) struct WorkerTables {
    gdt: [u64; 7],
    tss: Tss64,
}
static mut WORKER_TABLES: [WorkerTables; 63] = [const {
    WorkerTables {
        gdt: [0; 7],
        tss: Tss64 {
            reserved0: 0,
            rsp0: 0,
            rsp1: 0,
            rsp2: 0,
            reserved1: 0,
            ist: [0; 7],
            reserved2: 0,
            reserved3: 0,
            iomap_base: 104,
        },
    }
}; 63];
impl WorkerTables {
    pub(super) unsafe fn rsp0(index: usize) -> *mut u64 {
        addr_of_mut!(WORKER_TABLES[index].tss.rsp0)
    }
}

pub(super) unsafe fn init_worker(index: usize) {
    let table = &mut *addr_of_mut!(WORKER_TABLES[index]);
    core::ptr::copy_nonoverlapping(addr_of!(GDT).cast::<u64>(), table.gdt.as_mut_ptr(), 5);
    let base = addr_of!(table.tss) as u64;
    table.gdt[5] = (size_of::<Tss64>() as u64 - 1)
        | ((base & 0x00FF_FFFF) << 16)
        | (0x89 << 40)
        | (((base >> 24) & 0xFF) << 56);
    table.gdt[6] = base >> 32;
    let gdt = DescriptorTablePtr {
        limit: (size_of::<[u64; 7]>() - 1) as u16,
        base: table.gdt.as_ptr() as u64,
    };
    let idt = DescriptorTablePtr {
        limit: (size_of::<[IdtEntry; 256]>() - 1) as u16,
        base: addr_of!(WORKER_IDT) as u64,
    };
    asm!(
        "lgdt [{gdt}]",
        "push 0x08",
        "lea rax, [rip + 2f]",
        "push rax",
        "retfq",
        "2:",
        "mov ax, 0x10",
        "mov ds, ax",
        "mov es, ax",
        "mov ss, ax",
        "mov ax, 0x28",
        "ltr ax",
        "lidt [{idt}]",
        gdt = in(reg) &gdt,
        idt = in(reg) &idt,
        out("rax") _,
    );
    // SWAPGS points at this core's TSS transition stack and spare RSP1
    // word, allowing SYSCALL to save user RSP without a shared scratch slot.
    let slot = WorkerTables::rsp0(index) as u64;
    asm!("wrmsr",in("ecx")0xc0000102u32,in("eax")slot as u32,in("edx")(slot>>32) as u32,options(nostack));
    setup_syscall(super::worker::kui_worker_syscall as *const () as u64);
    crate::task::sched::init_worker_fp();
    // User mappings include NX, independently enabled on each logical CPU.
    let (lo, hi): (u32, u32);
    asm!("rdmsr",in("ecx")0xc0000080u32,out("eax")lo,out("edx")hi,options(nostack));
    if core::arch::x86_64::__cpuid(0x80000001).edx & (1 << 20) != 0 {
        asm!("wrmsr",in("ecx")0xc0000080u32,in("eax")lo|(1<<11),in("edx")hi,options(nostack));
    }
}
