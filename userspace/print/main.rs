//! Ring 3, linked against the same static musl as fetch.
#![no_std]
extern crate alloc;
use alloc::{format, string::String};
use core::{
    alloc::{GlobalAlloc, Layout},
    ffi::{c_char, CStr},
    net::SocketAddrV4,
};

mod client;
#[path = "../../kernel/src/gfx/font.rs"]
mod font;
mod http;
#[path = "../../openui-core/examples/openui-paper/pwg.rs"]
mod pwg;
#[path = "../../openui-core/examples/openui-paper/sheet.rs"]
mod sheet;
#[path = "../../openui-core/examples/openui-paper/wire.rs"]
mod wire;
use sheet::{Band, Sheet};

extern "C" {
    fn posix_memalign(out: *mut *mut u8, align: usize, size: usize) -> i32;
    fn free(ptr: *mut u8);
    fn write(fd: i32, buf: *const u8, size: usize) -> isize;
    fn close(fd: i32) -> i32;
    fn getrandom(buf: *mut u8, size: usize, flags: u32) -> isize;
    fn _exit(status: i32) -> !;
    fn ipp_post(ip: u32, port: u16, data: *const u8, size: usize, timeout_ms: i32) -> i32;
    fn ipp_read(fd: i32, buf: *mut u8, size: usize) -> isize;
}

struct Musl;
#[global_allocator]
static ALLOC: Musl = Musl;
unsafe impl GlobalAlloc for Musl {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let mut ptr = core::ptr::null_mut();
        posix_memalign(&mut ptr, layout.align().max(8), layout.size());
        ptr
    }
    unsafe fn dealloc(&self, ptr: *mut u8, _: Layout) {
        free(ptr);
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    unsafe { _exit(125) }
}

fn line(s: &str) {
    let text = format!("{s}\n");
    unsafe {
        write(1, text.as_ptr(), text.len());
    }
}

fn failure(errno: i32) -> String {
    match errno {
        -110 => "Printer timeout".into(),
        -111 => "Connection refused".into(),
        -101 => "Network offline".into(),
        _ => format!("Printer socket error {}", -errno),
    }
}

fn exchange(
    addr: SocketAddrV4,
    body: &[u8],
    id: u32,
    media: pwg::Media,
) -> Result<client::Reply, String> {
    let bytes = http::request(&format!("{addr}"), body);
    let timeout = if id == client::CHECK_ID {
        8_000
    } else {
        30_000
    };
    // The C side borrows each buffer only for this call and never retries a POST.
    let fd = unsafe {
        ipp_post(
            u32::from(*addr.ip()),
            addr.port(),
            bytes.as_ptr(),
            bytes.len(),
            timeout,
        )
    };
    if fd < 0 {
        return Err(failure(fd));
    }
    let response = http::response(|buf| {
        let n = unsafe { ipp_read(fd, buf.as_mut_ptr(), buf.len()) };
        usize::try_from(n).map_err(|_| failure(n as i32))
    });
    unsafe {
        close(fd);
    }
    client::reply(&response?, id, media)
}

fn run(address: &str, paper: &str) -> Result<(), String> {
    let addr = client::target(address).ok_or("Expected IPv4 or IPv4:port")?;
    let media = pwg::Media::parse(paper)?;
    let uri = format!("ipp://{addr}/ipp/print");
    line(&uri);
    line(&format!("Practice log / {paper} / 1 copy"));
    line("Checking printer...");
    exchange(addr, &client::inspect(&uri), client::CHECK_ID, media)?.compatible()?;
    let mut bytes = [0; 8];
    if unsafe { getrandom(bytes.as_mut_ptr(), 8, 0) } != 8 {
        return Err("Session code unavailable".into());
    }
    for x in &mut bytes {
        *x = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567"[(*x & 31) as usize];
    }
    let code = core::str::from_utf8(&bytes).map_err(|_| "Invalid code")?;
    line(&format!("600 dpi sgray_8 / code {code}"));
    let raster = client::practice(media, code)?;
    let job = wire::request(&uri, media, &raster);
    line(&format!("Sending {} PWG bytes...", raster.len()));
    let result = exchange(addr, &job, wire::PRINT_ID, media).and_then(|reply| {
        if reply.warning {
            line("IPP warning: check job options");
        }
        reply.job()
    });
    match result {
        Ok((id, state)) => {
            line(&format!("IPP accepted job {id}: {state}"));
            Ok(())
        }
        Err(reason) => Err(format!("{reason}\nCheck queue before resubmitting")),
    }
}

// musl provides argc NUL-terminated strings valid for the duration of main.
#[no_mangle]
pub unsafe extern "C" fn main(argc: i32, argv: *const *const c_char) -> i32 {
    if argc != 3 {
        line("print IPv4[:port] letter|a4|a5");
        return 2;
    }
    let arg = |i| CStr::from_ptr(*argv.add(i)).to_str().unwrap_or("");
    if let Err(error) = run(arg(1), arg(2)) {
        line(&error);
        return 1;
    }
    0
}
