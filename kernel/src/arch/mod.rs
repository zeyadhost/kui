#[cfg(target_arch = "x86_64")]
pub mod gdt_idt;
#[cfg(target_arch = "x86_64")]
mod ioapic;
#[cfg(target_arch = "x86_64")]
mod lapic;
#[cfg(target_arch = "x86_64")]
pub mod pic_pit;
#[cfg(target_arch = "x86_64")]
pub mod port;
#[cfg(target_arch = "x86_64")]
pub mod smp;
#[cfg(target_arch = "x86_64")]
pub(crate) mod worker;

#[cfg(target_arch = "powerpc64")]
pub mod xenon;

#[cfg(target_arch = "x86_64")]
pub(crate) use gdt_idt::without_interrupts;
#[cfg(target_arch = "powerpc64")]
pub(crate) use xenon::mm::without_interrupts;
