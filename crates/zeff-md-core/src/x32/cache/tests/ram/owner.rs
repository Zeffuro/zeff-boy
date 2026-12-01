use super::*;
use crate::x32::{InstructionModel, Processor, SDRAM_BYTES};
use zeff_sh2::{Step, bus::TasReply};

fn factory(trap: bool) -> InstructionModel {
    let mut boot = vec![0; 0x400];
    for (at, value) in [
        (0, 0x100_u32),
        (4, BASE + 0x800),
        (8, 0x100),
        (12, BASE + 0x800),
        (0x80, 0x120),
        (0x300, BASE),
        (0x304, 0xe32aaffe),
    ] {
        boot[at..at + 4].copy_from_slice(&value.to_be_bytes());
    }
    let code = if trap {
        vec![0xc320_u16, 0xaffe, 9]
    } else {
        vec![
            0xd27f, 0xd080, 0x2202, 0xe009, 0x8122, 0x2f06, 0x61f6, 0x422b, 9,
        ]
    };
    for (i, op) in code.into_iter().enumerate() {
        boot[0x100 + i * 2..0x102 + i * 2].copy_from_slice(&op.to_be_bytes());
    }
    boot[0x120..0x124].copy_from_slice(&[0x00, 0x2b, 0x00, 0x09]);
    let mut model =
        InstructionModel::new(boot.clone(), boot, vec![0; SDRAM_BYTES], [0; 16]).unwrap();
    model.enable_cache().unwrap();
    for cache in model.cache.as_mut().unwrap().iter_mut() {
        cache.control(0x19).unwrap();
    }
    model
}
fn retire(model: &mut InstructionModel, role: Processor) -> Step {
    (0..32)
        .find_map(|_| {
            let step = model.advance(role, true).unwrap();
            (!matches!(step, Step::Waiting { .. })).then_some(step)
        })
        .unwrap()
}
fn transfer(
    model: &mut InstructionModel,
    id: usize,
    granted: bool,
    req: Request,
    poll: bool,
) -> Reply<BusError> {
    let mut port = Port {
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
        granted,
    };
    let before = port.cache.clone();
    assert_eq!(port.begin_tas(BASE), TasReply::Unsupported);
    assert_eq!(*port.cache, before);
    let result = if poll {
        port.poll(req, 1)
    } else {
        port.begin(req)
    };
    assert_eq!(port.granted, granted);
    result
}
fn onchip(model: &mut InstructionModel, address: u32, width: Width, value: u32) {
    let mut port = crate::x32::initialization::Port {
        inner: Port {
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
        port.begin(request(address, width, Some(value))),
        Reply::Ready(0)
    );
    assert!(!port.inner.granted);
}
fn rejected(model: &mut InstructionModel, bytes: &[u8]) {
    let before = model.clone();
    assert!(model.decode_state(bytes).is_err());
    assert_eq!(*model, before);
}
fn future(model: &InstructionModel, digest: &mut Sha256) {
    let bytes = model.encode_state().unwrap();
    let mut copy = model.clone();
    copy.decode_state(&bytes).unwrap();
    assert_eq!(copy, *model);
    let mut source = model.clone();
    for step in 0..16 {
        for role in [Processor::Master, Processor::Slave] {
            assert_eq!(
                source.advance(role, step % 3 != 0),
                copy.advance(role, step % 3 != 0)
            );
        }
        assert_eq!(source, copy);
        digest.update(source.encode_state().unwrap());
    }
}

pub(super) fn contract(digest: &mut Sha256) {
    let template = factory(false);
    let legacy = template.encode_state().unwrap();
    assert_eq!(u32::from_le_bytes(legacy[8..12].try_into().unwrap()), 1);
    assert!(!legacy.windows(8).any(|tag| tag == b"X32RAM01"));
    for id in 0..2 {
        for grant in [false, true] {
            let mut model = template.clone();
            let req = request(BASE + 0x7fc, Width::Long, Some(0x12345678));
            model.pending[id] = Some(request(0x06000000, Width::Long, None));
            let before = model.clone();
            assert_eq!(
                transfer(&mut model, id, grant, req, false),
                Reply::Fault(BusError::InvalidContinuation)
            );
            assert_eq!(model, before);
            model.pending[id] = Some(req);
            let before = model.clone();
            assert_eq!(
                transfer(&mut model, id, grant, req, true),
                Reply::Fault(BusError::InvalidContinuation)
            );
            assert_eq!(model, before);
            model.pending[id] = None;
            assert_eq!(transfer(&mut model, id, grant, req, false), Reply::Ready(0));
            assert!(model.cache.as_ref().unwrap()[id ^ 1].ram.is_none());
            assert_eq!(
                transfer(
                    &mut model,
                    id,
                    grant,
                    request(BASE + 0x7fc, Width::Long, None),
                    false
                ),
                Reply::Ready(0x12345678)
            );
            future(&model, digest);
        }
    }
    let mut model = template.clone();
    for role in [Processor::Master, Processor::Slave] {
        assert_eq!(
            retire(&mut model, role),
            Step::Reset(zeff_sh2::ResetKind::PowerOn)
        );
        for _ in 0..9 {
            assert!(matches!(retire(&mut model, role), Step::Instruction { .. }));
        }
        assert_eq!(model.registers(role).pc, BASE);
        assert_eq!(model.registers(role).r[1], 9);
        assert_eq!(model.registers(role).r[15], BASE + 0x800);
        assert!(matches!(
            retire(&mut model, role),
            Step::Instruction { opcode: 0xe32a, .. }
        ));
        assert_eq!(model.registers(role).r[3], 42);
        future(&model, digest);
    }
    let state = model.encode_state().unwrap();
    let mut copy = template.clone();
    copy.decode_state(&state).unwrap();
    assert_eq!(copy, model);
    copy.decode_state(&legacy).unwrap();
    assert_eq!(copy, template);
    let mut trap = factory(true);
    assert_eq!(
        retire(&mut trap, Processor::Master),
        Step::Reset(zeff_sh2::ResetKind::PowerOn)
    );
    assert!(matches!(
        retire(&mut trap, Processor::Master),
        Step::Exception {
            opcode: 0xc320,
            vector: 0x20
        }
    ));
    assert_eq!(trap.registers(Processor::Master).r[15], BASE + 0x7f8);
    assert_eq!(
        transfer(
            &mut trap,
            0,
            false,
            request(BASE + 0x7f8, Width::Long, None),
            false
        ),
        Reply::Ready(0x102)
    );
    future(&trap, digest);
    retire(&mut trap, Processor::Master);
    retire(&mut trap, Processor::Master);
    assert_eq!(trap.registers(Processor::Master).r[15], BASE + 0x800);
    assert_eq!(trap.registers(Processor::Master).pc, 0x102);
    future(&trap, digest);

    let mut partial = template.clone();
    assert_eq!(
        transfer(
            &mut partial,
            0,
            false,
            request(BASE, Width::Byte, Some(0x12)),
            false
        ),
        Reply::Ready(0)
    );
    let state = partial.encode_state().unwrap();
    let at = legacy.len();
    assert_eq!(&state[..at], legacy);
    assert_eq!(&state[at..at + 9], b"X32RAM01\x01");
    assert_eq!(state.len(), at + 9 + 2048 + 256);
    for end in [at + 1, at + 8, at + 9, at + 10, state.len() - 1] {
        rejected(&mut partial, &state[..end]);
    }
    for mask in [0, 4, 0xff] {
        let mut bad = state.clone();
        bad[at + 8] = mask;
        rejected(&mut partial, &bad);
    }
    let mut unknown = state.clone();
    unknown[at + 10] = 1;
    rejected(&mut partial, &unknown);
    let mut redundant = state.clone();
    redundant[at + 9..].fill(0);
    rejected(&mut partial, &redundant);
    let mut duplicate = state.clone();
    duplicate.extend_from_slice(&state[at..]);
    rejected(&mut partial, &duplicate);
    let mut extra = state.clone();
    extra.push(0);
    rejected(&mut partial, &extra);
    future(&partial, digest);
    let mut bare = template.clone();
    bare.cache = None;
    let mut unowned = bare.encode_state().unwrap();
    unowned.extend_from_slice(&state[at..]);
    rejected(&mut bare, &unowned);

    let mut h = initialized();
    direct(&mut h, 0, Width::Long, Some(0));
    h.control(0x11);
    for i in 0..4 {
        h.run(request(0x06000000 + i * 0x400, Width::Long, None));
    }
    let mut coupled = template.clone();
    coupled.cache.as_mut().unwrap()[0] = h.cache;
    let state = coupled.encode_state().unwrap();
    let at = state.windows(8).position(|tag| tag == b"X32RAM01").unwrap();
    let mut bad = state.clone();
    bad[at + 9] ^= 1;
    rejected(&mut coupled, &bad);
    let mut bad = state.clone();
    bad[at + 9 + 2048] &= !1;
    rejected(&mut coupled, &bad);
    future(&coupled, digest);
    let mut mixed = template.clone();
    mixed.enable_initialization().unwrap();
    assert_eq!(
        transfer(
            &mut mixed,
            0,
            false,
            request(BASE, Width::Word, Some(9)),
            false
        ),
        Reply::Ready(0)
    );
    for (address, width, value) in [
        (0xffffff40, Width::Long, 1),
        (0xffffff60, Width::Long, 2),
        (0xfffffe00, Width::Byte, 0x80),
        (0xffffff00, Width::Long, 3),
        (0xffffff04, Width::Long, 17),
    ] {
        onchip(&mut mixed, address, width, value);
        mixed.finish_division_step(
            0,
            Step::Instruction {
                opcode: 9,
                minimum_cycles: 1,
            },
        );
    }
    mixed.advance_initialization_clocks(39).unwrap();
    let bytes = mixed.encode_state().unwrap();
    for tag in [
        b"X32RAM01",
        b"X32UBC01",
        b"X32UBB01",
        b"X32SCI01",
        b"X32DIV01",
        b"X32DSH01",
    ] {
        assert!(bytes.windows(8).any(|window| window == tag));
    }
    let mut copy = mixed.clone();
    copy.decode_state(&bytes).unwrap();
    assert_eq!(copy, mixed);
    let start = bytes.windows(8).position(|tag| tag == b"X32RAM01").unwrap();
    let end = start + 9 + 2048 + 256;
    let mut reordered = bytes[..start].to_vec();
    reordered.extend_from_slice(&bytes[end..]);
    reordered.extend_from_slice(&bytes[start..end]);
    rejected(&mut mixed, &reordered);
    digest.update(bytes);
    model.restart_owners();
    assert!(
        model
            .cache
            .as_ref()
            .unwrap()
            .iter()
            .all(|cache| cache.ram.is_none())
    );
}
