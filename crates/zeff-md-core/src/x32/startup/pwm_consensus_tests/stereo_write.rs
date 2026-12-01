use super::*;

fn fifo_contract() {
    for left in 0..=3 {
        for right in 0..=3 {
            let mut packed = pwm::Pwm::new(policy()).unwrap();
            for (address, value) in [(0x20004030, 0x105), (0x20004032, 10), (0x20004038, 7)] {
                packed
                    .access(request(address, Width::Word, Some(value)))
                    .unwrap();
            }
            packed.advance(44);
            for (count, address) in [(left, 0x20004034), (right, 0x20004036)] {
                for sample in 0..count {
                    packed
                        .access(request(address, Width::Word, Some(0x100 + sample)))
                        .unwrap();
                }
            }
            for value in [0x02e102e1, 0x01230abc, 0, 0x0fff0fff] {
                let mut actual = packed.clone();
                let mut words = packed.clone();
                let before = actual.snapshot();
                let operation = request(0x20004034, Width::Long, Some(value));
                assert!(actual.ready(operation));
                assert_eq!(actual.access(operation), Ok(0));
                words
                    .access(request(0x20004034, Width::Word, Some(value >> 16)))
                    .unwrap();
                words
                    .access(request(0x20004036, Width::Word, Some(value & 0xffff)))
                    .unwrap();
                assert_eq!(actual, words);
                let mut after = actual.snapshot();
                assert_eq!(
                    after.queued,
                    [(left + 1).min(3) as u8, (right + 1).min(3) as u8]
                );
                after.queued = before.queued;
                assert_eq!(after, before);
                for clocks in [0, 1, 8, 9, 27] {
                    actual.advance(clocks);
                    words.advance(clocks);
                    assert_eq!(actual, words);
                }
            }
        }
    }
    let mut target = pwm::Pwm::new(policy()).unwrap();
    for (address, width, value) in [
        (0x20004034, Width::Long, Some(0x01231000)),
        (0x20004034, Width::Long, Some(0x10000123)),
        (0x20004034, Width::Long, None),
        (0x20004030, Width::Long, Some(0x00050002)),
        (0x20004032, Width::Long, Some(0x00020123)),
        (0x20004035, Width::Long, Some(0)),
        (0x20004036, Width::Long, Some(0)),
        (0x20004038, Width::Long, Some(0)),
        (0x2000403a, Width::Long, Some(0)),
        (0x00004034, Width::Long, Some(0)),
        (0x20004034, Width::Byte, Some(0)),
        (0x20004035, Width::Word, Some(0)),
    ] {
        let before = target.clone();
        assert_eq!(
            target.access(request(address, width, value)),
            Err(BusError::PwmProfileUnavailable)
        );
        assert_eq!(target, before);
    }
    let operation = request(0x20004034, Width::Long, Some(0x02e102e1));
    let before = target.clone();
    assert_eq!(
        target.access(Request {
            kind: AccessKind::Fetch,
            ..operation
        }),
        Err(BusError::PwmProfileUnavailable)
    );
    assert_eq!(target, before);
    for legacy in [
        pwm::Policy::RestartPhaseOnProgramming { status_unused: 0 },
        pwm::Policy::FunctionalFifoDestinationRestartPhase { status_unused: 0 },
    ] {
        let mut target = pwm::Pwm::new(legacy).unwrap();
        let before = target.clone();
        assert_eq!(
            target.access(operation),
            Err(BusError::PwmProfileUnavailable)
        );
        assert_eq!(target, before);
    }
}

fn owner_contract(role: Processor, operation: Request) {
    let mut model = fresh(operation);
    let before = model.pwm_snapshot().unwrap();
    {
        let mut port = tests::port(&mut model, role.index(), false);
        assert_eq!(
            port.begin(operation),
            Reply::Pending {
                token: 1,
                wait_ticks: 0
            }
        );
        assert!(!port.inner.inner.inner.granted);
    }
    assert_eq!(model.pwm_snapshot().unwrap(), before);
    assert_eq!(model.pending[role.index()], Some(operation));
    for (changed, token) in [
        (operation, 2),
        (
            Request {
                address: 0x20004036,
                ..operation
            },
            1,
        ),
        (
            Request {
                width: Width::Word,
                ..operation
            },
            1,
        ),
        (
            Request {
                write: Some(0),
                ..operation
            },
            1,
        ),
    ] {
        let before = model.clone();
        let mut port = tests::port(&mut model, role.index(), true);
        assert_eq!(
            port.poll(changed, token),
            Reply::Fault(BusError::InvalidContinuation)
        );
        assert!(port.inner.inner.inner.granted);
        assert_eq!(model, before);
    }
    {
        let mut port = tests::port(&mut model, role.index(), true);
        assert_eq!(port.poll(operation, 1), Reply::Ready(0));
        assert!(!port.inner.inner.inner.granted);
        let before = port.startup.pwm.clone();
        assert_eq!(
            port.begin(operation),
            Reply::Pending {
                token: 1,
                wait_ticks: 0
            }
        );
        assert_eq!(port.startup.pwm, before);
    }
    assert_eq!(model.pwm_snapshot().unwrap().queued, [1, 1]);
    let mut invalid = fresh(operation);
    let before = invalid.clone();
    {
        let mut port = tests::port(&mut invalid, role.index(), true);
        assert_eq!(
            port.begin(Request {
                write: Some(0x01231000),
                ..operation
            }),
            Reply::Fault(BusError::PwmProfileUnavailable)
        );
        assert!(port.inner.inner.inner.granted);
    }
    assert_eq!(invalid, before);
}

pub(super) fn contract() {
    fifo_contract();
    for role in [Processor::Master, Processor::Slave] {
        for value in [0x02e102e1, 0x01230abc] {
            let operation = request(0x20004034, Width::Long, Some(value));
            owner_contract(role, operation);
            let mut model = fresh(operation);
            for _ in 0..3 {
                tests::retire(&mut model, role);
            }
            assert_eq!(
                tests::pending(&mut model, role, operation.address),
                operation
            );
            let before = model.clone();
            model.advance(role, false).unwrap();
            assert_eq!(model, before);
            futures(&model, operation, role);
            let mut copy = restored(&model, operation);
            let before = copy.pwm_snapshot().unwrap();
            tests::retire(&mut copy, role);
            let mut after = copy.pwm_snapshot().unwrap();
            assert_eq!(after.queued, [1, 1]);
            after.queued = before.queued;
            assert_eq!(after, before);
            let mut words = model.startup.as_ref().unwrap().pwm.clone().unwrap();
            words
                .access(request(0x20004034, Width::Word, Some(value >> 16)))
                .unwrap();
            words
                .access(request(0x20004036, Width::Word, Some(value & 0xffff)))
                .unwrap();
            assert_eq!(copy.startup.as_ref().unwrap().pwm.as_ref().unwrap(), &words);
            futures(&copy, operation, role);
        }
    }
}
