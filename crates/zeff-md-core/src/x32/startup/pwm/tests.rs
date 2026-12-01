use super::*;
use sha2::{Digest, Sha256};
use zeff_emu_common::save_state::{StateReader, StateWriter};

fn policy() -> Policy {
    Policy::RestartPhaseOnProgramming {
        status_unused: 0x1555,
    }
}

fn request(slot: u32, write: Option<u32>) -> Request {
    Request {
        address: 0x20004030 + slot,
        width: Width::Word,
        kind: AccessKind::Data,
        write,
    }
}

fn write(pwm: &mut Pwm, slot: u32, value: u32) {
    pwm.access(request(slot, Some(value))).unwrap();
}

fn bytes(pwm: &Pwm) -> Vec<u8> {
    let mut w = StateWriter::new();
    pwm.write_state(&mut w);
    w.into_bytes()
}

fn restore(data: &[u8]) -> anyhow::Result<Pwm> {
    Pwm::read_state(&mut StateReader::new(data), policy())
}

fn fifo(digest: &mut Sha256) {
    let mut pwm = Pwm::new(policy()).unwrap();
    assert_eq!(pwm.snapshot().effective_widths, [0, 0]);
    assert_eq!(pwm.access(request(4, None)).unwrap(), 0x5555);
    for raw in [1, 2, 3, 0] {
        write(&mut pwm, 4, raw);
    }
    assert_eq!(pwm.access(request(4, None)).unwrap(), 0x9555);
    write(&mut pwm, 6, 0x0fff);
    pwm.advance(u64::MAX);
    assert_eq!(pwm.snapshot().queued, [3, 1]);
    write(&mut pwm, 2, 2);
    write(&mut pwm, 0, 5);
    pwm.advance(1);
    assert_eq!(pwm.snapshot().effective_widths, [1, 4094]);
    assert_eq!(pwm.snapshot().queued, [2, 0]);
    assert_eq!(pwm.access(request(4, None)).unwrap(), 0x1555);
    pwm.advance(1);
    assert_eq!(pwm.snapshot().effective_widths, [2, 4094]);
    pwm.advance(1);
    assert_eq!(pwm.snapshot().effective_widths, [4095, 4094]);
    pwm.advance(100);
    assert_eq!(pwm.snapshot().queued, [0, 0]);
    assert_eq!(pwm.snapshot().output_widths, [4095, 4094]);
    write(&mut pwm, 0, 10);
    assert_eq!(pwm.snapshot().output_widths, [4094, 4095]);
    write(&mut pwm, 0, 0);
    let stopped = pwm.clone();
    pwm.advance(u64::MAX);
    assert_eq!(pwm, stopped);
    assert_eq!(pwm.snapshot().output_widths, [0, 0]);
    write(&mut pwm, 8, 1);
    assert_eq!(pwm.snapshot().queued, [1, 1]);
    write(&mut pwm, 0, 5);
    pwm.advance(1);
    assert_eq!(pwm.snapshot().effective_widths, [0, 0]);
    digest.update(bytes(&pwm));
}

fn clocks(digest: &mut Sha256) {
    for (cycle, period) in [(0, 4095), (2, 1), (1047, 1046), (4095, 4094)] {
        let mut pwm = Pwm::new(policy()).unwrap();
        write(&mut pwm, 2, cycle);
        write(&mut pwm, 0, 0x105);
        pwm.advance(period - 1);
        assert!(!pwm.snapshot().occurrence_history);
        pwm.advance(1);
        assert!(pwm.source_history());
        assert_eq!(pwm.snapshot().phase, 0);
        digest.update(bytes(&pwm));
    }
    let mut pwm = Pwm::new(policy()).unwrap();
    write(&mut pwm, 2, 2);
    write(&mut pwm, 0, 5);
    pwm.advance(15);
    assert!(!pwm.source_history());
    assert_eq!(pwm.snapshot().interrupt_divider, 15);
    pwm.advance(1);
    assert!(pwm.source_history());
    assert_eq!(pwm.snapshot().interrupt_divider, 0);
    let mut split = Pwm::new(policy()).unwrap();
    write(&mut split, 2, 1047);
    write(&mut split, 0, 0x305);
    write(&mut split, 4, 3000);
    write(&mut split, 6, 999);
    let mut whole = split.clone();
    for ticks in [500, 222, 10000, 2000, 99999] {
        split.advance(ticks);
    }
    whole.advance(112721);
    assert_eq!(split, whole);
    let mut restored = restore(&bytes(&split)).unwrap();
    split.advance(u64::MAX);
    restored.advance(u64::MAX);
    assert_eq!(split, restored);
    write(&mut split, 2, 1047);
    assert_eq!((split.phase, split.divider), (0, 0));
    assert!(split.source_history());
    split.advance(17);
    let unchanged = split.clone();
    write(&mut split, 0, 0x305);
    assert_eq!(split, unchanged);
    write(&mut split, 0, 0x30a);
    assert_eq!((split.phase, split.divider), (0, 0));
    digest.update(bytes(&split));
}

pub(in crate::x32) fn contract(digest: &mut Sha256) {
    fifo(digest);
    clocks(digest);
    assert!(
        Pwm::new(Policy::RestartPhaseOnProgramming {
            status_unused: 0x4000
        })
        .is_err()
    );
    let mut pwm = Pwm::new(policy()).unwrap();
    for (slot, value) in [
        (0, 0x85),
        (0, 3),
        (0, 6),
        (0, 9),
        (0, 0xc),
        (0, 0x1005),
        (0, 0x10005),
        (2, 1),
        (2, 0x1000),
        (4, 0x1000),
        (6, 0x1000),
        (8, 0x1000),
    ] {
        let before = pwm.clone();
        assert!(pwm.access(request(slot, Some(value))).is_err());
        assert_eq!(pwm, before);
    }
    for slot in [0, 2, 8, 1, 10] {
        assert!(pwm.access(request(slot, None)).is_err());
    }
    for width in [Width::Byte, Width::Long] {
        let mut req = request(4, Some(0));
        req.width = width;
        assert!(pwm.access(req).is_err());
    }
    for kind in [
        AccessKind::Fetch,
        AccessKind::Stack,
        AccessKind::Vector,
        AccessKind::ResetVector,
    ] {
        let mut req = request(4, Some(0));
        req.kind = kind;
        assert!(pwm.access(req).is_err());
    }
    write(&mut pwm, 0, 0x205);
    write(&mut pwm, 2, 1047);
    write(&mut pwm, 4, 1000);
    write(&mut pwm, 6, 2000);
    pwm.advance(1100);
    write(&mut pwm, 4, 3000);
    write(&mut pwm, 4, 4000);
    write(&mut pwm, 6, 1);
    assert_eq!(restore(&bytes(&pwm)).unwrap(), pwm);
    let encoded = bytes(&pwm);
    for (index, value) in [
        (0, 0),
        (2, 0x40),
        (3, 0x80),
        (6, 0x10),
        (8, 0xff),
        (9, 2),
        (10, 0),
        (11, 2),
        (12, 4),
        (17, 1),
        (20, 0x10),
        (21, 4),
    ] {
        let mut bad = encoded.clone();
        bad[index] = value;
        assert!(restore(&bad).is_err(), "accepted byte {index}");
    }
    for end in 0..encoded.len() {
        assert!(restore(&encoded[..end]).is_err());
    }
    let reset = Pwm::new(policy()).unwrap();
    assert_eq!(reset.snapshot().effective_widths, [0; 2]);
    assert!(!reset.source_history());
    digest.update(encoded);
}
