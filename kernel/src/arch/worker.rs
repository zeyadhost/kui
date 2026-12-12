//! Return to a worker's own stack on a syscall, fault or one-shot timer.
use super::gdt_idt::{TrapFrame, WorkerTables};
use crate::mm::paging;
use core::arch::global_asm;

global_asm!(
    r#"
    .text
    .global kui_worker_enter
    kui_worker_enter:
        push rbp
        push rbx
        push r12
        push r13
        push r14
        push r15
        push rdi
        // SysV entry RSP is 8 mod 16. After seven pushes it is aligned,
        // as required by the hardware stack transition through TSS.RSP0.
        mov [rsi], rsp
        mov rsp, rdi
        jmp kui_restore_frame

    .global kui_worker_syscall
    kui_worker_syscall:
        swapgs
        mov gs:[8], rsp
        mov rsp, gs:[0]
        push 0x1b
        push qword ptr gs:[8]
        swapgs
        push r11
        push 0x23
        push rcx
        push 0
        push 256
        jmp .Lworker_regs
    .global kui_worker_return
    kui_worker_return:
        push 0
        push 128
    .Lworker_regs:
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
    .global kui_worker_save
    kui_worker_save:
        mov rsi, rsp
        mov rdi, [rsp + 176]
        mov ecx, 22
        rep movsq
        add rsp, 184
        pop r15
        pop r14
        pop r13
        pop r12
        pop rbx
        pop rbp
        ret
"#
);

extern "C" {
    fn kui_worker_enter(frame: *mut TrapFrame, rsp0: *mut u64);
    pub(super) fn kui_worker_return();
    pub(super) fn kui_worker_syscall();
}

/// The caller holds SCHED and grants this CPU exclusive access to the
/// suspended task. The AP never takes the scheduler lock.
pub(crate) unsafe fn run(index: usize, root: u64, frame: *mut TrapFrame) {
    let previous = paging::current_cr3();
    (*frame).rflags |= 0x200;
    super::lapic::worker_slice(true);
    paging::switch_cr3(root);
    kui_worker_enter(frame, WorkerTables::rsp0(index));
    paging::switch_cr3(previous);
    super::lapic::worker_slice(false);
    if (*frame).vector == 64 {
        super::lapic::eoi();
    }
    (*frame).rflags |= 0x200;
}
