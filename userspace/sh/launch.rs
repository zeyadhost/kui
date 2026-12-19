//! Build pipelines in the shell. Only PIDs go to the desktop job display.
use super::*;
use alloc::{ffi::CString, format, string::String, vec::Vec};

fn sys(n: u64, a: i64, b: usize, c: usize) -> i64 {
    let ret: i64;
    unsafe {
        asm!("syscall",inlateout("rax") n=>ret,in("rdi") a,in("rsi") b,in("rdx") c,
            in("r10") 0usize,lateout("rcx") _,lateout("r11") _);
    }
    ret
}
fn c(s: &str) -> CString {
    CString::new(s).unwrap()
}
fn close(fd: i64) {
    if fd >= 0 {
        sys(3, fd, 0, 0);
    }
}
fn fail(message: &[u8]) -> ! {
    write(2, message);
    exit(126)
}
fn redirect(path: &str, fd: i64, flags: usize) {
    let file = sys(2, c(path).as_ptr() as i64, flags, 0o644);
    if file < 0 || sys(33, file, fd as usize, 0) < 0 {
        fail(b"Cannot open redirection\n");
    }
    close(file);
}
pub fn change_directory(path: &str, cwd: &mut [u8; MAX_ARGUMENT]) -> Result<usize, &'static str> {
    if sys(80, c(path).as_ptr() as i64, 0, 0) < 0 {
        return Err("No such directory or permission denied");
    }
    // Ask the VFS for the physical directory after following links.
    let mut buf = [0u8; MAX_ARGUMENT + 1];
    let n = sys(79, buf.as_mut_ptr() as i64, buf.len(), 0);
    if n <= 0 || n as usize > buf.len() {
        return Err("Cannot read working directory");
    }
    let len = n as usize - 1;
    cwd[..len].copy_from_slice(&buf[..len]);
    Ok(len)
}
fn child(cmd: &Command, n: usize, identity: i64, prev: i64, pair: [i32; 2]) -> ! {
    if identity != 1000 && sys(105, identity, 0, 0) != 0 {
        fail(b"Cannot enter guest account\n");
    }
    if prev >= 0 && sys(33, prev, 0, 0) < 0 {
        fail(b"Cannot connect input\n");
    }
    if pair[1] >= 0 && sys(33, pair[1] as i64, 1, 0) < 0 {
        fail(b"Cannot connect output\n");
    }
    close(prev);
    close(pair[0] as i64);
    close(pair[1] as i64);
    if n == 0 {
        if let Some(path) = &cmd.input {
            redirect(path, 0, 0);
        }
    }
    if n + 1 == cmd.stages.len() {
        if let Some(path) = &cmd.output {
            redirect(path, 1, 65 | if cmd.append { 1024 } else { 512 });
        }
    }
    let args: Vec<_> = cmd.stages[n].iter().map(|s| c(s)).collect();
    let mut argv: Vec<_> = args.iter().map(|a| a.as_ptr()).collect();
    argv.push(core::ptr::null());
    let env = [
        c"PATH=/bin:/home/bin".as_ptr(),
        if identity != 1000 {
            c"HOME=/tmp"
        } else {
            c"HOME=/home"
        }
        .as_ptr(),
        c"TERM=xterm".as_ptr(),
        c"DISPLAY=:0".as_ptr(),
        c"SHELL=/bin/ash".as_ptr(),
        core::ptr::null(),
    ];
    let name = &cmd.stages[n][0];
    let exec = |path: &str| {
        sys(
            59,
            c(path).as_ptr() as i64,
            argv.as_ptr() as usize,
            env.as_ptr() as usize,
        )
    };
    let err = if name.contains('/') {
        exec(name)
    } else {
        let first = exec(&format!("/bin/{name}"));
        if first == -2 {
            exec(&format!("/home/bin/{name}"))
        } else {
            first
        }
    };
    if err == -2 {
        write(2, b"Command not found. Try ls /bin.\n");
        exit(127)
    }
    fail(b"Program not executable or permission denied\n")
}
pub fn reap() {
    while sys(61, -1, 0, 1) > 0 {}
}
pub fn launch(mut cmd: Command, cwd: &str) -> Result<i64, &'static str> {
    let mut identity = 1000;
    let guest = matches!(cmd.stages[0][0].as_str(), "guest" | "runas");
    if guest {
        identity = if cmd.stages[0].remove(0) == "guest" {
            1001
        } else {
            let Some(uid) = cmd.stages[0]
                .first()
                .and_then(|s| s.parse::<i64>().ok())
                .filter(|id| (1001..=65534).contains(id))
            else {
                return Err("Use runas UID COMMAND");
            };
            cmd.stages[0].remove(0);
            uid
        };
        if cmd.stages[0].is_empty() {
            return Err("Use guest COMMAND [ARG...]");
        }
    }
    let args = &cmd.stages[0];
    if matches!(
        args[0].as_str(),
        "mount" | "umount" | "sync" | "recover" | "give" | "standby"
    ) {
        if guest
            || cmd.stages.len() != 1
            || cmd.background
            || cmd.input.is_some()
            || cmd.output.is_some()
        {
            return Err("Use as a standalone command");
        }
        return Ok(request(VOLUME, args.join(" ").as_bytes()));
    }
    if let Some(p) = &cmd.output {
        let path = resolve(cwd, p);
        if !path.starts_with("/home/")
            && !path.starts_with("/tmp/")
            && !matches!(path.as_str(), "/dev/null" | "/dev/zero")
        {
            return Err("Output must be in /home or /tmp");
        }
    }
    // Only the first stage receives a data grant. The kernel consumes it at fork.
    let mut grant = String::new();
    for p in args.iter().chain(cmd.input.iter()) {
        if p.starts_with('-') {
            continue;
        }
        let path = resolve(cwd, p);
        if path.starts_with("/data/")
            && (p.contains('/') || p != &args[0])
            && sys(21, c(&path).as_ptr() as i64, 4, 0) == 0
        {
            if !grant.is_empty() && grant != path {
                return Err("Use one data grant per launch");
            }
            grant = path;
        }
    }
    if request(PREPARE, grant.as_bytes()) != 0 {
        return Ok(1);
    }
    let mut prev = -1;
    let mut pids = Vec::new();
    for n in 0..cmd.stages.len() {
        let mut pair = [-1i32; 2];
        let pipe = n + 1 < cmd.stages.len();
        let pid = if pipe && sys(22, pair.as_mut_ptr() as i64, 0, 0) < 0 {
            -1
        } else {
            sys(57, 0, 0, 0)
        };
        if pid == 0 {
            child(&cmd, n, identity, prev, pair)
        }
        close(prev);
        close(pair[1] as i64);
        prev = pair[0] as i64;
        if pid < 0 {
            close(prev);
            for &p in &pids {
                sys(62, p, 9, 0);
            }
            if !pids.is_empty() {
                watch(&pids, false);
            }
            reap();
            return Err("Cannot create pipeline");
        }
        pids.push(pid);
    }
    if watch(&pids, cmd.background) != 0 {
        return Err("Cannot attach terminal job");
    }
    if cmd.background {
        return Ok(0);
    }
    let mut result = 0;
    for pid in pids {
        let mut status = 0i32;
        if sys(61, pid, &mut status as *mut _ as usize, 2) > 0 {
            if status & 255 == 127 {
                return Ok(128 + (status >> 8) as i64);
            }
            let code = if status & 127 != 0 {
                128 + (status & 127)
            } else {
                status >> 8
            };
            if code != 0 {
                result = code as i64
            }
        }
    }
    Ok(result)
}
fn watch(pids: &[i64], background: bool) -> i64 {
    let mut bytes = alloc::vec![background as u8];
    for &pid in pids {
        bytes.extend_from_slice(&(pid as u32).to_le_bytes());
    }
    request(WATCH, &bytes)
}
