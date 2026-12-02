use super::*;
use crate::x32::{InstructionModel, Processor, SDRAM_BYTES, ServiceError};
use zeff_sh2::bus::{Bus, Reply};
use zeff_sh2::{Fault, ResetKind};

fn boot(divisor: i32, following: &[u16]) -> (Vec<u8>, u32) {
    let mut image = vec![0; 0x400];
    for (at, value) in [
        (0, 0x100_u32),
        (4, 0x2603fff0),
        (8, 0x100),
        (12, 0x2603fff0),
    ] {
        image[at..at + 4].copy_from_slice(&value.to_be_bytes());
    }
    let words = [0xd17f_u16, 0xd080, 0x2102, 0xd280, 0xe0ef, 0x2202];
    let start = 0x10a;
    let mut code = words.to_vec();
    code.extend_from_slice(following);
    code.extend([0xaffe, 9]);
    for (i, op) in code.into_iter().enumerate() {
        image[0x100 + i * 2..0x102 + i * 2].copy_from_slice(&op.to_be_bytes());
    }
    for (at, value) in [
        (0x300, 0xffffff00_u32),
        (0x304, divisor as u32),
        (0x308, 0xffffff04),
    ] {
        image[at..at + 4].copy_from_slice(&value.to_be_bytes());
    }
    (image, start)
}

fn fresh(following: &[u16]) -> InstructionModel {
    let mut model = InstructionModel::new(
        boot(3, following).0,
        boot(-3, following).0,
        vec![0; SDRAM_BYTES],
        [0; 16],
    )
    .unwrap();
    model.enable_cache().unwrap();
    model.enable_initialization().unwrap();
    model
}

fn unit(model: &InstructionModel, role: Processor) -> &Division {
    &model.initialization.as_ref().unwrap().division[role.index()]
}

fn retire(model: &mut InstructionModel, role: Processor) -> Step {
    for _ in 0..16 {
        let step = model.advance(role, true).unwrap();
        if !matches!(step, Step::Waiting { .. }) {
            return step;
        }
    }
    panic!("bounded DIVU setup");
}

fn start(model: &mut InstructionModel, role: Processor) {
    assert_eq!(retire(model, role), Step::Reset(ResetKind::PowerOn));
    for _ in 0..6 {
        assert!(matches!(retire(model, role), Step::Instruction { .. }));
    }
    assert_eq!(unit(model, role).remaining, 39);
}

fn wait_for_division(model: &mut InstructionModel, role: Processor) {
    for _ in 0..8 {
        assert!(matches!(
            model.advance(role, true),
            Ok(Step::Waiting { .. })
        ));
        if unit(model, role).pending {
            return;
        }
    }
    panic!("DIVU pending access");
}

fn future(model: &InstructionModel, following: &[u16]) {
    let bytes = model.encode_state().unwrap();
    let mut copy = fresh(following);
    copy.decode_state(&bytes).unwrap();
    assert_eq!(copy, *model);
    let mut expected = model.clone();
    for ticks in [0, 1, 7, 30, 0, 1, 40] {
        copy.advance_initialization_clocks(ticks).unwrap();
        expected.advance_initialization_clocks(ticks).unwrap();
        for role in [Processor::Master, Processor::Slave] {
            assert_eq!(
                copy.advance(role, ticks != 0),
                expected.advance(role, ticks != 0)
            );
        }
        assert_eq!(copy, expected);
        assert_eq!(
            copy.encode_state().unwrap(),
            expected.encode_state().unwrap()
        );
    }
}

fn codec(model: &InstructionModel, following: &[u16]) {
    let bytes = model.encode_state().unwrap();
    let at = bytes.windows(8).position(|w| w == b"X32DIV01").unwrap();
    let mut target = model.clone();
    for end in [at + 1, at + 8, bytes.len() - 1] {
        assert!(target.decode_state(&bytes[..end]).is_err());
        assert_eq!(target, *model);
    }
    for offset in [0, 8 + 18, 8 + 19, 8 + 21, 8 + 22, 8 + 24] {
        let mut changed = bytes.clone();
        changed[at + offset] = 0xff;
        assert!(target.decode_state(&changed).is_err());
        assert_eq!(target, *model);
    }
    let mut appended = bytes.clone();
    appended.push(0);
    assert!(target.decode_state(&appended).is_err());
    assert_eq!(target, *model);
    let clean = fresh(following);
    let old = clean.encode_state().unwrap();
    assert!(!old.windows(8).any(|w| w == b"X32DIV01"));
    target.decode_state(&old).unwrap();
    assert_eq!(target, clean);
    assert_eq!(target.encode_state().unwrap(), old);
}

fn continuation_shape(model: &mut InstructionModel) {
    let before = model.clone();
    let request = model.pending[0].unwrap();
    let mut port = crate::x32::initialization::Port {
        inner: crate::x32::cache::Port {
            sdram_write_through: false,
            rom_rv: false,
            boot: &model.boot[0],
            cartridge: &[],
            save: None,
            binding: model.bindings[0],
            sdram: &mut model.sdram,
            communication: &mut model.communication,
            pending: &mut model.pending[0],
            cache: &mut model.cache.as_mut().unwrap()[0],
            granted: false,
        },
        controller: model.initialization.as_mut().unwrap(),
        processor: 0,
    };
    assert_eq!(
        port.poll(request, 2),
        Reply::Fault(BusError::InvalidContinuation)
    );
    assert_eq!(
        port.poll(
            Request {
                address: request.address + 4,
                ..request
            },
            1
        ),
        Reply::Fault(BusError::InvalidContinuation)
    );
    assert_eq!(*model, before);
}

fn normal() {
    let following = [9, 0x6322];
    let mut model = fresh(&following);
    start(&mut model, Processor::Master);
    future(&model, &following);
    model.advance_initialization_clocks(7).unwrap();
    start(&mut model, Processor::Slave);
    assert_eq!(unit(&model, Processor::Master).remaining, 32);
    for role in [Processor::Master, Processor::Slave] {
        retire(&mut model, role);
        wait_for_division(&mut model, role);
    }
    future(&model, &following);
    codec(&model, &following);
    continuation_shape(&mut model);
    for _ in 0..4 {
        let before = model.clone();
        for role in [Processor::Master, Processor::Slave] {
            assert!(matches!(
                model.advance(role, false),
                Ok(Step::Waiting { .. })
            ));
        }
        assert_eq!(model, before);
    }
    model.advance_initialization_clocks(31).unwrap();
    assert_eq!(unit(&model, Processor::Master).remaining, 1);
    assert_eq!(unit(&model, Processor::Slave).remaining, 8);
    future(&model, &following);
    model.advance_initialization_clocks(1).unwrap();
    future(&model, &following);
    assert!(matches!(
        model.advance(Processor::Master, false),
        Ok(Step::Instruction { .. })
    ));
    assert_eq!(model.registers(Processor::Master).r[3], (-5_i32) as u32);
    assert!(matches!(
        model.advance(Processor::Slave, false),
        Ok(Step::Waiting { .. })
    ));
    model.advance_initialization_clocks(7).unwrap();
    assert!(matches!(
        model.advance(Processor::Slave, false),
        Ok(Step::Instruction { .. })
    ));
    assert_eq!(model.registers(Processor::Slave).r[3], 5);
    assert_eq!(unit(&model, Processor::Master).high, (-2_i32) as u32);
    assert_eq!(unit(&model, Processor::Slave).high, (-2_i32) as u32);
    model.reset_synthetic();
    assert_eq!(unit(&model, Processor::Master), &Division::default());
    assert_eq!(unit(&model, Processor::Slave), &Division::default());
    assert!(
        !model
            .encode_state()
            .unwrap()
            .windows(8)
            .any(|w| w == b"X32DIV01")
    );
}

fn adjacency() {
    let mut model = fresh(&[0x2102]);
    start(&mut model, Processor::Master);
    model.advance_initialization_clocks(100).unwrap();
    let before = unit(&model, Processor::Master).clone();
    let error = (0..8)
        .find_map(|_| model.advance(Processor::Master, true).err())
        .unwrap();
    assert!(matches!(
        error,
        ServiceError::Cpu(Fault::Bus {
            source: BusError::DivisionSequenceUnavailable,
            ..
        })
    ));
    assert_eq!(unit(&model, Processor::Master), &before);
    let following = [9, 0x2102];
    let mut model = fresh(&following);
    start(&mut model, Processor::Master);
    retire(&mut model, Processor::Master);
    wait_for_division(&mut model, Processor::Master);
    future(&model, &following);
    assert_eq!(unit(&model, Processor::Master).divisor, 3);
    model.advance_initialization_clocks(39).unwrap();
    assert!(matches!(
        model.advance(Processor::Master, false),
        Ok(Step::Instruction { .. })
    ));
    assert_eq!(unit(&model, Processor::Master).divisor, (-17_i32) as u32);
    assert_eq!(unit(&model, Processor::Master).dividend, (-5_i32) as u32);
}

fn read_interlock() {
    let (mut image, _) = boot(3, &[]);
    for (at, opcode) in [(0x106, 0x6312_u16), (0x108, 0xaffe), (0x10a, 9)] {
        image[at..at + 2].copy_from_slice(&opcode.to_be_bytes());
    }
    let mut model =
        InstructionModel::new(image.clone(), image, vec![0; SDRAM_BYTES], [0; 16]).unwrap();
    model.enable_cache().unwrap();
    model.enable_initialization().unwrap();
    let factory = model.clone();
    for _ in 0..4 {
        retire(&mut model, Processor::Master);
    }
    model.advance_initialization_clocks(100).unwrap();
    wait_for_division(&mut model, Processor::Master);
    assert_eq!(unit(&model, Processor::Master).remaining, 0);
    assert_eq!(unit(&model, Processor::Master).read_delay, 1);
    let state = model.encode_state().unwrap();
    let mut copy = factory;
    copy.decode_state(&state).unwrap();
    for _ in 0..3 {
        let before = model.clone();
        assert_eq!(
            model.advance(Processor::Master, false),
            copy.advance(Processor::Master, false)
        );
        model.advance_initialization_clocks(0).unwrap();
        assert_eq!(model, before);
        assert_eq!(model, copy);
    }
    model.advance_initialization_clocks(1).unwrap();
    copy.advance_initialization_clocks(1).unwrap();
    assert_eq!(
        model.advance(Processor::Master, false),
        copy.advance(Processor::Master, false)
    );
    assert_eq!(model, copy);
    assert_eq!(model.registers(Processor::Master).r[3], 3);
}

fn shadows() {
    let following = [
        9, 0x7218, 0x6322, 0xe07b, 0x2102, 0x72f4, 0x2202, 0x7208, 0x6422, 0x7204, 0x6522,
    ];
    let mut model = fresh(&following);
    for role in [Processor::Master, Processor::Slave] {
        start(&mut model, role);
        retire(&mut model, role);
        retire(&mut model, role);
        wait_for_division(&mut model, role);
        assert_eq!(model.pending[role.index()].unwrap().address, 0xffffff1c);
    }
    future(&model, &following);
    let busy = model.encode_state().unwrap();
    assert!(!busy.windows(8).any(|w| w == b"X32DSH01"));
    model.advance_initialization_clocks(38).unwrap();
    for role in [Processor::Master, Processor::Slave] {
        assert!(!unit(&model, role).shadow_known);
        assert!(matches!(
            model.advance(role, false),
            Ok(Step::Waiting { .. })
        ));
    }
    model.advance_initialization_clocks(1).unwrap();
    future(&model, &following);
    let completed_pending = model.encode_state().unwrap();
    let at = completed_pending
        .windows(8)
        .position(|w| w == b"X32DSH01")
        .unwrap();
    let mut target = model.clone();
    assert!(target.decode_state(&completed_pending[..at]).is_err());
    assert_eq!(target, model);
    for role in [Processor::Master, Processor::Slave] {
        assert!(matches!(
            model.advance(role, false),
            Ok(Step::Instruction { .. })
        ));
    }
    future(&model, &following);
    let bytes = model.encode_state().unwrap();
    let at = bytes.windows(8).position(|w| w == b"X32DSH01").unwrap();
    let old = &bytes[..at];
    let mut legacy = model.clone();
    legacy.decode_state(old).unwrap();
    assert_eq!(legacy.encode_state().unwrap(), old);
    for role in [Processor::Master, Processor::Slave] {
        assert!(!unit(&legacy, role).shadow_known);
        assert_eq!(unit(&legacy, role).shadow, [0; 2]);
        for offset in [24, 28] {
            assert!(matches!(
                unit(&legacy, role).preflight(request(offset, None)),
                Err(BusError::DivisionUninitialized)
            ));
        }
    }
    let mut target = model.clone();
    for end in [at + 1, at + 8, bytes.len() - 1] {
        assert!(target.decode_state(&bytes[..end]).is_err());
        assert_eq!(target, model);
    }
    for value in [0, 2] {
        let mut invalid = bytes.clone();
        invalid[at + 8] = value;
        assert!(target.decode_state(&invalid).is_err());
        assert_eq!(target, model);
    }
    let mut redundant = bytes.clone();
    redundant[at + 8..].fill(0);
    assert!(target.decode_state(&redundant).is_err());
    assert_eq!(target, model);
    target.decode_state(&busy).unwrap();
    assert!(
        target
            .initialization
            .as_ref()
            .unwrap()
            .division
            .iter()
            .all(|u| !u.shadow_known)
    );
    future(&target, &following);
    for role in [Processor::Master, Processor::Slave] {
        for _ in 0..4 {
            retire(&mut model, role);
        }
        assert_eq!(unit(&model, role).divisor, 123);
        assert_eq!(unit(&model, role).high, 123);
        assert_eq!(unit(&model, role).shadow[0], (-2_i32) as u32);
    }
    future(&model, &following);
    for role in [Processor::Master, Processor::Slave] {
        for _ in 0..4 {
            retire(&mut model, role);
        }
        assert_eq!(model.registers(role).r[4], (-2_i32) as u32);
        assert_eq!(model.registers(role).r[5], model.registers(role).r[3]);
    }
    future(&model, &following);
}

pub(super) fn contract() {
    normal();
    shadows();
    adjacency();
    read_interlock();
}
