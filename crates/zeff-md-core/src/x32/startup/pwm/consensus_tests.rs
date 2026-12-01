use super::*;
use sha2::{Digest, Sha256};
use zeff_emu_common::save_state::{StateReader, StateWriter};

fn request(address: u32, width: Width, write: Option<u32>) -> Request {
    Request {
        address,
        width,
        kind: AccessKind::Data,
        write,
    }
}
fn policy() -> Policy {
    Policy::FunctionalConsensusMonoWaitControlBytesRestartPhase {
        status_unused: 0x12ab,
        control_unused: 0xa050,
    }
}
fn bytes(pwm: &Pwm) -> Vec<u8> {
    let mut writer = StateWriter::new();
    pwm.write_state(&mut writer);
    writer.into_bytes()
}
fn write(pwm: &mut Pwm, address: u32, value: u32) {
    pwm.access(request(address, Width::Word, Some(value)))
        .unwrap();
}
pub(in crate::x32) fn contract(digest: &mut Sha256) {
    for left in 0..=3 {
        for right in 0..=3 {
            let mut pwm = Pwm::new(policy()).unwrap();
            for _ in 0..left {
                write(&mut pwm, 0x20004034, 0x100);
            }
            for _ in 0..right {
                write(&mut pwm, 0x20004036, 0x200);
            }
            let flag = |n| match n {
                0 => 0x4000,
                3 => 0x8000,
                _ => 0,
            };
            let consensus = flag(left) == flag(right);
            for width in [Width::Byte, Width::Word] {
                let read = request(0x20004038, width, None);
                let before = pwm.clone();
                assert!(pwm.preflight(read).is_ok());
                assert_eq!(pwm.ready(read), consensus);
                let result = pwm.access(read);
                if consensus {
                    let word = 0x12ab | flag(left);
                    assert_eq!(
                        result.unwrap(),
                        if width == Width::Byte {
                            word >> 8
                        } else {
                            word
                        }
                    );
                } else {
                    assert_eq!(result, Err(BusError::PwmProfileUnavailable));
                }
                assert_eq!(pwm, before);
            }
            let before = pwm.clone();
            assert_eq!(pwm.access(request(0x20004039, Width::Byte, None)), Ok(0xab));
            assert_eq!(pwm, before);
            for (address, flags) in [(0x20004034, flag(left)), (0x20004036, flag(right))] {
                for lane in 0..=1 {
                    let read = request(address + lane, Width::Byte, None);
                    assert!(pwm.ready(read));
                    assert_eq!(
                        pwm.access(read).unwrap(),
                        if lane == 0 {
                            (flags | 0x12ab) >> 8
                        } else {
                            0xab
                        }
                    );
                    assert_eq!(pwm, before);
                }
            }
            let encoded = bytes(&pwm);
            digest.update(&encoded);
            assert_eq!(
                Pwm::read_state(&mut StateReader::new(&encoded), policy()).unwrap(),
                pwm
            );
            for old in [
                Policy::RestartPhaseOnProgramming {
                    status_unused: 0x12ab,
                },
                Policy::FunctionalFifoDestinationRestartPhase {
                    status_unused: 0x12ab,
                },
            ] {
                assert!(Pwm::read_state(&mut StateReader::new(&encoded), old).is_err());
                let mut legacy = Pwm::new(old).unwrap();
                assert!(
                    legacy
                        .access(request(0x20004038, Width::Word, None))
                        .is_err()
                );
                assert!(
                    legacy
                        .access(request(0x20004030, Width::Byte, Some(1)))
                        .is_err()
                );
                assert!(
                    legacy
                        .access(request(0x20004034, Width::Byte, None))
                        .is_err()
                );
                assert!(
                    legacy
                        .access(request(0x20004030, Width::Word, None))
                        .is_err()
                );
            }
        }
    }
    let mut pwm = Pwm::new(policy()).unwrap();
    write(&mut pwm, 0x20004030, 0x305);
    let before = pwm.clone();
    assert_eq!(
        pwm.access(request(0x20004030, Width::Word, None)),
        Ok(0xa355)
    );
    assert_eq!(pwm, before);
    let encoded = bytes(&pwm);
    let wrong = Policy::FunctionalConsensusMonoWaitControlBytesRestartPhase {
        status_unused: 0x12ab,
        control_unused: 0,
    };
    assert!(Pwm::read_state(&mut StateReader::new(&encoded), wrong).is_err());
    let mut bad = encoded.clone();
    bad[3] ^= 0x10;
    assert!(Pwm::read_state(&mut StateReader::new(&bad), policy()).is_err());
    for bit in [0x80, 0x100, 1] {
        assert!(
            Pwm::new(
                Policy::FunctionalConsensusMonoWaitControlBytesRestartPhase {
                    status_unused: 0x12ab,
                    control_unused: bit,
                }
            )
            .is_err()
        );
    }
    write(&mut pwm, 0x20004032, 10);
    write(&mut pwm, 0x20004038, 0x123);
    pwm.advance(44);
    let before = pwm.snapshot();
    pwm.access(request(0x20004030, Width::Byte, Some(1)))
        .unwrap();
    let after = pwm.snapshot();
    assert_eq!(
        (after.control, after.phase, after.interrupt_divider),
        (0x105, 0, 0)
    );
    assert_eq!(after.queued, before.queued);
    assert_eq!(after.effective_widths, before.effective_widths);
    assert_eq!(
        (after.occurrence_history, after.source_history),
        (before.occurrence_history, before.source_history)
    );
    pwm.advance(3);
    let before = pwm.clone();
    pwm.access(request(0x20004030, Width::Byte, Some(1)))
        .unwrap();
    assert_eq!(pwm, before);
    pwm.access(request(0x20004031, Width::Byte, Some(2)))
        .unwrap();
    assert_eq!((pwm.control, pwm.phase, pwm.divider), (0x102, 0, 0));
    for (address, value) in [
        (0x20004030, 0x10),
        (0x20004030, 0x101),
        (0x20004031, 3),
        (0x20004031, 6),
        (0x20004031, 9),
        (0x20004031, 12),
        (0x20004031, 0x85),
        (0x20004031, 0x105),
    ] {
        let before = pwm.clone();
        assert!(
            pwm.access(request(address, Width::Byte, Some(value)))
                .is_err()
        );
        assert_eq!(pwm, before);
    }
    digest.update(bytes(&pwm));
    for bad in [
        request(0x20004030, Width::Byte, None),
        request(0x20004031, Width::Byte, None),
        request(0x20004030, Width::Long, None),
        request(0x20004039, Width::Word, None),
        request(0x20004038, Width::Long, None),
        request(0x00004038, Width::Word, None),
        request(0x20004038, Width::Byte, Some(1)),
        request(0x20004032, Width::Byte, Some(2)),
        Request {
            kind: AccessKind::Fetch,
            ..request(0x20004038, Width::Word, None)
        },
    ] {
        let before = pwm.clone();
        assert!(pwm.access(bad).is_err());
        assert_eq!(pwm, before);
    }
}
