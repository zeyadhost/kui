mod disk;
mod jobs;
use super::super::fat32;
use super::*;

fn next_call(p: &mut Process) -> State {
    for _ in 0..32 {
        let state = p.step(&mut Browser::new(None));
        if state != State::Preempted {
            return state;
        }
    }
    panic!("no syscall or fault at {:#x}", p.ctx.pc);
}

fn until_stop(p: &mut Process) -> State {
    for _ in 0..32 {
        let s = next_call(p);
        if s != State::Ready {
            return s;
        }
    }
    panic!("process did not stop at {:#x}", p.ctx.pc);
}

fn probe(code: &[u32]) -> Process {
    let mut image = Image::load(UPPER).unwrap();
    for (dst, op) in image.memory().chunks_exact_mut(4).zip(code) {
        dst.copy_from_slice(&op.to_be_bytes());
    }
    Process::new(image).unwrap()
}

// Both processes store to the same effective stack address, yield through
// getpid, then reload their own value as the exit status.
fn private_stacks() {
    // std r3,0(r1); sc; ld r3,0(r1); li r0,1; sc
    let code = [0xf8610000, 0x44000002, 0xe8610000, 0x38000001, 0x44000002];
    let mut a = probe(&code);
    let mut b = probe(&code);
    assert_ne!(a.pid, b.pid);
    for (p, value) in [(&mut a, 0x1234), (&mut b, 0x5678)] {
        p.ctx.r[0] = 20;
        p.ctx.r[3] = value;
        assert_eq!(next_call(p), State::Ready);
        assert_eq!(p.ctx.r[3], u64::from(p.pid));
    }
    assert_eq!(until_stop(&mut a), State::Exit(0x1234));
    assert_eq!(until_stop(&mut b), State::Exit(0x5678));
}

pub fn run(hw: bool) {
    private_stacks();
    jobs::check();
    let mut a = Process::upper().unwrap();
    let mut b = Process::upper().unwrap();
    assert_eq!(until_stop(&mut a), State::Blocked);
    assert_eq!(until_stop(&mut b), State::Blocked);
    assert_eq!(a.master.write(b"one\n"), Ok(4));
    assert_eq!(b.master.write(b"two\n"), Ok(4));
    assert_eq!(a.step(&mut Browser::new(None)), State::Ready);
    assert_eq!(b.step(&mut Browser::new(None)), State::Ready);
    // lwz r3,0(r4) with r4 pointing to the real-mode kernel.
    let mut fault = probe(&[0x80640000, 0x44000002]);
    fault.ctx.r[4] = 0x01200000;
    assert_eq!(until_stop(&mut fault), State::Fault(0x380));
    drop(fault);
    let mut guard = probe(&[0x80640000, 0x44000002]);
    guard.ctx.r[4] = (image::STACK_START - 4) as u64;
    assert_eq!(until_stop(&mut guard), State::Fault(0x300));
    drop(guard);
    for (mut p, expected) in [(a, b"one\r\nONE\r\n"), (b, b"two\r\nTWO\r\n")] {
        assert_eq!(until_stop(&mut p), State::Exit(0));
        assert_eq!(p.master.read(128, false, |bytes| bytes == expected), Ok(10));
    }
    let mut p = Process::upper().unwrap();
    assert_eq!(until_stop(&mut p), State::Blocked);
    assert_eq!(p.master.write(b"partial\x03"), Ok(8));
    assert_eq!(p.step(&mut Browser::new(None)), State::Exit(130));
    drop(p);
    let mut p = Process::upper().unwrap();
    assert_eq!(p.master.write(&[4]), Ok(1));
    assert_eq!(until_stop(&mut p), State::Exit(0));
    drop(p);
    // sc with an invalid read buffer must not consume input.
    let mut p = probe(&[0x44000002, 0x44000002, 0x44000002, 0x44000002]);
    p.ctx.r[0] = 3;
    p.ctx.r[4] = image::BASE as u64;
    p.ctx.r[5] = 4;
    p.master.write(b"ok\n").unwrap();
    assert_eq!(next_call(&mut p), State::Ready);
    assert_eq!(p.ctx.r[3], 14);
    assert_ne!(p.ctx.cr & (1 << 28), 0);
    p.ctx.r[3] = 0;
    p.ctx.r[4] = SP as u64;
    assert_eq!(next_call(&mut p), State::Ready);
    assert_eq!(p.ctx.r[3], 3);
    assert_eq!(p.ctx.cr & (1 << 28), 0);
    assert_eq!(p.image.buffer(SP, 3, false).unwrap(), b"ok\n");
    p.master.resize([28, 93, 744, 448]);
    p.ctx.r[0] = 54;
    p.ctx.r[3] = 1;
    p.ctx.r[4] = 0x40087468;
    p.ctx.r[5] = SP as u64;
    assert_eq!(next_call(&mut p), State::Ready);
    assert_eq!(
        p.image.buffer(SP, 8, false).unwrap(),
        &[0, 28, 0, 93, 2, 232, 1, 192]
    );
    p.ctx.r[0] = u64::MAX;
    assert_eq!(next_call(&mut p), State::Ready);
    assert_eq!(p.ctx.r[3], 38);
    drop(p);
    crate::xenon_println!("KUI-USER-PTY-PASS");
    if hw {
        // These bounded probes distinguish the interpreter from hardware.
        // Missing page/privilege checks preclude untrusted executables.
        for (name, code) in ["text store", "mfmsr", "decrementer"].into_iter().zip([
            &[0x906c0000, 0x38000001, 0x44000002][..],
            &[0x7c6000a6, 0x38000001, 0x44000002][..],
            &[0x3c600010, 0x7c6903a6, 0x42000000, 0x38000001, 0x44000002][..],
        ]) {
            let mut p = probe(code);
            crate::xenon_println!(
                "[kui-xenon] user {name}: {:?}",
                p.step(&mut Browser::new(None))
            );
        }
    }
    if !hw {
        super::super::write_qemu_status(*b"PROT", 0);
        // stw r3,0(r12) into text, mfmsr r3, branch into RW stack.
        for (code, vector) in [
            (&[0x906c0000, 0x44000002][..], 0x300),
            (&[0x7c6000a6][..], 0x700),
            (&[0x7c2903a6, 0x4e800420][..], 0x400),
        ] {
            let mut p = probe(code);
            assert_eq!(until_stop(&mut p), State::Fault(vector));
        }
        super::super::write_qemu_status(*b"TIME", 0);
        let mut spin = probe(&[0x48000000]);
        assert_eq!(spin.step(&mut Browser::new(None)), State::Preempted);
        assert_eq!(spin.ctx.pc, image::BASE as u64);
        assert_eq!(spin.step(&mut Browser::new(None)), State::Preempted);
        assert_eq!(spin.ctx.msr & 0xc030, 0xc030);
    }
}
