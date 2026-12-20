#![no_std]
#![no_main]
extern crate alloc;
mod launch;
mod parse;
mod protocol;
use core::{
    alloc::{GlobalAlloc, Layout},
    arch::{asm, global_asm},
    sync::atomic::{AtomicUsize, Ordering},
};
use protocol::*;

// Single-threaded. No command allocation escapes dispatch; cwd and status
// live in the caller's stack frame across arena resets.
struct Arena;
static NEXT: AtomicUsize = AtomicUsize::new(0);
static mut HEAP: [u8; 65536] = [0; 65536];
#[global_allocator]
static ARENA: Arena = Arena;
unsafe impl GlobalAlloc for Arena {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let base = core::ptr::addr_of_mut!(HEAP) as usize;
        let start = (base + NEXT.load(Ordering::Relaxed)).next_multiple_of(l.align());
        let Some(end) = start.checked_add(l.size()) else {
            return core::ptr::null_mut();
        };
        if end > base + 65536 {
            return core::ptr::null_mut();
        }
        NEXT.store(end - base, Ordering::Relaxed);
        start as *mut u8
    }
    unsafe fn dealloc(&self, _: *mut u8, _: Layout) {}
}
global_asm!(
    ".global _start",
    "_start:",
    "and rsp, -16",
    "call shell",
    "ud2"
);
fn call(n: u64, a: u64, p: *const u8, len: usize) -> i64 {
    let ret: i64;
    unsafe {
        asm!("syscall",inlateout("rax") n=>ret,in("rdi") a,in("rsi") p,in("rdx") len,lateout("rcx") _,lateout("r11") _);
    }
    ret
}
fn exit(code: u64) -> ! {
    call(60, code, core::ptr::null(), 0);
    loop {
        core::hint::spin_loop()
    }
}
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    exit(125)
}
fn write(fd: u64, mut s: &[u8]) {
    while !s.is_empty() {
        let n = call(1, fd, s.as_ptr(), s.len());
        if n <= 0 {
            exit(1)
        }
        s = &s[n as usize..];
    }
}
fn request(op: u64, b: &[u8]) -> i64 {
    call(REQUEST, op, b.as_ptr(), b.len())
}
#[inline(never)]
fn dispatch(
    line: &str,
    cwd: &mut [u8; MAX_ARGUMENT],
    len: &mut usize,
    status: i64,
) -> Result<i64, &'static str> {
    launch::reap();
    let mut cmd = parse::parse(line)?;
    if cmd.stages[0][0] == "login" && cmd.stages[0].len() == 1 {
        cmd.stages[0] = alloc::vec!["ash".into(), "-il".into()];
    }
    let args = &cmd.stages[0];
    let name = args[0].as_str();
    let op = match name {
        // Directory browsing uses the desktop's mounted-volume view.
        // Let /bin/ls handle options, multiple operands and pipelines.
        "ls" if args.len() <= 2
            && !args.get(1).is_some_and(|s| s.starts_with('-'))
            && cmd.stages.len() == 1
            && !cmd.background
            && cmd.input.is_none()
            && cmd.output.is_none() =>
        {
            LIST
        }
        "cd" => CD,
        "jobs" => JOBS,
        "ps" => PS,
        "fg" => FG,
        "bg" => BG,
        "kill" => KILL,
        "clear" => CLEAR,
        "history" => HISTORY,
        "wat" => WAT,
        "help" | "pwd" | "status" | "exit" => 0,
        _ => return launch::launch(cmd, core::str::from_utf8(&cwd[..*len]).unwrap()),
    };
    if cmd.stages.len() != 1 || cmd.background || cmd.input.is_some() || cmd.output.is_some() {
        return Err("Pipes, redirection and & require external programs");
    }
    if args.len() > 2 || (args.len() == 2 && !matches!(op, LIST | CD | FG | BG | KILL)) {
        return Err("Unexpected arguments");
    }
    let arg = args.get(1).map(|s| s.as_str());
    let here = core::str::from_utf8(&cwd[..*len]).unwrap();
    match name {
        "exit" => exit(0),
        "pwd" => {
            write(1, here.as_bytes());
            write(1, b"\n")
        }
        "help" => write(
            1,
            concat!(
                "cd [dir]   pwd   ls [dir]   history   clear   status   exit\n",
                "wat   explain the last failed command\n",
                "ps   jobs   fg PID   bg PID   kill PID   sleep 5 &\n",
                "cat /data/server.log | words    lines < /data/metrics.csv > /tmp/count\n",
                "more FILE   q quit r rest   seq N   dd bs=N count=N   timeout SEC COMMAND\n",
                "du -b PATH   df [-hkmb] [PATH]   free [-hkmb]   uptime   hostname\n",
                "realpath PATH   which COMMAND   mktemp [-d] TEMPLATE   COMMAND --help\n",
                "md5sum/sha1sum/cksum   base64 [-d]   nl   fold -w N   od -tx1\n",
                "expand/unexpand   strings FILE   find PATH\n",
                "login   files [DIR]   mount   umount /home   sync   guest COMMAND\nmount --bind SOURCE TARGET   recover /home/FILE /tmp/FILE\nrunas UID COMMAND   give UID PATH\n",
                "tcc -static -o /home/hello /usr/src/hello.c   pkg install FILE NAME\n",
                "paint   left draw   right erase   s save   q quit\n",
                "emacs FILE   mg editor   C-x C-s save   C-x C-c quit   Esc x = M-x\n",
                "edit FILE   Ctrl+S save   Ctrl+Q quit   Ctrl+Z suspend a job\n",
                "Tab complete   Ctrl+D EOF   Ctrl+C interrupt   PgUp/PgDn scroll\n"
            )
            .as_bytes(),
        ),
        "status" => write(1, alloc::format!("{status}\n").as_bytes()),
        "cd" => {
            *len = launch::change_directory(arg.unwrap_or("/"), cwd)?;
            return Ok(request(CD, &cwd[..*len]));
        }
        "ls" => {
            let path = resolve(here, arg.unwrap_or("."));
            return Ok(request(LIST, path.as_bytes()));
        }
        _ => return Ok(request(op, arg.unwrap_or("").as_bytes())),
    }
    Ok(0)
}
#[no_mangle]
pub extern "C" fn shell() -> ! {
    let mut cwd = [0; MAX_ARGUMENT];
    cwd[0] = b'/';
    let mut len = 1;
    let mut status = 0;
    loop {
        NEXT.store(0, Ordering::Relaxed);
        write(1, b"kui:");
        write(1, &cwd[..len]);
        write(1, b"$ ");
        let mut line = [0; MAX_LINE + 1];
        let n = call(0, 0, line.as_mut_ptr(), line.len());
        if n == 0 {
            exit(0)
        }
        if n < 0 {
            status = 130;
            continue;
        }
        let line = core::str::from_utf8(&line[..n as usize])
            .unwrap_or("")
            .trim();
        if !line.is_empty() {
            status = dispatch(line, &mut cwd, &mut len, status).unwrap_or_else(|e| {
                write(2, e.as_bytes());
                write(2, b"\n");
                1
            });
            // Only this boot shell owns REQUEST. Child output cannot forge
            // either the completion status or a request to open Wat.
            request(COMMAND_END, &[status as u8]);
        }
    }
}
