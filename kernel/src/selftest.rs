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
        unsafe { core::arch::asm!("hlt", options(nomem, nostack)) };
    }
}

pub fn run(volume: &'static crate::drivers::data::Volume) {
    let baseline = pmm::stats();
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
    serial_println!("KUI_TEST workers=256");
    let elf = crate::boot_asset(b"linux-text.elf").unwrap();
    assert!(task::run_linux(elf, &["invalid", "bad\0arg"], b"").is_none());
    assert_eq!(baseline, pmm::stats());
    for wave in 0..10 {
        let mut jobs = Vec::new();
        for i in 0..32 {
            let name = format!("probe-{}", wave * 32 + i);
            let pid = task::run_linux(elf, &[&name, "words"], b"one two three").unwrap();
            jobs.push((name, pid));
        }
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
    serial_println!("KUI_TEST elf=320");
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
    let probe = crate::boot_asset(b"memory-probe.elf").unwrap();
    // No syscalls or yields. Only timer preemption can return control here.
    let spinner = task::run_linux(probe, &["spin", "until", "killed"], &[]).unwrap();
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
