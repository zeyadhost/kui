//! Replace the current image atomically. No descriptors or scheduler state
//! change until the replacement image, arguments, and initial frame are ready.
use super::*;
use crate::task::elf::MAX_ARGS;

fn string<'a>(image: &UserImage, address: u64, buf: &'a mut [u8]) -> Result<&'a str, i64> {
    for i in 0..buf.len() {
        let p = address.checked_add(i as u64).ok_or(vfs::EFAULT)?;
        if !image.copy_from_user(p, &mut buf[i..=i]) {
            return Err(vfs::EFAULT);
        }
        if buf[i] == 0 {
            return core::str::from_utf8(&buf[..i]).map_err(|_| vfs::EINVAL);
        }
    }
    Err(-7) // E2BIG
}

fn vector<'a>(
    image: &UserImage,
    address: u64,
    storage: &'a mut [[u8; 256]],
    out: &mut [&'a str; MAX_ARGS],
) -> Result<usize, i64> {
    if address == 0 {
        return Ok(0);
    }
    let mut slots = storage.iter_mut();
    for i in 0..=MAX_ARGS {
        let p = address.checked_add(i as u64 * 8).ok_or(vfs::EFAULT)?;
        let mut raw = [0; 8];
        if !image.copy_from_user(p, &mut raw) {
            return Err(vfs::EFAULT);
        }
        let ptr = u64::from_le_bytes(raw);
        if ptr == 0 {
            return Ok(i);
        }
        let slot = slots.next().ok_or(-7)?;
        out[i] = string(image, ptr, slot)?;
    }
    Err(-7)
}

impl Scheduler {
    pub(super) fn exec(&mut self, f: &TrapFrame) -> Result<u64, i64> {
        let t = &self.tasks[self.current];
        if t.tty.as_ref().is_some_and(|tty| tty.binding.shell) {
            return Err(-1);
        }
        if t.process.group != t.pid
            || self.tasks.iter().any(|other| {
                other.pid != t.pid
                    && other.state != TaskState::Exited
                    && other.process.group == t.process.group
            })
        {
            return Err(-16); // EBUSY until the other threads exit
        }
        let image = t.image.as_ref().ok_or(vfs::EFAULT)?;
        let files = t.files.as_ref().ok_or(vfs::EBADF)?;
        let mut path = [0; vfs::PATH_MAX];
        let path = string(image, f.rdi, &mut path).map_err(|e| if e == -7 { -36 } else { e })?;
        let resolved = if files.local {
            files.path((-100i64) as u64, path)?
        } else {
            String::from(path)
        };
        let path = resolved.as_str();
        let imported = path.starts_with(vfs::DATA_ROOT);
        let executable = if imported {
            let file = files
                .granted()
                .filter(|f| path.strip_prefix(vfs::DATA_ROOT) == Some(f.name))
                .ok_or(-2i64)?;
            alloc::borrow::Cow::Borrowed(file.bytes)
        } else if files.local || path.starts_with("/bin/") {
            crate::home::with(|fs| fs.executable(path, files.uid))?
        } else {
            return Err(-2);
        };
        let bytes = executable.as_ref();
        let trusted = files.local && files.uid == 1000
            && files.granted().is_none() && matches!(executable, alloc::borrow::Cow::Borrowed(_));
        let browser = path == "/bin/files"
            && files.local
            && crate::boot_asset(b"files.elf").is_some_and(|b| b == bytes);
        let gateway = trusted && path == "/bin/gateway";
        let monid = trusted && path == "/bin/monid";
        let mut args = alloc::vec![[0; 256]; MAX_ARGS];
        let mut vars = alloc::vec![[0; 256]; MAX_ARGS];
        let mut argv = [""; MAX_ARGS];
        let mut env = [""; MAX_ARGS];
        let argc = vector(image, f.rsi, &mut args, &mut argv)?;
        let envc = vector(image, f.rdx, &mut vars, &mut env)?;
        // Local scripts may name a single ELF interpreter. Keep imported
        // programs confined to their existing read-only capability.
        let interpreter;
        let mut script_args = Vec::new();
        let program = if files.local && !imported && bytes.starts_with(b"#!") {
            let line = bytes
                .iter()
                .take(256)
                .position(|b| *b == b'\n')
                .ok_or(-8i64)?;
            let spec = core::str::from_utf8(&bytes[2..line])
                .map_err(|_| -8i64)?
                .trim();
            let (name, option) = spec.split_once([' ', '\t']).unwrap_or((spec, ""));
            if !name.starts_with('/') || spec.contains('\0') {
                return Err(-8);
            }
            let target = files.path((-100i64) as u64, name)?;
            interpreter = crate::home::with(|fs| fs.executable(&target, files.uid))?;
            script_args.push(name);
            if !option.is_empty() {
                script_args.push(option.trim_start());
            }
            script_args.push(path);
            script_args.extend_from_slice(&argv[1..argc.max(1)]);
            if script_args.len() > MAX_ARGS {
                return Err(-7);
            }
            Program::Linux {
                bytes: interpreter.as_ref(),
                argv: &script_args,
            }
        } else {
            Program::Linux {
                bytes,
                argv: &argv[..argc.max(1)],
            }
        };
        let next = UserImage::new_with_env(
            program,
            &env[..envc],
            (files.local && !imported).then_some(files.uid),
        )
        .ok_or(-8)?; // ENOEXEC
        let mask = files.exec_mask();
        for fd in 0..vfs::MAX_FDS {
            if mask & (1 << fd) != 0 {
                let _ = self.close_fd(fd as u64);
            }
        }
        let t = &mut self.tasks[self.current];
        if t.tty.is_some() {
            t.name = String::from(path);
        }
        let files = t.files.as_mut().unwrap();
        files.browser = browser;
        files.gateway = gateway;
        files.provider = monid.then_some(crate::home::Provider::Monid);
        if imported {
            files.local = false;
            files.grant = None;
        }
        t.process.after_exec();
        t.saved_rsp = next.initial_frame();
        t.kernel_stack_top = next.kernel_stack_top();
        t.cr3 = next.cr3();
        // The syscall still runs on the old stack until iretq switches RSP.
        self.old_image = t.image.replace(next);
        gdt_idt::set_tss_rsp0(t.kernel_stack_top);
        super::process::set_fs(0);
        unsafe { paging::switch_cr3(t.cr3) };
        Ok(t.saved_rsp)
    }
}
