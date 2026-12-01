use super::*;
use crate::x32::startup::pwm::{Policy as PwmPolicy, Pwm};
use sha2::{Digest, Sha256};
use zeff_emu_common::save_state::{StateReader, StateWriter};

#[path = "ownership_tests.rs"]
mod ownership_tests;

fn config() -> Config {
    Config {
        policy: Policy::FunctionalLocalEnabledOccurrenceResetEpoch,
        unused_sh2_mask: 0x20,
        unused_main_command: 0xa550,
    }
}
fn request(address: u32, width: Width, write: Option<u32>) -> Request {
    Request {
        address,
        width,
        write,
        kind: AccessKind::Data,
    }
}
fn mask(c: &mut Controller, role: usize, bits: u32) {
    c.access_mask(role, request(0x20004001, Width::Byte, Some(0x20 | bits)))
        .unwrap();
}
fn clear(c: &mut Controller, role: usize, address: u32) {
    c.access_clear(role, request(address, Width::Word, Some(0xcafe)))
        .unwrap();
}
fn command(c: &mut Controller, bits: u32) {
    c.access_command(request(0xa15102, Width::Word, Some(0xa550 | bits)))
        .unwrap();
}
fn status(c: &mut Controller, address: u32, width: Width) -> u32 {
    c.access_command(request(address, width, None)).unwrap()
}
fn bytes(c: &Controller) -> Vec<u8> {
    let mut writer = StateWriter::new();
    c.write_state(&mut writer);
    writer.into_bytes()
}
fn restore(data: &[u8]) -> anyhow::Result<Controller> {
    Controller::read_state(&mut StateReader::new(data), config())
}
fn roundtrip(c: &Controller, digest: &mut Sha256) -> Controller {
    c.validate().unwrap();
    let data = bytes(c);
    assert_eq!(data.len(), 13);
    let copy = restore(&data).unwrap();
    assert_eq!(&copy, c);
    digest.update(data);
    copy
}
fn pwm_write(pwm: &mut Pwm, offset: u32, value: u32) {
    pwm.access(request(0x20004030 + offset, Width::Word, Some(value)))
        .unwrap();
}
fn pwm_bytes(pwm: &Pwm) -> Vec<u8> {
    let mut writer = StateWriter::new();
    pwm.write_state(&mut writer);
    writer.into_bytes()
}

fn masks_commands(digest: &mut Sha256) {
    let mut c = Controller::new(config()).unwrap();
    c.occurrence(Event::Horizontal);
    c.occurrence(Event::Vertical);
    c.pwm_event();
    assert_eq!(c.history(), 13);
    for role in 0..2 {
        assert_eq!(c.highest(role), None);
        mask(&mut c, role, 15);
        assert_eq!(c.highest(role), None);
    }
    c.occurrence(Event::Horizontal);
    c.occurrence(Event::Vertical);
    c.pwm_event();
    for role in 0..2 {
        mask(&mut c, role, 0);
        assert_eq!(c.latched(role), Some(13));
        assert_eq!(
            c.highest(role),
            Some((
                Source::Vertical,
                Interrupt::Irq {
                    level: 12,
                    vector: 70
                }
            ))
        );
        clear(&mut c, role, 0x20004016);
        assert_eq!(c.highest(role).unwrap().0, Source::Horizontal);
        clear(&mut c, role, 0x20004018);
        assert_eq!(c.highest(role).unwrap().0, Source::Pwm);
        clear(&mut c, role, 0x2000401c);
        assert_eq!(c.highest(role), None);
    }
    command(&mut c, 1);
    command(&mut c, 2);
    assert_eq!(status(&mut c, 0xa15102, Width::Word), 0xa553);
    assert_eq!(status(&mut c, 0xa15102, Width::Byte), 0xa5);
    assert_eq!(status(&mut c, 0xa15103, Width::Byte), 0x53);
    let before = c.clone();
    command(&mut c, 0);
    c.access_command(request(0xa15103, Width::Byte, Some(0x50)))
        .unwrap();
    c.access_command(request(0xa15102, Width::Byte, Some(0xa5)))
        .unwrap();
    assert_eq!(c, before);
    for role in 0..2 {
        assert_eq!(c.highest(role), None);
        mask(&mut c, role, 2);
        assert_eq!(c.highest(role).unwrap().0, Source::Command);
        mask(&mut c, role, 0);
        assert_eq!(c.highest(role), None);
        mask(&mut c, role, 2);
        assert_eq!(c.highest(role).unwrap().0, Source::Command);
    }
    clear(&mut c, 0, 0x2000401a);
    assert_eq!(status(&mut c, 0xa15103, Width::Byte), 0x52);
    assert_eq!(c.highest(0), None);
    assert_eq!(c.highest(1).unwrap().0, Source::Command);
    assert_eq!(c.history(), 15);
    roundtrip(&c, digest);
}

fn priority_codec(digest: &mut Sha256) {
    let mut c = Controller::new(config()).unwrap();
    for role in 0..2 {
        mask(&mut c, role, 15);
    }
    c.pwm_event();
    command(&mut c, 3);
    c.occurrence(Event::Horizontal);
    c.occurrence(Event::Vertical);
    c.occurrence(Event::Reset);
    for (source, address, level, vector) in [
        (Source::Reset, 0x20004014, 14, 71),
        (Source::Vertical, 0x20004016, 12, 70),
        (Source::Horizontal, 0x20004018, 10, 69),
        (Source::Command, 0x2000401a, 8, 68),
        (Source::Pwm, 0x2000401c, 6, 67),
    ] {
        assert_eq!(
            c.highest(0),
            Some((source, Interrupt::Irq { level, vector }))
        );
        clear(&mut c, 0, address);
        assert_eq!(c.highest(1).unwrap().0, Source::Reset);
    }
    assert_eq!(c.highest(0), None);
    assert_eq!(c.history(), 31);
    c.reset();
    assert_eq!(c, Controller::new(config()).unwrap());
    c.occurrence(Event::Reset);
    assert_eq!(
        c.highest(0),
        Some((
            Source::Reset,
            Interrupt::Irq {
                level: 14,
                vector: 71
            }
        ))
    );
    clear(&mut c, 0, 0x20004014);
    assert_eq!(c.highest(1).unwrap().0, Source::Reset);
    c.reset();
    command(&mut c, 1);
    c.accepted[0] = Some(Source::Command);
    clear(&mut c, 0, 0x2000401a);
    c.pending[1] = true;
    assert_eq!(c.highest(0), None);
    roundtrip(&c, digest);
    for (offset, value) in [
        (0, 2),
        (1, 0),
        (2, 0),
        (3, 0),
        (4, 0x80),
        (5, 0x10),
        (6, 0x20),
        (7, 4),
        (8, 0),
        (9, 2),
        (10, 2),
        (11, 3),
        (12, 4),
    ] {
        let mut data = bytes(&c);
        data[offset] = value;
        assert!(restore(&data).is_err(), "codec offset {offset}");
    }
    assert!(restore(&bytes(&c)[..12]).is_err());
    let mut forged = c.clone();
    forged.accepted[0] = Some(Source::Pwm);
    assert!(forged.validate().is_err());
    assert!(
        Controller::new(Config {
            unused_sh2_mask: 0x80,
            ..config()
        })
        .is_err()
    );
    assert!(
        Controller::new(Config {
            unused_main_command: 1,
            ..config()
        })
        .is_err()
    );
}

fn rejected(digest: &mut Sha256) {
    let mut c = Controller::new(config()).unwrap();
    command(&mut c, 3);
    for req in [
        request(0x20004001, Width::Byte, Some(0xa1)),
        request(0x20004001, Width::Byte, Some(1)),
        request(0x20004001, Width::Byte, Some(0x120)),
        request(0x20004001, Width::Word, Some(0x20)),
        request(0x20004004, Width::Word, Some(0)),
    ] {
        let before = c.clone();
        assert_eq!(c.access_mask(0, req), Err(BusError::InterruptUnavailable));
        assert_eq!(c, before);
    }
    for req in [
        request(0x2000401a, Width::Byte, Some(0)),
        request(0x2000401a, Width::Long, Some(0)),
        request(0x2000401a, Width::Word, None),
        Request {
            kind: AccessKind::Fetch,
            ..request(0x2000401a, Width::Word, Some(0))
        },
    ] {
        let before = c.clone();
        assert!(c.access_clear(0, req).is_err());
        assert_eq!(c, before);
    }
    for req in [
        request(0xa15102, Width::Word, Some(0x10000)),
        request(0xa15103, Width::Byte, Some(0x151)),
        request(0xa15102, Width::Long, None),
        Request {
            kind: AccessKind::Fetch,
            ..request(0xa15103, Width::Byte, None)
        },
    ] {
        let before = c.clone();
        assert!(c.access_command(req).is_err());
        assert_eq!(c, before);
    }
    assert!(!Controller::owns_request(request(
        0x20004004,
        Width::Word,
        Some(0)
    )));
    assert_eq!(
        c.access_mask(0, request(0x20004001, Width::Byte, None))
            .unwrap(),
        0x20
    );
    roundtrip(&c, digest);
}

fn pwm_events(digest: &mut Sha256) {
    let policy = PwmPolicy::FunctionalFifoDestinationRestartPhase { status_unused: 0 };
    let mut pwm = Pwm::new(policy).unwrap();
    pwm_write(&mut pwm, 2, 5);
    pwm_write(&mut pwm, 0, 0x201);
    pwm_write(&mut pwm, 4, 5);
    pwm_write(&mut pwm, 6, 9);
    assert!(!pwm.advance_event(4));
    assert_eq!(pwm.snapshot().effective_widths, [4, 8]);
    assert_eq!(pwm.snapshot().queued, [0, 0]);
    for (mode, expected) in [
        (0, [0, 0]),
        (1, [4, 0]),
        (2, [0, 4]),
        (4, [0, 8]),
        (5, [4, 8]),
        (8, [8, 0]),
        (10, [8, 4]),
    ] {
        pwm_write(&mut pwm, 0, 0x200 | mode);
        assert_eq!(pwm.snapshot().output_widths, expected);
    }
    for value in [3, 6, 9, 12, 0x85] {
        let before = pwm.clone();
        assert!(
            pwm.access(request(0x20004030, Width::Word, Some(value)))
                .is_err()
        );
        assert_eq!(pwm, before);
    }
    pwm_write(&mut pwm, 4, 17);
    pwm_write(&mut pwm, 6, 33);
    pwm_write(&mut pwm, 0, 0);
    let before = pwm.clone();
    assert!(!pwm.advance_event(u64::MAX));
    assert_eq!(pwm, before);
    pwm_write(&mut pwm, 0, 0x208);
    assert!(!pwm.advance_event(4));
    assert_eq!(pwm.snapshot().effective_widths, [16, 32]);
    assert_eq!(pwm.snapshot().output_widths, [32, 0]);
    pwm_write(&mut pwm, 2, 5);
    let mut c = Controller::new(config()).unwrap();
    mask(&mut c, 0, 1);
    assert!(!pwm.advance_event(7));
    assert!(pwm.advance_event(1));
    c.pwm_event();
    assert_eq!(c.highest(0).unwrap().0, Source::Pwm);
    clear(&mut c, 0, 0x2000401c);
    assert!(pwm.source_history());
    assert!(!pwm.advance_event(7));
    assert_eq!(c.highest(0), None);
    let mut copy = Pwm::read_state(&mut StateReader::new(&pwm_bytes(&pwm)), policy).unwrap();
    let mut restored = roundtrip(&c, digest);
    assert!(pwm.advance_event(1));
    c.pwm_event();
    assert!(copy.advance_event(1));
    restored.pwm_event();
    assert_eq!(pwm, copy);
    assert_eq!(c, restored);
    assert_eq!(c.highest(0).unwrap().0, Source::Pwm);
    assert_eq!(c.history(), 1);
    assert!(pwm.source_history());
    digest.update(pwm_bytes(&pwm));
}

fn command_payload_bits() {
    for unused in [0, 0xa550, 0xfffc] {
        let config = Config {
            unused_main_command: unused,
            ..config()
        };
        for payload in [0xfffd, 0xaaaa, 0xffff, 0] {
            let mut c = Controller::new(config).unwrap();
            assert_eq!(
                c.access_command(request(0xa15102, Width::Word, Some(payload))),
                Ok(0)
            );
            assert_eq!(
                status(&mut c, 0xa15102, Width::Word),
                u32::from(unused) | (payload & 3)
            );
            let before = c.clone();
            for byte in [0, 2, 0xff] {
                assert_eq!(
                    c.access_command(request(0xa15102, Width::Byte, Some(byte))),
                    Ok(0)
                );
                assert_eq!(c, before);
            }
        }
        for payload in [0xfc, 0xfd, 0xfe, 0xff, 0] {
            let mut c = Controller::new(config).unwrap();
            c.access_command(request(0xa15103, Width::Byte, Some(payload)))
                .unwrap();
            assert_eq!(
                status(&mut c, 0xa15102, Width::Word),
                u32::from(unused) | (payload & 3)
            );
        }
        let mut c = Controller::new(config).unwrap();
        c.access_command(request(0xa15103, Width::Byte, Some(0xff)))
            .unwrap();
        let before = c.clone();
        c.access_command(request(0xa15103, Width::Byte, Some(0xfc)))
            .unwrap();
        assert_eq!(c, before);
        clear(&mut c, 0, 0x2000401a);
        assert_eq!(status(&mut c, 0xa15102, Width::Word), u32::from(unused) | 2);
    }
}

pub(in crate::x32) fn contract(digest: &mut Sha256) {
    command_payload_bits();
    ownership_tests::contract(digest);
    masks_commands(digest);
    priority_codec(digest);
    rejected(digest);
    pwm_events(digest);
}
