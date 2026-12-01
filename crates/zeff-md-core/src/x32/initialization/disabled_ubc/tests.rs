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

pub(in crate::x32::initialization) fn contract() {
    let mut boot = vec![0; 0x400];
    for (at, value) in [
        (0, 0x100_u32),
        (4, 0x2603fff0),
        (8, 0x100),
        (12, 0x2603fff0),
        (0x300, 0xffffff40),
    ] {
        boot[at..at + 4].copy_from_slice(&value.to_be_bytes());
    }
    for (i, opcode) in [0xd17f_u16, 0x6011, 0x7004, 0x600c, 0x2101, 0xaffa, 9]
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
            for (slot, &base) in BASES.iter().enumerate() {
                let mut model = factory.clone();
                for (address, width, write, expected) in [
                    (base, Width::Word, Some(0x1234), 0),
                    (base + 2, Width::Word, Some(0xabcd), 0),
                    (base, Width::Long, None, 0x1234abcd),
                    (base, Width::Long, Some(0x89abcdef), 0),
                    (base, Width::Word, None, 0x89ab),
                    (base + 2, Width::Word, None, 0xcdef),
                    (base, Width::Word, Some(0x12345678), 0),
                    (base + 2, Width::Word, None, 0xcdef),
                    (base, Width::Long, None, 0x5678cdef),
                ] {
                    assert_eq!(
                        transfer(&mut model, index, grant, request(address, width, write)),
                        Reply::Ready(expected)
                    );
                }
                let mut expected = [[0; 2]; 2];
                expected[index][slot] = 0x5678cdef;
                assert_eq!(model.initialization.as_ref().unwrap().ubc, expected);
                let state = model.encode_state().unwrap();
                assert_eq!(state.len(), legacy.len() + 24);
                assert_eq!(&state[..legacy.len()], legacy);
                for (at, value) in expected.iter().flatten().enumerate() {
                    let at = legacy.len() + 8 + at * 4;
                    assert_eq!(&state[at..at + 4], value.to_le_bytes());
                }
                let mut copy = factory.clone();
                copy.decode_state(&state).unwrap();
                assert_eq!(copy, model);
                copy.decode_state(&legacy).unwrap();
                assert_eq!(copy, factory);
                for bad in [
                    request(base, Width::Byte, Some(4)),
                    request(base + 2, Width::Long, Some(4)),
                    request(base + 1, Width::Word, Some(4)),
                    request(0xffffff4a, Width::Word, Some(0)),
                    request(0xffffff64, Width::Long, Some(4)),
                    request(0xffffff66, Width::Word, Some(4)),
                    request(0xffffff70, Width::Long, Some(4)),
                    request(0xffffff72, Width::Word, Some(4)),
                    request(0xffffff74, Width::Long, Some(4)),
                    request(0xffffff76, Width::Word, Some(4)),
                    request(0xffffff48, Width::Word, Some(0x40)),
                    request(0xffffff68, Width::Word, Some(0x40)),
                    request(0xffffff78, Width::Word, Some(0x1000)),
                    Request {
                        kind: AccessKind::Fetch,
                        ..request(base, Width::Word, None)
                    },
                ] {
                    let before = model.clone();
                    assert!(matches!(
                        transfer(&mut model, index, grant, bad),
                        Reply::Fault(_)
                    ));
                    assert_eq!(model, before);
                }
                let pending = request(base, Width::Word, Some(4));
                model.pending[index] = Some(pending);
                let before = model.clone();
                assert_eq!(
                    transfer(&mut model, index, grant, pending),
                    Reply::Fault(BusError::InvalidContinuation)
                );
                assert_eq!(model, before);
                model.pending[index] = None;
                for end in [legacy.len() + 1, state.len() - 1] {
                    let before = model.clone();
                    assert!(model.decode_state(&state[..end]).is_err());
                    assert_eq!(model, before);
                }
                let mut redundant = legacy.clone();
                redundant.extend_from_slice(b"X32UBC01");
                redundant.extend_from_slice(&[0; 16]);
                let mut duplicate = state.clone();
                duplicate.extend_from_slice(&state[legacy.len()..]);
                for malformed in [redundant, duplicate] {
                    let before = model.clone();
                    assert!(model.decode_state(&malformed).is_err());
                    assert_eq!(model, before);
                }
                assert_eq!(
                    transfer(
                        &mut model,
                        index,
                        grant,
                        request(0xffffff00, Width::Long, Some(3))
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
                let mixed = model.encode_state().unwrap();
                assert!(mixed.windows(8).any(|tag| tag == b"X32DIV01"));
                copy.decode_state(&mixed).unwrap();
                assert_eq!(copy, model);
                digest.update(mixed);
                assert_eq!(
                    transfer(
                        &mut model,
                        index,
                        grant,
                        request(0xffffff04, Width::Long, Some(17))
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
                model.advance_initialization_clocks(39).unwrap();
                let mixed_shadow = model.encode_state().unwrap();
                assert!(mixed_shadow.windows(8).any(|tag| tag == b"X32DSH01"));
                copy.decode_state(&mixed_shadow).unwrap();
                assert_eq!(copy, model);
                digest.update(mixed_shadow);
            }
        }
    }
    for role in [Processor::Master, Processor::Slave] {
        let mut model = factory.clone();
        assert_eq!(
            retire(&mut model, role),
            Step::Reset(zeff_sh2::ResetKind::PowerOn)
        );
        for _ in 0..5 {
            retire(&mut model, role);
        }
        assert_eq!(
            model.initialization.as_ref().unwrap().ubc[role.index()][0],
            0x00040000
        );
        let mut copy = factory.clone();
        copy.decode_state(&model.encode_state().unwrap()).unwrap();
        for _ in 0..14 {
            assert_eq!(retire(&mut model, role), retire(&mut copy, role));
            assert_eq!(model, copy);
            digest.update(model.encode_state().unwrap());
        }
        model.restart_owners();
        assert_eq!(model.initialization.as_ref().unwrap().ubc, [[0; 2]; 2]);
    }
    let mut wrap = factory.clone();
    retire(&mut wrap, Processor::Slave);
    assert_eq!(
        transfer(
            &mut wrap,
            1,
            false,
            request(0xffffff40, Width::Word, Some(0xfc))
        ),
        Reply::Ready(0)
    );
    for _ in 0..5 {
        retire(&mut wrap, Processor::Slave);
    }
    assert_eq!(wrap.initialization.as_ref().unwrap().ubc, [[0; 2]; 2]);
    assert!(
        !wrap
            .encode_state()
            .unwrap()
            .windows(8)
            .any(|tag| tag == b"X32UBC01")
    );
    let receipt = digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    #[cfg(not(target_arch = "wasm32"))]
    println!("X32_451_UBC_A={receipt}");
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_test::console_log!("X32_451_UBC_A={receipt}");
}
