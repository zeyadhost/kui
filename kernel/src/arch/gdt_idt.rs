use core::arch::{asm, global_asm};
use core::mem::size_of;

#[inline(always)]
pub fn interrupts_enabled() -> bool {
    let flags: u64;
    unsafe {
        asm!("pushfq; pop {}", out(reg) flags, options(nomem, preserves_flags));
    }
    (flags & (1 << 9)) != 0
}

#[inline(always)]
pub fn enable_interrupts() {
    unsafe {
        asm!("sti", options(nomem, nostack));
    }
}

#[inline(always)]
pub fn disable_interrupts() {
    unsafe {
        asm!("cli", options(nomem, nostack));
    }
}

#[inline(always)]
pub fn without_interrupts<F, R>(f: F) -> R
where
    F: FnOnce() -> R,
{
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

#[repr(C, packed)]
struct DescriptorTablePtr {
    limit: u16,
    base: u64,
}

static mut GDT: [u64; 3] = [
    0x0000_0000_0000_0000, // 0x00: null
    0x0020_9B00_0000_0000, // 0x08: 64-bit kernel code (L=1, P=1, DPL=0, Exec/Read/Accessed)
    0x0000_9300_0000_0000, // 0x10: 64-bit kernel data (P=1, DPL=0, Read/Write/Accessed)
];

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
    const fn missing() -> Self {
        Self {
            offset_low: 0,
            selector: 0,
            ist: 0,
            type_attr: 0,
            offset_mid: 0,
            offset_high: 0,
            zero: 0,
        }
    }

    fn new(handler: u64) -> Self {
        Self {
            offset_low: (handler & 0xFFFF) as u16,
            selector: 0x08,
            ist: 0,
            type_attr: 0x8E, // Present, DPL=0, 64-bit Interrupt Gate
            offset_mid: ((handler >> 16) & 0xFFFF) as u16,
            offset_high: ((handler >> 32) & 0xFFFF_FFFF) as u32,
            zero: 0,
        }
    }
}

static mut IDT: [IdtEntry; 256] = [IdtEntry::missing(); 256];

global_asm!(
    ".macro ISR_NOERR num",
    ".global isr_stub_\\num",
    "isr_stub_\\num:",
    "push 0",
    "push \\num",
    "jmp isr_common_stub",
    ".endm",

    ".macro ISR_ERR num",
    ".global isr_stub_\\num",
    "isr_stub_\\num:",
    "push \\num",
    "jmp isr_common_stub",
    ".endm",

    "ISR_NOERR 0",
    "ISR_NOERR 1",
    "ISR_NOERR 2",
    "ISR_NOERR 3",
    "ISR_NOERR 4",
    "ISR_NOERR 5",
    "ISR_NOERR 6",
    "ISR_NOERR 7",
    "ISR_ERR   8",
    "ISR_NOERR 9",
    "ISR_ERR   10",
    "ISR_ERR   11",
    "ISR_ERR   12",
    "ISR_ERR   13",
    "ISR_ERR   14",
    "ISR_NOERR 15",
    "ISR_NOERR 16",
    "ISR_ERR   17",
    "ISR_NOERR 18",
    "ISR_NOERR 19",

    // IRQs 0..15 mapped to vectors 32..47
    "ISR_NOERR 32",
    "ISR_NOERR 33",
    "ISR_NOERR 34",
    "ISR_NOERR 35",
    "ISR_NOERR 36",
    "ISR_NOERR 37",
    "ISR_NOERR 38",
    "ISR_NOERR 39",
    "ISR_NOERR 40",
    "ISR_NOERR 41",
    "ISR_NOERR 42",
    "ISR_NOERR 43",
    "ISR_NOERR 44",
    "ISR_NOERR 45",
    "ISR_NOERR 46",
    "ISR_NOERR 47",

    "isr_common_stub:",
    "push rax",
    "push rbx",
    "push rcx",
    "push rdx",
    "push rbp",
    "push rsi",
    "push rdi",
    "push r8",
    "push r9",
    "push r10",
    "push r11",
    "push r12",
    "push r13",
    "push r14",
    "push r15",

    // rdi = vector, rsi = error_code, rdx = rip
    "mov rdi, [rsp + 15*8]",
    "mov rsi, [rsp + 16*8]",
    "mov rdx, [rsp + 17*8]",
    "call rust_isr_dispatch",

    "pop r15",
    "pop r14",
    "pop r13",
    "pop r12",
    "pop r11",
    "pop r10",
    "pop r9",
    "pop r8",
    "pop rdi",
    "pop rsi",
    "pop rbp",
    "pop rdx",
    "pop rcx",
    "pop rbx",
    "pop rax",
    "add rsp, 16",
    "iretq",
);

extern "C" {
    fn isr_stub_0();
    fn isr_stub_1();
    fn isr_stub_2();
    fn isr_stub_3();
    fn isr_stub_4();
    fn isr_stub_5();
    fn isr_stub_6();
    fn isr_stub_7();
    fn isr_stub_8();
    fn isr_stub_9();
    fn isr_stub_10();
    fn isr_stub_11();
    fn isr_stub_12();
    fn isr_stub_13();
    fn isr_stub_14();
    fn isr_stub_15();
    fn isr_stub_16();
    fn isr_stub_17();
    fn isr_stub_18();
    fn isr_stub_19();
    fn isr_stub_32();
    fn isr_stub_33();
    fn isr_stub_34();
    fn isr_stub_35();
    fn isr_stub_36();
    fn isr_stub_37();
    fn isr_stub_38();
    fn isr_stub_39();
    fn isr_stub_40();
    fn isr_stub_41();
    fn isr_stub_42();
    fn isr_stub_43();
    fn isr_stub_44();
    fn isr_stub_45();
    fn isr_stub_46();
    fn isr_stub_47();
}

#[no_mangle]
extern "C" fn rust_isr_dispatch(vector: u64, err_code: u64, rip: u64) {
    match vector {
        0..=31 => {
            let cr2: u64;
            unsafe {
                asm!("mov {}, cr2", out(reg) cr2, options(nomem, nostack));
            }
            crate::serial_println!(
                "[KUI PANIC] CPU EXCEPTION vec={} err={:#x} rip={:#x} cr2={:#x}",
                vector,
                err_code,
                rip,
                cr2
            );
            loop {
                unsafe { asm!("cli; hlt") }
            }
        }
        32 => {
            crate::arch::pic_pit::on_timer_irq();
            crate::arch::pic_pit::send_eoi(0);
        }
        33 => {
            crate::drivers::ps2::on_keyboard_irq();
            crate::arch::pic_pit::send_eoi(1);
        }
        36 => {
            crate::drivers::serial::poll_rx_into_buf_irq();
            crate::arch::pic_pit::send_eoi(4);
        }
        44 => {
            crate::drivers::ps2::on_mouse_irq();
            crate::arch::pic_pit::send_eoi(12);
        }
        32..=47 => {
            crate::arch::pic_pit::send_eoi((vector - 32) as u8);
        }
        _ => {}
    }
}

pub fn init() {
    unsafe {
        // 1. Load 64-bit GDT and reload CS/DS/ES/SS
        let gdt_ptr = DescriptorTablePtr {
            limit: (size_of::<[u64; 3]>() - 1) as u16,
            base: core::ptr::addr_of!(GDT) as u64,
        };
        asm!(
            "lgdt [{ptr}]",
            "push 0x08",
            "lea rax, [rip + 2f]",
            "push rax",
            ".byte 0x48, 0xCB",
            "2:",
            "mov ax, 0x10",
            "mov ds, ax",
            "mov es, ax",
            "mov fs, ax",
            "mov gs, ax",
            "mov ss, ax",
            ptr = in(reg) &gdt_ptr,
            lateout("rax") _,
        );

        // 2. Populate IDT entries
        let handlers: [(usize, unsafe extern "C" fn()); 36] = [
            (0, isr_stub_0),
            (1, isr_stub_1),
            (2, isr_stub_2),
            (3, isr_stub_3),
            (4, isr_stub_4),
            (5, isr_stub_5),
            (6, isr_stub_6),
            (7, isr_stub_7),
            (8, isr_stub_8),
            (9, isr_stub_9),
            (10, isr_stub_10),
            (11, isr_stub_11),
            (12, isr_stub_12),
            (13, isr_stub_13),
            (14, isr_stub_14),
            (15, isr_stub_15),
            (16, isr_stub_16),
            (17, isr_stub_17),
            (18, isr_stub_18),
            (19, isr_stub_19),
            (32, isr_stub_32),
            (33, isr_stub_33),
            (34, isr_stub_34),
            (35, isr_stub_35),
            (36, isr_stub_36),
            (37, isr_stub_37),
            (38, isr_stub_38),
            (39, isr_stub_39),
            (40, isr_stub_40),
            (41, isr_stub_41),
            (42, isr_stub_42),
            (43, isr_stub_43),
            (44, isr_stub_44),
            (45, isr_stub_45),
            (46, isr_stub_46),
            (47, isr_stub_47),
        ];

        let idt_ptr_raw = core::ptr::addr_of_mut!(IDT) as *mut IdtEntry;
        for (vec, func) in handlers {
            idt_ptr_raw.add(vec).write(IdtEntry::new(func as usize as u64));
        }

        let idt_ptr = DescriptorTablePtr {
            limit: (size_of::<[IdtEntry; 256]>() - 1) as u16,
            base: idt_ptr_raw as u64,
        };
        asm!("lidt [{ptr}]", ptr = in(reg) &idt_ptr);
    }
}
