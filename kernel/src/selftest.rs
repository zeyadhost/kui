//! Exercises the normal boot and trap paths in a separate QEMU image.
use crate::{
    arch::pic_pit,
    mm::{self, pmm},
    serial_println, task,
};
use alloc::{format, vec::Vec};

fn wait(mut ready: impl FnMut() -> bool) {
    let start = pic_pit::uptime_ms();
    while !ready() {
        assert!(pic_pit::uptime_ms() - start < 8000, "scheduler timeout");
        // The main loop has not started yet, so pump the network and the
        // sleeping poll/select tasks here the way the loop does.
        task::sched::poll_inet();
        unsafe { core::arch::asm!("hlt", options(nomem, nostack)) };
    }
}

pub fn run(volume: &'static crate::drivers::data::Volume) {
    let baseline = pmm::stats();
    assert!(mm::paging::selftest());
    task::sched::check_ap_fault();
    serial_println!("KUI_TEST frames={} used={}", baseline.1, baseline.0);
    let page = pmm::alloc_frame().unwrap();
    unsafe { mm::phys_to_virt(page).write_bytes(0xa5, pmm::PAGE_SIZE) };
    pmm::free_contiguous(page, 1);
    let reused = pmm::alloc_frame().unwrap();
    assert_eq!(page, reused);
    assert!(
        unsafe { core::slice::from_raw_parts(mm::phys_to_virt(reused), pmm::PAGE_SIZE) }
            .iter()
            .all(|&v| v == 0)
    );
    pmm::free_contiguous(reused, 1);
    task::sched::compositor::check();
    assert!(!task::kill_user(0));
    for _ in 0..8 {
        let ids: Vec<_> = (0..32)
            .map(|_| task::spawn_user_worker("probe").unwrap())
            .collect();
        wait(|| {
            let tasks = task::snapshot();
            ids.iter().all(|&pid| {
                tasks.iter().any(|t| {
                    t.pid == pid && t.ring == 3 && t.syscalls > 0 && !t.last_msg.is_empty()
                })
            })
        });
        for pid in ids {
            assert!(task::kill_user(pid));
            assert!(!task::kill_user(pid));
        }
        assert_eq!(baseline, pmm::stats());
    }
    let cores = (crate::arch::smp::info().online_cpus - 1).min(8) as u32;
    assert_eq!(task::sched::worker_count(), cores);
    serial_println!("KUI_TEST workers=256 native_ap_cores={}", cores);
    let elf = crate::boot_asset(b"linux-text.elf").unwrap();
    assert!(task::run_linux(elf, &["invalid", "bad\0arg"], b"").is_none());
    assert_eq!(baseline, pmm::stats());
    for wave in 0..10 {
        let mut jobs = Vec::new();
        // Dispatch a full batch before short-lived probes can finish on the BSP.
        crate::arch::gdt_idt::without_interrupts(|| {
            for i in 0..32 {
                let name = format!("probe-{}", wave * 32 + i);
                let pid = task::run_linux(elf, &[&name, "words"], b"one two three").unwrap();
                jobs.push((name, pid));
            }
            task::sched::probe_batch();
        });
        for (name, pid) in jobs {
            wait(|| {
                let result = task::linux_snapshot(&name).unwrap();
                assert_eq!(result.pid, pid);
                if result.state != "exited" {
                    return false;
                }
                assert_eq!(result.exit, Some(0));
                assert_eq!(result.fault, None);
                assert_eq!(result.output, "3\n");
                true
            });
        }
        wait(|| pmm::stats() == baseline);
    }
    assert_eq!(task::sched::linux_worker_count(), cores);
    serial_println!("KUI_TEST elf=320 linux_ap_cores={}", cores);
    crate::task::elf::check_dynamic();
    let probe = crate::boot_asset(b"lifecycle-probe.elf").unwrap();
    for _ in 0..8 {
        let pid = task::run_linux(probe, &["lifecycle"], &[]).unwrap();
        wait(|| {
            let result = task::linux_snapshot("lifecycle").unwrap();
            if result.pid != pid || result.state != "exited" {
                return false;
            }
            assert_eq!(result.exit, Some(0), "lifecycle fault={:?}", result.fault);
            true
        });
        wait(|| pmm::stats().0 == baseline.0);
    }
    serial_println!("KUI_TEST lifecycle=ok rounds=8 x87=ok sse2=ok");
    let supervisor = crate::boot_asset(b"linux-supervise.elf").unwrap();
    let pid = task::run_linux(supervisor, &["supervise", "/bin/echo", "recovered"], &[]).unwrap();
    wait(|| {
        let result = task::linux_snapshot("supervise").unwrap();
        if result.pid != pid || result.state != "exited" {
            return false;
        }
        assert_eq!(result.exit, Some(0));
        assert_eq!(result.output, "supervise: restarting child\nrecovered\n");
        true
    });
    wait(|| pmm::stats() == baseline);
    serial_println!("KUI_TEST supervisor=ok queues=ok");
    let file_probe = crate::boot_asset(b"file-probe.elf").unwrap();
    let log = "/data/server.log";
    let csv = "/data/metrics.csv";
    let mut readers = Vec::new();
    for (name, path, other, first) in [
        ("log-reader", log, csv, "0"),
        ("csv-reader", csv, log, "s"),
        ("binary-reader", "/data/sample.bin", log, "B"),
    ] {
        let file = volume.grant(path).unwrap();
        let pid =
            task::run_linux_with_file(file_probe, &[name, path, other, first], b"", Some(file))
                .unwrap();
        readers.push((name, pid, &file.bytes[..file.bytes.len().min(1024)]));
    }
    let denied = task::run_linux(file_probe, &["no-grant", log, csv], b"").unwrap();
    readers.push(("no-grant", denied, &[]));
    for (name, pid, expected) in readers {
        wait(|| {
            let result = task::linux_snapshot(name).unwrap();
            assert_eq!(result.pid, pid);
            if result.state != "exited" {
                return false;
            }
            assert_eq!(result.exit, Some(0), "file probe {}", name);
            assert_eq!(result.output.as_bytes(), expected);
            assert!(task::snapshot()
                .iter()
                .any(|t| t.pid == pid && t.last_msg.is_empty()));
            true
        });
    }
    wait(|| pmm::stats() == baseline);
    serial_println!("KUI_TEST vfs=ok isolated_readers=4");
    check_ipc(volume);
    check_shell_jobs();
    check_tty();
    check_local(volume);
    let probe = crate::boot_asset(b"memory-probe.elf").unwrap();
    // No syscalls or yields. Only timer preemption can return control here.
    let spinner = crate::arch::gdt_idt::without_interrupts(|| {
        let pid = task::run_linux(probe, &["spin", "until", "killed"], &[]).unwrap();
        if cores > 0 {
            task::sched::probe_batch();
            assert!(task::snapshot()
                .iter()
                .any(|t| t.pid == pid && t.ticks > 0 && t.syscalls == 0));
            serial_println!("KUI_TEST linux_ap_preemption=ok");
        }
        pid
    });
    wait(|| {
        task::snapshot()
            .iter()
            .any(|t| t.pid == spinner && t.ticks >= 4 && t.syscalls == 0 && t.state == "ready")
    });
    assert!(task::kill_user(spinner));
    assert_eq!(pmm::stats(), baseline);
    serial_println!("KUI_TEST preempted={}", spinner);
    for args in [&["memory-ok"][..], &["memory-ro", "fault"][..]] {
        let pid = task::run_linux(probe, args, &[]).unwrap();
        wait(|| {
            let result = task::linux_snapshot(args[0]).unwrap();
            assert_eq!(result.pid, pid);
            if result.state != "exited" {
                return false;
            }
            if args.len() == 1 {
                assert_eq!(result.exit, Some(0));
            } else {
                assert_eq!(result.fault, Some(14));
            }
            true
        });
        wait(|| pmm::stats() == baseline);
    }
    serial_println!("KUI_TEST mmap=ok readonly_fault=14");
    let (pid, _) = task::stopwatch_command(1).unwrap();
    wait(|| matches!(task::stopwatch_snapshot(), Some((_, ms, true)) if ms > 0));
    assert_eq!(task::test_stopwatch_fault(), Some(pid));
    let mut fault = None;
    wait(|| {
        fault = task::take_stopwatch_fault();
        fault.is_some()
    });
    let checkpoint = fault.unwrap();
    assert_eq!((checkpoint.pid, checkpoint.vector), (pid, 6));
    let elapsed = checkpoint.elapsed_ms;
    let next = task::resume_stopwatch(checkpoint).unwrap();
    assert_ne!(next, pid);
    wait(
        || matches!(task::stopwatch_snapshot(), Some((id, ms, true)) if id == next && ms > elapsed),
    );
    assert_eq!(task::stop_stopwatch(), Some(next));
    wait(|| pmm::stats() == baseline);
    serial_println!(
        "KUI_TEST PASS fault=6 restored={} used={}",
        next,
        baseline.0
    );
    unsafe { crate::arch::port::outl(0xf4, 0x10) };
}

fn check_ipc(volume: &'static crate::drivers::data::Volume) {
    let baseline = pmm::stats();
    let probe = crate::boot_asset(b"pipe-probe.elf").unwrap();
    let cat = crate::boot_asset(b"linux-cat.elf").unwrap();
    let text = crate::boot_asset(b"linux-text.elf").unwrap();
    let done = |name: &str, pid| {
        wait(|| {
            let r = task::linux_snapshot(name).unwrap();
            assert_eq!(pid, r.pid);
            if r.state != "exited" {
                return false;
            }
            assert_eq!(r.exit, Some(0), "IPC {}", name);
            true
        });
    };
    done(
        "pipe-abi",
        task::run_linux(probe, &["pipe-abi"], b"").unwrap(),
    );
    let (writer, reader) =
        task::run_pipeline((probe, &["tx", "fault"]), (probe, &["rx", "read"]), None).unwrap();
    done("rx", reader);
    let faulted = task::linux_snapshot("tx").unwrap();
    assert_eq!((faulted.pid, faulted.fault), (writer, Some(6)));
    for (tx, rx, reader_waits) in [("spin", "read", true), ("write", "spin", false)] {
        let (a, b) = task::run_pipeline((probe, &["tx", tx]), (probe, &["rx", rx]), None).unwrap();
        let (blocked, peer, name) = if reader_waits {
            (b, a, "rx")
        } else {
            (a, b, "tx")
        };
        wait(|| {
            task::snapshot()
                .iter()
                .any(|p| p.pid == blocked && p.state == "blocked")
        });
        assert!(task::kill_user(peer));
        done(name, blocked);
    }
    let (a, b) =
        task::run_pipeline((probe, &["tx", "write"]), (probe, &["rx", "spin"]), None).unwrap();
    wait(|| {
        task::snapshot()
            .iter()
            .any(|p| p.pid == a && p.state == "blocked")
    });
    assert!(task::kill_user(a));
    assert!(task::kill_user(b));
    for _ in 0..40 {
        assert!(task::run_pipeline((b"bad", &["tx"]), (probe, &["rx"]), None).is_none());
    }
    let path = "/data/sample.bin";
    let (a, b) = task::run_pipeline(
        (cat, &["tx", path]),
        (probe, &["rx", "binary"]),
        Some(volume.grant(path).unwrap()),
    )
    .unwrap();
    done("tx", a);
    done("rx", b);
    for path in ["/data/server.log", "/data/metrics.csv"] {
        let file = volume.grant(path).unwrap();
        let words = core::str::from_utf8(file.bytes)
            .unwrap()
            .split_ascii_whitespace()
            .count();
        let lines = file.bytes.iter().filter(|&&c| c == b'\n').count();
        for (mode, expected) in [("words", words), ("lines", lines)] {
            let (a, b) =
                task::run_pipeline((cat, &["tx", path]), (text, &["rx", mode]), Some(file))
                    .unwrap();
            done("tx", a);
            done("rx", b);
            assert_eq!(
                task::linux_snapshot("rx").unwrap().output,
                format!("{expected}\n")
            );
            crate::serial_println!("KUI_TEST pipeline={} {}={}", path, mode, expected);
        }
    }
    wait(|| pmm::stats() == baseline);
    crate::serial_println!("KUI_TEST ipc=ok bytes=8193");
}

fn check_shell_jobs() {
    use alloc::vec;
    let before = pmm::stats();
    let echo = crate::boot_asset(b"linux-echo.elf").unwrap();
    let cat = crate::boot_asset(b"linux-cat.elf").unwrap();
    let sleep = crate::boot_asset(b"linux-sleep.elf").unwrap();
    let collect = |pid| {
        let mut result = None;
        wait(|| {
            result = task::take_job(pid);
            result.is_some()
        });
        assert!(task::take_job(pid).is_none());
        result.unwrap()
    };
    // Identically named jobs can finish before the shell collects either.
    let first = task::spawn_job(
        &[task::Stage {
            image: echo,
            argv: vec!["echo", "first"],
        }],
        vec![],
        None,
    )
    .unwrap()[0];
    wait(|| {
        task::snapshot()
            .iter()
            .any(|t| t.pid == first && t.state == "exited")
    });
    let second = task::spawn_job(
        &[task::Stage {
            image: echo,
            argv: vec!["echo", "second"],
        }],
        vec![],
        None,
    )
    .unwrap()[0];
    assert_eq!(collect(second).out, b"second\n");
    assert_eq!(collect(first).out, b"first\n");

    let input: Vec<u8> = (0..65536).map(|n| n as u8).collect();
    let stages: Vec<_> = (0..4)
        .map(|_| task::Stage {
            image: cat,
            argv: vec!["cat"],
        })
        .collect();
    let ids = task::spawn_job(&stages, input.clone(), None).unwrap();
    for (i, pid) in ids.into_iter().enumerate() {
        let result = collect(pid);
        assert_eq!(result.status, 0);
        if i == 3 {
            assert!(result.out == input);
        } else {
            assert!(result.out.is_empty());
        }
    }

    let start = pic_pit::uptime_ms();
    let sleeper = task::spawn_job(
        &[task::Stage {
            image: sleep,
            argv: vec!["sleep", "1"],
        }],
        vec![],
        None,
    )
    .unwrap()[0];
    wait(|| {
        task::snapshot()
            .iter()
            .any(|t| t.pid == sleeper && t.state == "sleeping")
    });
    assert_eq!(collect(sleeper).status, 0);
    assert!(pic_pit::uptime_ms() >= start + 1000);
    wait(|| pmm::stats() == before);
    serial_println!("KUI_TEST shell=ok stages=4 bytes=65536");
}

fn check_tty() {
    use task::sched::{spawn_terminal, tty};
    let before = pmm::stats();
    let stage = task::Stage {
        image: crate::boot_asset(b"tty-probe.elf").unwrap(),
        argv: alloc::vec!["tty-probe"],
    };
    let binding = tty::Binding {
        shell: false,
        input: true,
        output: true,
        size: [24, 80, 0, 0],
    };
    let pid = spawn_terminal(&[stage], Vec::new(), None, binding).unwrap()[0];
    let mut bytes = Vec::new();
    let size = [21, 80, 640, 378];
    wait(|| tty::drain(pid, size, &mut bytes));
    assert!(tty::submit(pid, Some(b"ab\n")));
    // Leave the 4 KiB queue full until the writer sleeps.
    wait(|| {
        task::snapshot()
            .iter()
            .any(|t| t.pid == pid && t.state == "tty")
    });
    wait(|| tty::drain(pid, size, &mut bytes));
    assert_eq!(bytes.len(), 81920);
    for (i, &pair) in bytes.iter().enumerate() {
        assert_eq!(pair, (i / 128 % 2 == 1, (i % 128) as u8));
    }
    assert!(tty::submit(pid, Some(b"")));
    wait(|| task::take_job(pid).is_some_and(|r| r.status == 0));
    wait(|| pmm::stats() == before);
    serial_println!("KUI_TEST tty=ok bytes=81920");
}

fn run_local(image: &[u8], argv: &[&str], expected: u8) -> Vec<u8> {
    serial_println!("KUI_TEST launch {:?}", argv);
    let pid = task::sched::test_local(&[task::Stage {
        image,
        argv: argv.to_vec(),
    }])
    .expect("local exec")[0];
    let mut job = None;
    wait(|| {
        job = task::take_job(pid);
        job.is_some()
    });
    let job = job.unwrap();
    assert_eq!(
        job.status,
        expected,
        "{:?} {:?} {:?}",
        argv,
        alloc::string::String::from_utf8_lossy(&job.out),
        alloc::string::String::from_utf8_lossy(&job.err)
    );
    assert!(!job.overflow);
    job.out
}

fn check_local(volume: &'static crate::drivers::data::Volume) {
    use crate::home;
    let mut marker = [0; 512];
    if !crate::drivers::block::read(0, &mut marker)
        || !marker[64..].starts_with(b"kui-home-test-only\n")
    {
        return;
    }
    assert_eq!(
        volume.grant("/data/nested/src/test").unwrap().bytes,
        b"nested"
    );
    assert!(volume.list("nested").unwrap().iter().any(|n| n == "src/"));
    let large = volume.grant("/data/nested/large").unwrap().bytes;
    assert_eq!(large.len(), 262144);
    assert!(large.iter().enumerate().all(|(i, &b)| b == i as u8));
    let musl = crate::boot_asset(b"musl-probe.elf").unwrap();
    run_local(musl, &["musl-probe"], 0);
    serial_println!("KUI_TEST nested_signals=ok local_vectors=ok fd63=ok");
    serial_println!("KUI_TEST tls=ok descriptors=ok pthreads=4 mutex=12000");
    let bb = crate::boot_asset(b"busybox.elf").unwrap();
    let app = |args: &[&str]| run_local(bb, args, 0);
    assert_eq!(
        home::with(|fs| fs.bytes("/home/legacy", 1000, false)).unwrap(),
        b"v1"
    );
    let reboot = home::with(|fs| fs.stat("/home/docs", 1000)).is_ok();
    if !reboot {
        app(&["mkdir", "docs"]);
        home::with(|fs| {
            let h = fs.open("/home/docs/source", 65, 0o644, 1000)?;
            fs.write(&h, b"alpha\nbeta\n")?;
            fs.sync()
        })
        .unwrap();
        app(&["cp", "docs/source", "docs/target"]);
        app(&["mv", "docs/target", "docs/copy"]);
        app(&["chmod", "600", "docs/copy"]);
    }
    assert_eq!(app(&["grep", "beta", "docs/copy"]), b"beta\n");
    assert_eq!(app(&["ls", "docs"]), b"copy\nsource\n");
    assert_eq!(app(&["ash", "-c", "echo ash"]), b"ash\n");
    if !reboot {
        home::with(|fs| {
            fs.mkdir("/home/lib", 0o755, 1000)?;
            for (name, asset) in [
                ("/home/lib/libtest.so.1", "test-library.bin"),
                ("/home/client", "test-client.bin"),
            ] {
                let h = fs.open(name, 65, 0o755, 1000)?;
                fs.write(&h, crate::boot_asset(asset.as_bytes()).unwrap())?;
            }
            fs.sync()
        })
        .unwrap();
    }
    assert_eq!(app(&["ash", "-c", "/home/client"]), b"dynamic linking ok\n");
    serial_println!("KUI_TEST local_dso=ok");
    app(&[
        "ash",
        "-c",
        "PATH=/bin; export PATH; echo first | uppercase > /tmp/pipe; echo second >> /tmp/pipe",
    ]);
    assert_eq!(
        home::with(|fs| fs.bytes("/tmp/pipe", 1000, false)).unwrap(),
        b"FIRST\nsecond\n"
    );
    serial_println!("KUI_TEST ash=ok pipeline=ok redirect=ok");
    assert_eq!(
        home::with(|fs| fs.bytes("/home/docs/copy", 1001, false)),
        Err(-13)
    );
    serial_println!("KUI_TEST home=ok reboot={}", reboot);
    let tcc = crate::boot_asset(b"tcc.elf").unwrap();
    home::with(|fs| {
        let h = fs.open("/tmp/test.c", 577, 0o644, 1000)?;
        fs.write(
            &h,
            br#"void _start(void){ __asm__("mov $60,%eax;mov $42,%edi;syscall"); }"#,
        )
    })
    .unwrap();
    run_local(
        tcc,
        &["tcc", "-nostdlib", "-static", "-o", "answer", "/tmp/test.c"],
        0,
    );
    let elf = home::with(|fs| fs.bytes("/home/answer", 1000, true)).unwrap();
    run_local(&elf, &["answer"], 42);
    run_local(
        tcc,
        &["tcc", "-static", "-o", "hello", "/usr/src/hello.c"],
        0,
    );
    let hello = home::with(|fs| fs.bytes("/home/hello", 1000, true)).unwrap();
    assert_eq!(run_local(&hello, &["hello"], 0), b"Hello from kui\n");
    assert_eq!(app(&["whoami"]), b"kui\n");
    assert_eq!(app(&["id", "-u"]), b"1000\n");
    assert!(app(&["date", "+%Y"]).starts_with(b"20"));
    assert_eq!(app(&["ls", "/data/nested/src"]), b"test\n");
    run_local(
        tcc,
        &["tcc", "-static", "-o", "/tmp/paint", "/usr/src/paint.c"],
        0,
    );
    let paint = home::with(|fs| fs.bytes("/tmp/paint", 1000, true)).unwrap();
    // Batch jobs have no graphical terminal and must receive an error.
    run_local(&paint, &["/tmp/paint"], 1);
    run_local(
        tcc,
        &["tcc", "-static", "-o", "/tmp/files", "/usr/src/files.c"],
        0,
    );
    let browser = home::with(|fs| fs.bytes("/tmp/files", 1000, true)).unwrap();
    assert_eq!(
        run_local(&browser, &["/tmp/files", "/data/nested/src"], 0),
        b"test\n"
    );
    let pkg = crate::boot_asset(b"pkg.elf").unwrap();
    run_local(pkg, &["pkg", "install", "hello", "greet", "bad-digest"], 1);
    assert!(home::with(|fs| fs.stat("/home/bin/greet", 1000)).is_err());
    run_local(pkg, &["pkg", "install", "hello", "greet"], 0);
    assert_eq!(run_local(pkg, &["pkg", "list"], 0), b"greet\n");
    let installed = home::with(|fs| fs.bytes("/home/bin/greet", 1000, true)).unwrap();
    assert_eq!(run_local(&installed, &["greet"], 0), b"Hello from kui\n");
    run_local(pkg, &["pkg", "remove", "greet"], 0);
    assert!(home::with(|fs| fs.stat("/home/bin/greet", 1000)).is_err());
    serial_println!("KUI_TEST compiler=ok musl=ok pkg=ok");
}
