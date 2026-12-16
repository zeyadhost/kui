//! Resolve the primary adapter once at boot; route TX, polling and link status together.
use crate::drivers::{e1000, i219, pci::PciDevice, rtl8139, virtio_net};
use spin::Once;
struct Nic {
    name: &'static str,
    send: fn(&[u8]) -> bool,
    recv: fn(&mut [u8]) -> Option<usize>,
    slirp_fallback: bool,
    link: fn() -> bool,
}
static NIC: Once<Nic> = Once::new();
pub(super) fn init(devices: &[PciDevice], report: &mut dyn FnMut(&str)) -> Option<[u8; 6]> {
    if let Some(mac) = virtio_net::init(devices) {
        NIC.call_once(|| Nic {
            slirp_fallback: true,
            name: "virtio-net",
            send: virtio_net::send_frame,
            recv: virtio_net::recv_frame,
            link: virtio_net::link_up,
        });
        return Some(mac);
    }
    if let Some(mac) = rtl8139::init(devices) {
        NIC.call_once(|| Nic {
            slirp_fallback: true,
            name: "RTL8139",
            send: rtl8139::send_frame,
            recv: rtl8139::recv_frame,
            link: rtl8139::link_up,
        });
        return Some(mac);
    }
    if let Some(mac) = e1000::init(devices) {
        NIC.call_once(|| Nic {
            slirp_fallback: true,
            name: "Intel e1000",
            send: e1000::send_frame,
            recv: e1000::recv_frame,
            link: e1000::link_up,
        });
        return Some(mac);
    }
    let mac = i219::init(devices, report)?;
    NIC.call_once(|| Nic {
        slirp_fallback: false,
        name: "Intel I219-LM",
        send: i219::send_frame,
        recv: i219::recv_frame,
        link: i219::link_up,
    });
    Some(mac)
}
#[cfg(feature = "lab-https")]
pub(super) fn init_wifi() -> Option<([u8; 6], super::DhcpMessage)> {
    use crate::iwl8260::desktop;
    NIC.call_once(|| Nic {
        name: "Intel 8260",
        slirp_fallback: false,
        send: desktop::send,
        recv: desktop::recv,
        link: desktop::link_up,
    });
    desktop::configuration()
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
pub(super) fn slirp_fallback() -> bool {
    NIC.get().is_some_and(|nic| nic.slirp_fallback)
}
pub(super) fn recv_frame(dst: &mut [u8]) -> Option<usize> {
    (NIC.get()?.recv)(dst)
}
