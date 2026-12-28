use super::super::{
    command::parse,
    scheduler::{Event, Scheduler},
};
use super::{disk, Browser};
use alloc::{format, vec::Vec};

fn run(s: &mut Scheduler, b: &mut Browser, cmd: &str, status: u64) -> Vec<u8> {
    let id = s.spawn(parse(cmd).unwrap(), cmd).unwrap();
    let mut data = Vec::new();
    for _ in 0..1024 {
        match s.tick(b, |job, bytes| {
            assert_eq!(job, id);
            data.extend_from_slice(bytes);
        }) {
            Event::Progress | Event::Preempted => (),
            event => {
                assert_eq!(event, Event::Finished(id, status), "{cmd}");
                return data;
            }
        }
    }
    panic!("stuck job {cmd}");
}

pub(super) fn check() {
    let (mut b, probe) = disk::fixture();
    let mut s = Scheduler::default();
    let waiting = s.spawn(parse("copy | upper").unwrap(), "waiting").unwrap();
    let large = s
        .spawn(parse("count 10000 | copy").unwrap(), "count")
        .unwrap();
    let short = s.spawn(parse("say done | upper").unwrap(), "say").unwrap();
    assert!(s.spawn(parse("upper").unwrap(), "full").is_err());
    let mut large_data = Vec::new();
    let mut quick = Vec::new();
    let mut completed = false;
    for _ in 0..1024 {
        let event = s.tick(&mut b, |id, data| {
            if id == large {
                large_data.extend_from_slice(data);
            } else {
                assert_eq!(id, short);
                quick.extend_from_slice(data);
            }
        });
        match event {
            Event::Finished(id, 0) if id == short => {
                assert_eq!(quick, b"DONE\r\n");
                completed = true;
            }
            Event::Finished(id, 0) if id == large => {
                assert!(completed);
                break;
            }
            Event::Progress | Event::Preempted => (),
            _ => panic!("unexpected event {event:?}"),
        }
    }
    assert_eq!(large_data.len(), 58894);
    let mut numbers = large_data.split_inclusive(|&c| c == b'\n');
    for i in 1..=10000 {
        assert_eq!(numbers.next().unwrap(), format!("{i}\r\n").as_bytes());
    }
    assert!(numbers.next().is_none());
    assert_eq!(s.tick(&mut b, |_, _| panic!()), Event::Idle);
    assert!(s.send(waiting, b"hello\n"));
    let mut echoed = Vec::new();
    for _ in 0..32 {
        if s.tick(&mut b, |_, bytes| echoed.extend_from_slice(bytes)) == Event::Idle {
            break;
        }
    }
    assert_eq!(echoed, b"hello\r\nHELLO\r\n");
    assert!(s.kill(waiting));
    assert!(!s.kill(waiting));

    // Run actual ELF programs on the same disposable FAT32 image as host tests.
    assert_eq!(
        run(&mut s, &mut b, "show /docs/test.bin | copy", 0),
        b"ab\0\xffz"
    );
    run(&mut s, &mut b, "say hello | save boot.txt", 30);
    assert_eq!(probe.writes.get(), 0);
    disk::select(&mut b, "use data");
    run(&mut s, &mut b, "say hello | upper | save notes.txt", 0);
    assert_eq!(b.read_file("notes.txt").unwrap(), b"HELLO\n");
    run(&mut s, &mut b, "say replace | save notes.txt", 17);
    assert_eq!(run(&mut s, &mut b, "show notes.txt", 0), b"HELLO\r\n");
    run(&mut s, &mut b, "count invalid | save invalid.txt", 22);
    assert!(b.read_file("invalid.txt").is_err());
    let id = s
        .spawn(parse("copy | save cancel.txt").unwrap(), "cancel")
        .unwrap();
    assert!(s.send(id, b"prefix\n"));
    for _ in 0..32 {
        if s.tick(&mut b, |_, _| {}) == Event::Idle {
            break;
        }
    }
    assert!(s.kill(id));
    assert!(b.read_file("cancel.txt").is_err());
    assert!(s.jobs().next().is_none());
    crate::xenon_println!("KUI-JOBS-PASS");
}
