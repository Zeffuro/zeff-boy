use super::*;
mod owner;

fn request(offset: u32, write: Option<u32>) -> Request {
    Request {
        address: 0xffffff00 + offset,
        width: Width::Long,
        kind: AccessKind::Data,
        write,
    }
}

fn retire(unit: &mut Division) {
    unit.finish_step(Step::Instruction {
        opcode: 9,
        minimum_cycles: 1,
    });
}

fn write(unit: &mut Division, offset: u32, value: u32) {
    assert_eq!(
        unit.access(request(offset, Some(value)), false),
        Ok(Some(0))
    );
    retire(unit);
}

fn rejected(unit: &mut Division, request: Request, error: BusError) {
    let before = unit.clone();
    assert_eq!(unit.access(request, false), Err(error));
    assert_eq!(*unit, before);
}

fn arithmetic() {
    for (n, d, q, r) in [
        (17_i64, 3_i32, 5_i32, 2_i32),
        (-17, 3, -5, -2),
        (17, -3, -5, 2),
        (-17, -3, 5, -2),
        (i64::from(i32::MIN), 1, i32::MIN, 0),
        (i64::from(i32::MIN), i32::MIN, 1, 0),
        (i64::from(i32::MAX), 1, i32::MAX, 0),
        (0x100000001, 3, 1431655765, 2),
        (-0x100000001, 3, -1431655765, -2),
        (-4294967294, -2, i32::MAX, 0),
    ] {
        assert_eq!(Division::divide(n, d as u32), Ok((q as u32, r as u32)));
    }
    for (n, d) in [
        (0_i64, 0_i32),
        (7, 0),
        (-7, 0),
        (i64::from(i32::MIN), -1),
        (i64::MAX, 1),
        (i64::MIN, -1),
        (-4294967295, -2),
    ] {
        assert_eq!(
            Division::divide(n, d as u32),
            Err(BusError::DivisionOverflowUnavailable)
        );
    }
}

fn normal(wide: bool) {
    let mut unit = Division::default();
    write(&mut unit, 0, 3);
    let n = if wide { -0x100000001_i64 } else { -17 };
    if wide {
        write(&mut unit, 16, (n >> 32) as u32);
    }
    let low = if wide { 20 } else { 4 };
    write(&mut unit, low, n as u32);
    assert_eq!(unit.remaining, 39);
    retire(&mut unit);
    let read = request(20, None);
    assert_eq!(unit.access(read, false), Ok(None));
    unit.validate(Some(read), 0).unwrap();
    for _ in 0..8 {
        let before = unit.clone();
        assert_eq!(unit.access(read, true), Ok(None));
        assert_eq!(unit, before);
    }
    unit.advance(38);
    assert_eq!(unit.remaining, 1);
    assert_eq!(unit.access(read, true), Ok(None));
    unit.advance(0);
    assert_eq!(unit.access(read, true), Ok(None));
    unit.advance(1);
    unit.validate(Some(read), 39).unwrap();
    assert_eq!(unit.access(read, true), Ok(Some((n / 3) as u32)));
    retire(&mut unit);
    assert_eq!(
        unit.access(request(16, None), false),
        Ok(Some((n % 3) as u32))
    );
    retire(&mut unit);
    if wide {
        rejected(&mut unit, request(4, None), BusError::DivisionUninitialized);
    } else {
        assert_eq!(
            unit.access(request(4, None), false),
            Ok(Some((n / 3) as u32))
        );
    }
    unit.validate(None, 39).unwrap();
}

fn registers() {
    let mut unit = Division::default();
    assert_eq!(unit.access(request(8, None), false), Ok(Some(0)));
    for offset in [0, 4, 12, 16, 20, 24, 28] {
        rejected(
            &mut unit,
            request(offset, None),
            BusError::DivisionUninitialized,
        );
    }
    for offset in [32, 60] {
        rejected(
            &mut unit,
            request(offset, None),
            BusError::DivisionRegisterUnavailable(0xffffff00 + offset),
        );
    }
    for offset in [24, 28] {
        rejected(
            &mut unit,
            request(offset, Some(0)),
            BusError::DivisionRegisterUnavailable(0xffffff00 + offset),
        );
    }
    for (offset, width, kind) in [
        (0, Width::Byte, AccessKind::Data),
        (4, Width::Word, AccessKind::Data),
        (1, Width::Long, AccessKind::Data),
        (8, Width::Byte, AccessKind::Data),
        (0, Width::Long, AccessKind::Stack),
        (0, Width::Long, AccessKind::Fetch),
    ] {
        rejected(
            &mut unit,
            Request {
                width,
                kind,
                ..request(offset, Some(1))
            },
            BusError::DivisionWidthUnavailable,
        );
    }
    for offset in [24, 28] {
        for (width, kind) in [
            (Width::Byte, AccessKind::Data),
            (Width::Word, AccessKind::Data),
            (Width::Long, AccessKind::Fetch),
            (Width::Long, AccessKind::Stack),
        ] {
            rejected(
                &mut unit,
                Request {
                    width,
                    kind,
                    ..request(offset, None)
                },
                BusError::DivisionWidthUnavailable,
            );
        }
    }
    rejected(
        &mut unit,
        request(8, Some(2)),
        BusError::DivisionInterruptUnavailable,
    );
    rejected(
        &mut unit,
        request(12, Some(128)),
        BusError::DivisionVectorUnavailable,
    );
    rejected(
        &mut unit,
        request(4, Some(7)),
        BusError::DivisionUninitialized,
    );
    write(&mut unit, 0, 0);
    rejected(
        &mut unit,
        request(4, Some(7)),
        BusError::DivisionOverflowUnavailable,
    );
    write(&mut unit, 0, u32::MAX);
    rejected(
        &mut unit,
        request(4, Some(0x80000000)),
        BusError::DivisionOverflowUnavailable,
    );
    write(&mut unit, 0, 0xfffffffe);
    write(&mut unit, 16, u32::MAX);
    rejected(
        &mut unit,
        request(20, Some(1)),
        BusError::DivisionOverflowUnavailable,
    );
    write(&mut unit, 8, 0xfffffffd);
    retire(&mut unit);
    assert_eq!(unit.access(request(8, None), false), Ok(Some(1)));
    let upper = Request {
        width: Width::Word,
        ..request(12, Some(0xffff))
    };
    assert_eq!(unit.access(upper, false), Ok(Some(0)));
    retire(&mut unit);
    retire(&mut unit);
    assert_eq!(
        unit.access(
            Request {
                write: None,
                ..upper
            },
            false
        ),
        Ok(Some(0))
    );
    rejected(
        &mut unit,
        request(12, None),
        BusError::DivisionUninitialized,
    );
    let lower = Request {
        width: Width::Word,
        ..request(14, Some(0x5a))
    };
    assert_eq!(unit.access(lower, false), Ok(Some(0)));
    retire(&mut unit);
    retire(&mut unit);
    assert_eq!(unit.access(request(12, None), false), Ok(Some(0x5a)));
    let lower_control = Request {
        width: Width::Word,
        ..request(10, Some(0))
    };
    assert_eq!(unit.access(lower_control, false), Ok(Some(0)));
    retire(&mut unit);
    retire(&mut unit);
    assert_eq!(unit.access(request(8, None), false), Ok(Some(0)));
}

fn interlocks() {
    let mut unit = Division::default();
    write(&mut unit, 0, 3);
    let read = request(0, None);
    unit.advance(100);
    assert_eq!(unit.access(read, false), Ok(None));
    assert_eq!(unit.read_delay, 1);
    for _ in 0..3 {
        let before = unit.clone();
        assert_eq!(unit.access(read, true), Ok(None));
        unit.advance(0);
        assert_eq!(unit, before);
    }
    unit.advance(1);
    assert_eq!(unit.access(read, true), Ok(Some(3)));
    retire(&mut unit);
    write(&mut unit, 4, 17);
    rejected(
        &mut unit,
        request(0, Some(7)),
        BusError::DivisionSequenceUnavailable,
    );
    unit.advance(38);
    rejected(
        &mut unit,
        request(8, Some(0)),
        BusError::DivisionSequenceUnavailable,
    );
    let read = request(4, None);
    assert_eq!(unit.access(read, false), Ok(None));
    unit.advance(1);
    assert_eq!(unit.access(read, true), Ok(Some(5)));
    retire(&mut unit);
    write(&mut unit, 4, 19);
    retire(&mut unit);
    let write = request(0, Some(7));
    assert_eq!(unit.access(write, false), Ok(None));
    for _ in 0..3 {
        assert_eq!(unit.access(write, true), Ok(None));
        assert_eq!(unit.divisor, 3);
    }
    unit.advance(39);
    assert_eq!(unit.access(write, true), Ok(Some(0)));
    retire(&mut unit);
    assert_eq!(unit.divisor, 7);
    assert_eq!(unit.dividend, 6);
    assert_eq!(unit.high, 1);
}

fn shadows(wide: bool) {
    let mut unit = Division::default();
    write(&mut unit, 0, 3);
    if wide {
        write(&mut unit, 16, u32::MAX);
    }
    write(&mut unit, if wide { 20 } else { 4 }, (-17_i32) as u32);
    let read = request(28, None);
    assert_eq!(unit.access(read, false), Ok(None));
    assert!(!unit.shadow_known);
    assert_eq!(unit.shadow, [0; 2]);
    unit.validate(Some(read), 0).unwrap();
    for ticks in [0, 38, 0] {
        unit.advance(ticks);
        let before = unit.clone();
        assert_eq!(unit.access(read, true), Ok(None));
        assert_eq!(unit, before);
        assert!(!unit.shadow_known);
    }
    unit.advance(1);
    unit.validate(Some(read), 39).unwrap();
    assert_eq!(unit.access(read, true), Ok(Some((-5_i32) as u32)));
    retire(&mut unit);
    assert_eq!(
        unit.access(request(24, None), false),
        Ok(Some((-2_i32) as u32))
    );
    retire(&mut unit);
    write(&mut unit, 0, 7);
    write(&mut unit, 16, 123);
    let shadow = unit.shadow;
    assert_eq!(shadow, [(-2_i32) as u32, (-5_i32) as u32]);
    let read = request(24, None);
    assert_eq!(unit.access(read, false), Ok(None));
    assert_eq!(unit.read_delay, 1);
    unit.advance(0);
    assert_eq!(unit.access(read, true), Ok(None));
    unit.advance(1);
    assert_eq!(unit.access(read, true), Ok(Some(shadow[0])));
    retire(&mut unit);
    write(&mut unit, 4, 20);
    assert_eq!(unit.shadow, shadow);
    let read = request(28, None);
    assert_eq!(unit.access(read, false), Ok(None));
    unit.advance(38);
    assert_eq!(unit.shadow, shadow);
    assert_eq!(unit.access(read, true), Ok(None));
    unit.advance(1);
    assert_eq!(unit.access(read, true), Ok(Some(2)));
    assert_eq!(unit.shadow, [6, 2]);
    unit.validate(None, 79).unwrap();
}

pub(in crate::x32) fn contract() {
    arithmetic();
    normal(false);
    normal(true);
    registers();
    shadows(false);
    shadows(true);
    interlocks();
    owner::contract();
}
