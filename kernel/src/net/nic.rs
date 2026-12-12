//! Resolve the primary adapter once at boot; route TX, polling and link status together.
use crate::drivers::{e1000, pci::PciDevice, rtl8139, virtio_net};
use alloc::vec::Vec;
use spin::Once;
struct Nic {
    name: &'static str,
    send: fn(&[u8]) -> bool,
    recv: fn() -> Option<Vec<u8>>,
    link: fn() -> bool,
}
static NIC: Once<Nic> = Once::new();
pub(super) fn init(devices: &[PciDevice]) -> Option<[u8; 6]> {
    if let Some(mac) = virtio_net::init(devices) {
        NIC.call_once(|| Nic {
            name: "virtio-net",
            send: virtio_net::send_frame,
            recv: virtio_net::recv_frame,
            link: virtio_net::link_up,
        });
        return Some(mac);
    }
    if let Some(mac) = rtl8139::init(devices) {
        NIC.call_once(|| Nic {
            name: "RTL8139",
            send: rtl8139::send_frame,
            recv: rtl8139::recv_frame,
            link: rtl8139::link_up,
        });
        return Some(mac);
    }
    let mac = e1000::init(devices)?;
    NIC.call_once(|| Nic {
        name: "Intel e1000",
        send: e1000::send_frame,
        recv: e1000::recv_frame,
        link: e1000::link_up,
    });
    Some(mac)
}
pub fn adapter_name() -> &'static str {
    NIC.get().map_or("Unavailable", |d| d.name)
}
pub(super) fn link_up() -> bool {
    NIC.get().is_some_and(|d| (d.link)())
}
pub(super) fn send_frame(frame: &[u8]) -> bool {
    NIC.get().is_some_and(|d| (d.send)(frame))
}
pub(super) fn recv_frame() -> Option<Vec<u8>> {
    (NIC.get()?.recv)()
}
