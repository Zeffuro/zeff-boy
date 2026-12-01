use super::*;
use crate::x32::{InstructionModel, Processor, SDRAM_BYTES};
use zeff_sh2::{
    Step,
    bus::{Bus, Reply},
};

fn factory() -> InstructionModel {
    let mut boot = vec![0; 0x400];
    for (at, value) in [
        (0, 0x100_u32),
        (4, 0x2603fff0),
        (8, 0x100),
        (12, 0x2603fff0),
        (0x300, BASE),
    ] {
        boot[at..at + 4].copy_from_slice(&value.to_be_bytes());
    }
    for (i, op) in [
        0xd17f_u16, 0xe080, 0x2100, 0x7101, 0xe000, 0x2100, 0x7101, 0x2100, 0x7102, 0x2100, 0x71fe,
        0xe020, 0x2100, 0x7101, 0xe096, 0x2100, 0x7101, 0x6010, 0xe000, 0x2100, 0xaffe, 9,
    ]
    .into_iter()
    .enumerate()
    {
        boot[0x100 + i * 2..0x102 + i * 2].copy_from_slice(&op.to_be_bytes());
    }
    let mut model =
        InstructionModel::new(boot.clone(), boot, vec![0; SDRAM_BYTES], [0; 16]).unwrap();
    model.enable_cache().unwrap();
    model.enable_initialization().unwrap();
    model
}
fn retire(model: &mut InstructionModel) -> Step {
    (0..16)
        .find_map(|_| {
            let step = model.advance(Processor::Master, true).unwrap();
            (!matches!(step, Step::Waiting { .. })).then_some(step)
        })
        .unwrap()
}
fn transfer(
    model: &mut InstructionModel,
    id: usize,
    grant: bool,
    request: Request,
) -> Reply<BusError> {
    let mut port = super::super::super::port::Port {
        inner: crate::x32::cache::Port {
            sdram_write_through: false,
            rom_rv: false,
            boot: &model.boot[id],
            cartridge: &[],
            save: None,
            binding: model.bindings[id],
            sdram: &mut model.sdram,
            communication: &mut model.communication,
            pending: &mut model.pending[id],
            cache: &mut model.cache.as_mut().unwrap()[id],
            granted: grant,
        },
        controller: model.initialization.as_mut().unwrap(),
        processor: id,
    };
    let result = port.begin(request);
    assert_eq!(port.inner.granted, grant);
    result
}
fn rejected(model: &mut InstructionModel, bytes: &[u8]) {
    let before = model.clone();
    assert!(model.decode_state(bytes).is_err());
    assert_eq!(*model, before);
}
fn future(model: &InstructionModel, digest: &mut Sha256) {
    let bytes = model.encode_state().unwrap();
    let mut copy = factory();
    copy.decode_state(&bytes).unwrap();
    assert_eq!(copy, *model);
    let mut source = model.clone();
    for ticks in [0, 1, 7, 15, 16, 80, 128, 256] {
        source.advance_initialization_clocks(ticks).unwrap();
        copy.advance_initialization_clocks(ticks).unwrap();
        assert_eq!(
            source.advance(Processor::Master, ticks != 0),
            copy.advance(Processor::Master, ticks != 0)
        );
        assert_eq!(source, copy);
        digest.update(source.encode_state().unwrap());
    }
}

pub(super) fn contract(digest: &mut Sha256) {
    let factory = factory();
    let legacy = factory.encode_state().unwrap();
    assert_eq!(u32::from_le_bytes(legacy[8..12].try_into().unwrap()), 1);
    assert!(!legacy.windows(8).any(|tag| tag == b"X32SCI01"));
    for id in 0..2 {
        for grant in [false, true] {
            let mut model = factory.clone();
            for register in 0..6 {
                let expected = [0, 0xff, 0, 0xff, 0x84, 0][register as usize];
                assert_eq!(
                    transfer(&mut model, id, grant, request(register, None)),
                    Reply::Ready(expected)
                );
            }
            let before = model.clone();
            model.pending[id] = Some(request(0, None));
            let pending = model.clone();
            assert_eq!(
                transfer(&mut model, id, grant, request(0, Some(0x80))),
                Reply::Fault(BusError::InvalidContinuation)
            );
            assert_eq!(model, pending);
            model = before;
            for bad in [
                Request {
                    address: BASE + 6,
                    ..request(0, None)
                },
                Request {
                    address: 0xdffffe00,
                    ..request(0, None)
                },
                Request {
                    width: Width::Word,
                    ..request(0, None)
                },
                Request {
                    kind: AccessKind::Fetch,
                    ..request(0, None)
                },
            ] {
                let before = model.clone();
                assert!(matches!(
                    transfer(&mut model, id, grant, bad),
                    Reply::Fault(_)
                ));
                assert_eq!(model, before);
            }
        }
    }
    let mut model = factory.clone();
    assert_eq!(
        retire(&mut model),
        Step::Reset(zeff_sh2::ResetKind::PowerOn)
    );
    for _ in 0..10 {
        assert!(matches!(retire(&mut model), Step::Instruction { .. }));
    }
    assert_eq!(model.registers(Processor::Master).pc, 0x114);
    assert_eq!(model.initialization.as_ref().unwrap().sci[0].ssr, 0x84);
    assert!(model.initialization.as_ref().unwrap().sci[0].tx.is_none());
    for _ in 0..10 {
        assert!(matches!(retire(&mut model), Step::Instruction { .. }));
    }
    assert_eq!(model.registers(Processor::Master).pc, 0x128);
    assert_eq!(
        model.initialization.as_ref().unwrap().sci[0]
            .tx
            .as_ref()
            .unwrap()
            .data,
        0x96
    );
    write(model.initialization.as_mut().unwrap(), 1, 0, 0x80);
    write(model.initialization.as_mut().unwrap(), 1, 2, 0x12);
    for ticks in [0, 1, 7, 15, 16, 80, 1] {
        model.advance_initialization_clocks(ticks).unwrap();
        future(&model, digest);
    }
    assert_eq!(
        model.initialization.as_ref().unwrap().sci[0]
            .tx
            .as_ref()
            .unwrap()
            .edge,
        15
    );
    launch(model.initialization.as_mut().unwrap(), 0x37);
    future(&model, digest);
    model.advance_initialization_clocks(8).unwrap();
    assert_eq!(model.initialization.as_ref().unwrap().sci[1].rdr, 0x96);
    future(&model, digest);
    read(model.initialization.as_mut().unwrap(), 1, 4);
    future(&model, digest);
    model.advance_initialization_clocks(128).unwrap();
    assert_eq!(model.initialization.as_ref().unwrap().sci[1].ssr, 0xe4);
    read(model.initialization.as_mut().unwrap(), 1, 4);
    write(model.initialization.as_mut().unwrap(), 1, 4, 0x20);
    assert_eq!(model.initialization.as_ref().unwrap().sci[1].ssr, 0xa4);
    future(&model, digest);
    let mut defaulted = model.clone();
    defaulted.decode_state(&legacy).unwrap();
    assert_eq!(defaulted, factory);

    let mut simple = factory.clone();
    write(simple.initialization.as_mut().unwrap(), 0, 0, 0x80);
    let state = simple.encode_state().unwrap();
    let at = legacy.len();
    assert_eq!(&state[..at], legacy);
    assert_eq!(&state[at..at + 8], b"X32SCI01");
    assert_eq!(state.len(), at + 28);
    for end in at + 1..state.len() {
        rejected(&mut simple, &state[..end]);
    }
    let mut duplicate = state.clone();
    duplicate.extend_from_slice(&state[at..]);
    rejected(&mut simple, &duplicate);
    let mut redundant = legacy.clone();
    redundant.extend_from_slice(b"X32SCI01");
    for _ in 0..2 {
        redundant.extend_from_slice(&[0, 0xff, 0, 0xff, 0x84, 0, 0, 0, 0, 0]);
    }
    rejected(&mut simple, &redundant);
    for (offset, value) in [
        (2, 0x30),
        (4, 0),
        (4, 0x94),
        (4, 0xc4),
        (5, 1),
        (6, 0x40),
        (7, 0x80),
        (8, 8),
        (9, 2),
    ] {
        let mut bad = state.clone();
        bad[at + 8 + offset] = value;
        rejected(&mut simple, &bad);
    }
    let mut flight = model.clone();
    *flight.initialization.as_mut().unwrap().as_mut() = configured(true, 0, 0);
    launch(flight.initialization.as_mut().unwrap(), 0xa6);
    flight.advance_initialization_clocks(120).unwrap();
    launch(flight.initialization.as_mut().unwrap(), 0x39);
    flight.advance_initialization_clocks(0).unwrap();
    let active = flight.encode_state().unwrap();
    let active_at = active
        .windows(8)
        .position(|tag| tag == b"X32SCI01")
        .unwrap();
    for (offset, value) in [(11, 16), (12, 8), (16, 2)] {
        let mut bad = active.clone();
        bad[active_at + 8 + offset] = value;
        rejected(&mut flight, &bad);
    }
    let mut bad = active.clone();
    let clock_at = bad.windows(8).position(|tag| tag == b"X32BSC01").unwrap() + 8;
    bad[clock_at..clock_at + 8].fill(0);
    rejected(&mut flight, &bad);
    future(&flight, digest);
    simple.initialization.as_mut().unwrap().barb = [1, 0];
    simple.initialization.as_mut().unwrap().ubc = [[1, 0], [0, 0]];
    let mixed = simple.encode_state().unwrap();
    let sci_at = mixed.windows(8).position(|tag| tag == b"X32SCI01").unwrap();
    let mut swapped = legacy.clone();
    swapped.extend_from_slice(&mixed[sci_at..]);
    swapped.extend_from_slice(&mixed[at..sci_at]);
    rejected(&mut simple, &swapped);
    for (register, value) in [(0, 3), (4, 17)] {
        assert_eq!(
            transfer(
                &mut simple,
                0,
                false,
                Request {
                    address: 0xffffff00 + register,
                    width: Width::Long,
                    ..request(0, Some(value))
                }
            ),
            Reply::Ready(0)
        );
        simple.finish_division_step(
            0,
            Step::Instruction {
                opcode: 9,
                minimum_cycles: 1,
            },
        );
    }
    simple.advance_initialization_clocks(39).unwrap();
    let mixed = simple.encode_state().unwrap();
    assert!(mixed.windows(8).any(|tag| tag == b"X32DIV01"));
    assert!(mixed.windows(8).any(|tag| tag == b"X32DSH01"));
    let mut copy = factory.clone();
    copy.decode_state(&mixed).unwrap();
    assert_eq!(copy, simple);
    future(&simple, digest);
    let div_at = mixed.windows(8).position(|tag| tag == b"X32DIV01").unwrap();
    let mut swapped = mixed[..sci_at].to_vec();
    swapped.extend_from_slice(&mixed[div_at..]);
    swapped.extend_from_slice(&mixed[sci_at..div_at]);
    rejected(&mut simple, &swapped);
    let mut bare = factory.clone();
    bare.initialization = None;
    let mut unowned = bare.encode_state().unwrap();
    unowned.extend_from_slice(&state[at..]);
    rejected(&mut bare, &unowned);
    model.restart_owners();
    assert_eq!(
        model.initialization.as_ref().unwrap().sci,
        [Serial::default(), Serial::default()]
    );
}
