use super::*;
use crate::x32::{InstructionModel, Processor, SDRAM_BYTES};
use sha2::{Digest, Sha256};
use zeff_sh2::Step;
use zeff_sh2::bus::{Bus, Reply};

fn request(address: u32, width: Width, write: Option<u32>) -> Request {
    Request {
        address,
        width,
        kind: AccessKind::Data,
        write,
    }
}

fn transfer(
    model: &mut InstructionModel,
    index: usize,
    grant: bool,
    request: Request,
) -> Reply<BusError> {
    let mut port = super::super::port::Port {
        inner: crate::x32::cache::Port {
            sdram_write_through: false,
            rom_rv: false,
            boot: &model.boot[index],
            cartridge: &[],
            save: None,
            binding: model.bindings[index],
            sdram: &mut model.sdram,
            communication: &mut model.communication,
            pending: &mut model.pending[index],
            cache: &mut model.cache.as_mut().unwrap()[index],
            granted: grant,
        },
        controller: model.initialization.as_mut().unwrap(),
        processor: index,
    };
    let result = port.begin(request);
    assert_eq!(port.inner.granted, grant);
    result
}

fn retire(model: &mut InstructionModel, role: Processor) -> Step {
    (0..16)
        .find_map(|_| {
            let step = model.advance(role, true).unwrap();
            (!matches!(step, Step::Waiting { .. })).then_some(step)
        })
        .unwrap()
}

fn rejected(model: &mut InstructionModel, bytes: &[u8]) {
    let before = model.clone();
    assert!(model.decode_state(bytes).is_err());
    assert_eq!(*model, before);
}

pub(in crate::x32::initialization) fn contract() {
    let mut boot = vec![0; 0x400];
    for (at, value) in [
        (0, 0x100_u32),
        (4, 0x2603fff0),
        (8, 0x100),
        (12, 0x2603fff0),
        (0x300, 0xffffff60),
    ] {
        boot[at..at + 4].copy_from_slice(&value.to_be_bytes());
    }
    for (i, opcode) in [0xd87f_u16, 0x6d82, 0x7d01, 0x28d2, 0x7dff, 0xaff9, 9]
        .into_iter()
        .enumerate()
    {
        boot[0x100 + i * 2..0x102 + i * 2].copy_from_slice(&opcode.to_be_bytes());
    }
    let mut factory =
        InstructionModel::new(boot.clone(), boot, vec![0; SDRAM_BYTES], [0; 16]).unwrap();
    factory.enable_cache().unwrap();
    factory.enable_initialization().unwrap();
    let legacy = factory.encode_state().unwrap();
    let mut digest = Sha256::new();
    for index in 0..2 {
        for grant in [false, true] {
            let mut model = factory.clone();
            for (address, width, write, expected) in [
                (0xffffff60, Width::Long, None, 0),
                (0xffffff60, Width::Word, Some(0x1234), 0),
                (0xffffff62, Width::Word, Some(0xabcd), 0),
                (0xffffff60, Width::Long, None, 0x1234abcd),
                (0xffffff60, Width::Long, Some(0x89abcdef), 0),
                (0xffffff60, Width::Word, None, 0x89ab),
                (0xffffff62, Width::Word, None, 0xcdef),
                (0xffffff60, Width::Word, Some(0x12345678), 0),
                (0xffffff62, Width::Word, None, 0xcdef),
                (0xffffff62, Width::Word, Some(0x1234abcd), 0),
                (0xffffff60, Width::Word, None, 0x5678),
                (0xffffff60, Width::Long, None, 0x5678abcd),
            ] {
                assert_eq!(
                    transfer(&mut model, index, grant, request(address, width, write)),
                    Reply::Ready(expected)
                );
            }
            let mut expected = [0; 2];
            expected[index] = 0x5678abcd;
            assert_eq!(model.initialization.as_ref().unwrap().barb, expected);
            assert_eq!(model.initialization.as_ref().unwrap().ubc, [[0; 2]; 2]);
            let state = model.encode_state().unwrap();
            assert_eq!(state.len(), legacy.len() + 16);
            assert_eq!(&state[..legacy.len()], legacy);
            assert_eq!(&state[legacy.len()..legacy.len() + 8], b"X32UBB01");
            for (i, value) in expected.iter().enumerate() {
                let at = legacy.len() + 8 + i * 4;
                assert_eq!(&state[at..at + 4], value.to_le_bytes());
            }
            let mut copy = factory.clone();
            copy.decode_state(&state).unwrap();
            assert_eq!(copy, model);
            copy.decode_state(&legacy).unwrap();
            assert_eq!(copy, factory);
            for bad in [
                request(0xffffff60, Width::Byte, Some(4)),
                request(0xffffff62, Width::Long, Some(4)),
                request(0xffffff61, Width::Word, None),
                request(0xffffff63, Width::Word, Some(4)),
                request(0xffffff64, Width::Long, Some(4)),
                request(0xffffff70, Width::Long, Some(4)),
                request(0xffffff74, Width::Long, Some(4)),
                request(0xffffff48, Width::Word, Some(0x40)),
                request(0xffffff68, Width::Word, Some(0x40)),
                request(0xffffff78, Width::Word, Some(0x1000)),
                request(0xdfffff60, Width::Long, Some(4)),
                Request {
                    kind: AccessKind::Fetch,
                    ..request(0xffffff60, Width::Word, None)
                },
                Request {
                    kind: AccessKind::Stack,
                    ..request(0xffffff60, Width::Long, Some(4))
                },
            ] {
                let before = model.clone();
                assert!(matches!(
                    transfer(&mut model, index, grant, bad),
                    Reply::Fault(_)
                ));
                assert_eq!(model, before);
            }
            model.pending[index] = Some(request(0x06000000, Width::Long, None));
            let before = model.clone();
            assert_eq!(
                transfer(
                    &mut model,
                    index,
                    grant,
                    request(0xffffff60, Width::Long, Some(1))
                ),
                Reply::Fault(BusError::InvalidContinuation)
            );
            assert_eq!(model, before);
            model.pending[index] = None;
            for end in legacy.len() + 1..state.len() {
                rejected(&mut model, &state[..end]);
            }
            let mut redundant = legacy.clone();
            redundant.extend_from_slice(b"X32UBB01");
            redundant.extend_from_slice(&[0; 8]);
            rejected(&mut model, &redundant);
            let mut duplicate = state.clone();
            duplicate.extend_from_slice(&state[legacy.len()..]);
            rejected(&mut model, &duplicate);
            digest.update(&state);

            model.initialization.as_mut().unwrap().ubc = [[0x12345678, 0], [0, 0x87654321]];
            let mixed = model.encode_state().unwrap();
            assert_eq!(&mixed[legacy.len()..legacy.len() + 8], b"X32UBC01");
            assert_eq!(&mixed[legacy.len() + 24..legacy.len() + 32], b"X32UBB01");
            assert_eq!(&mixed[legacy.len() + 24..], &state[legacy.len()..]);
            copy.decode_state(&mixed).unwrap();
            assert_eq!(copy, model);
            let mut swapped = legacy.clone();
            swapped.extend_from_slice(&mixed[legacy.len() + 24..]);
            swapped.extend_from_slice(&mixed[legacy.len()..legacy.len() + 24]);
            rejected(&mut model, &swapped);
            let mut a_only = model.clone();
            a_only.initialization.as_mut().unwrap().barb = [0; 2];
            let a_state = a_only.encode_state().unwrap();
            assert_eq!(&mixed[..a_state.len()], a_state);
            copy.decode_state(&a_state).unwrap();
            assert_eq!(copy, a_only);
            for (address, value) in [(0xffffff00, 3), (0xffffff04, 17)] {
                assert_eq!(
                    transfer(
                        &mut model,
                        index,
                        grant,
                        request(address, Width::Long, Some(value))
                    ),
                    Reply::Ready(0)
                );
                model.finish_division_step(
                    index,
                    Step::Instruction {
                        opcode: 9,
                        minimum_cycles: 1,
                    },
                );
                if address == 0xffffff04 {
                    model.advance_initialization_clocks(39).unwrap();
                }
                let division = model.encode_state().unwrap();
                assert!(division.windows(8).any(|tag| tag == b"X32DIV01"));
                if address == 0xffffff04 {
                    assert!(division.windows(8).any(|tag| tag == b"X32DSH01"));
                }
                copy.decode_state(&division).unwrap();
                assert_eq!(copy, model);
                digest.update(division);
                let mut b_only = model.clone();
                b_only.initialization.as_mut().unwrap().ubc = [[0; 2]; 2];
                copy.decode_state(&b_only.encode_state().unwrap()).unwrap();
                assert_eq!(copy, b_only);
            }
        }
    }
    for role in [Processor::Master, Processor::Slave] {
        let mut model = factory.clone();
        assert_eq!(
            retire(&mut model, role),
            Step::Reset(zeff_sh2::ResetKind::PowerOn)
        );
        for _ in 0..4 {
            retire(&mut model, role);
        }
        assert_eq!(model.initialization.as_ref().unwrap().barb[role.index()], 1);
        let mut copy = factory.clone();
        copy.decode_state(&model.encode_state().unwrap()).unwrap();
        for _ in 0..20 {
            assert_eq!(retire(&mut model, role), retire(&mut copy, role));
            assert_eq!(model, copy);
            digest.update(model.encode_state().unwrap());
        }
        model.restart_owners();
        assert_eq!(model.initialization.as_ref().unwrap().barb, [0; 2]);
    }
    let mut wrap = factory.clone();
    retire(&mut wrap, Processor::Slave);
    wrap.initialization.as_mut().unwrap().barb[1] = u32::MAX;
    for _ in 0..4 {
        retire(&mut wrap, Processor::Slave);
    }
    assert_eq!(wrap.initialization.as_ref().unwrap().barb, [0; 2]);
    assert!(
        !wrap
            .encode_state()
            .unwrap()
            .windows(8)
            .any(|tag| tag == b"X32UBB01")
    );
    let mut bare = factory.clone();
    bare.initialization = None;
    let mut unowned = bare.encode_state().unwrap();
    unowned.extend_from_slice(b"X32UBB01");
    unowned.extend_from_slice(&1_u32.to_le_bytes());
    unowned.extend_from_slice(&0_u32.to_le_bytes());
    rejected(&mut bare, &unowned);
    let receipt = digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    #[cfg(not(target_arch = "wasm32"))]
    println!("X32_454_UBC_BARB={receipt}");
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_test::console_log!("X32_454_UBC_BARB={receipt}");
}
