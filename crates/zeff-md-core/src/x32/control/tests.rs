use super::*;
use zeff_sh2::bus::{Bus, Reply};

fn fresh(address: u32) -> InstructionModel {
    let mut boot = vec![0; 0x180];
    for (offset, value) in [(0, 0x100_u32), (4, 0x2603fff0)] {
        boot[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
    }
    for (i, word) in [
        0xd10f_u16, 0xe000, 0x2100, 0xd10f, 0xe011, 0x2100, 0xd10e, 0xd00f, 0x2102, 0x6212, 0xaffe,
        9,
    ]
    .into_iter()
    .enumerate()
    {
        boot[0x100 + i * 2..0x102 + i * 2].copy_from_slice(&word.to_be_bytes());
    }
    for (offset, value) in [
        (0x140, 0xfffffe91_u32),
        (0x144, 0xfffffe92),
        (0x148, address),
        (0x14c, 0x1234abcd),
    ] {
        boot[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
    }
    let mut model =
        InstructionModel::new(boot.clone(), boot, vec![0; SDRAM_BYTES], [0; 16]).unwrap();
    model.bind_cartridge(vec![0; 0x1000].into()).unwrap();
    model.enable_cache().unwrap();
    model.enable_initialization().unwrap();
    model.enable_control_boundary(vec![0; 256], 0).unwrap();
    model.write_main_control(0xa15101, 1).unwrap();
    model.write_main_control(0xa15101, 3).unwrap();
    model
}
fn retire(model: &mut InstructionModel, id: Processor) {
    for _ in 0..20 {
        if !matches!(model.advance(id, true).unwrap(), Step::Waiting { .. }) {
            return;
        }
    }
    panic!("bounded instruction");
}
fn pending(model: &mut InstructionModel, id: Processor, address: u32) -> Request {
    let mut grant = false;
    for _ in 0..10 {
        let Step::Waiting { request, .. } = model.advance(id, grant).unwrap() else {
            panic!("expected pending communication");
        };
        if request.address == address && request.kind == AccessKind::Data {
            return request;
        }
        grant = true;
    }
    panic!("bounded request");
}
fn port(model: &mut InstructionModel, index: usize) -> Port<'_> {
    Port {
        inner: initialization::Port {
            inner: cache::Port {
                sdram_write_through: false,
                rom_rv: false,
                boot: &model.boot[index],
                save: None,
                cartridge: model.cartridge.as_deref().unwrap(),
                binding: model.bindings[index],
                sdram: &mut model.sdram,
                communication: &mut model.communication,
                pending: &mut model.pending[index],
                cache: &mut model.cache.as_mut().unwrap()[index],
                granted: true,
            },
            controller: model.initialization.as_mut().unwrap(),
            processor: index,
        },
        control: model.control.as_mut().unwrap(),
        processor: index,
    }
}
fn restored(model: &InstructionModel, id: Processor, address: u32, digest: &mut Sha256) {
    let bytes = model.encode_state().unwrap();
    for grant in [false, true] {
        let mut copy = fresh(address);
        copy.decode_state(&bytes).unwrap();
        let mut expected = model.clone();
        assert_eq!(copy.advance(id, grant), expected.advance(id, grant));
        assert_eq!(copy, expected);
        digest.update(copy.encode_state().unwrap());
    }
    let mut bad = bytes.clone();
    let offset = bad.len() - 2 + id.index();
    bad[offset] = 0;
    let mut copy = fresh(address);
    let before = copy.clone();
    assert!(copy.decode_state(&bad).is_err());
    assert_eq!(copy, before);
    let mut wrong_role = bytes.clone();
    wrong_role[bytes.len() - 2 + (id.index() ^ 1)] = 1;
    assert!(copy.decode_state(&wrong_role).is_err());
    assert_eq!(copy, before);
    digest.update(bytes);
}
pub(in crate::x32) fn contract() {
    let mut digest = Sha256::new();
    for address in (0x20004020..=0x2000402c).step_by(4) {
        for id in [Processor::Master, Processor::Slave] {
            let mut model = fresh(address);
            for _ in 0..9 {
                retire(&mut model, id);
            }
            assert_eq!(model.registers(id).pc, 0x110);
            let request = pending(&mut model, id, address);
            assert_eq!(request.write, Some(0x1234abcd));
            let before = model.clone();
            for (request, token) in [
                (request, 2),
                (
                    Request {
                        width: Width::Word,
                        ..request
                    },
                    1,
                ),
                (
                    Request {
                        kind: AccessKind::Fetch,
                        ..request
                    },
                    1,
                ),
                (
                    Request {
                        write: None,
                        ..request
                    },
                    1,
                ),
                (
                    Request {
                        address: address + 4,
                        ..request
                    },
                    1,
                ),
            ] {
                assert_eq!(
                    port(&mut model, id.index()).poll(request, token),
                    Reply::Fault(BusError::InvalidContinuation)
                );
                assert_eq!(model, before);
            }
            assert!(matches!(
                model.advance(id, false).unwrap(),
                Step::Waiting { .. }
            ));
            assert_eq!(model.communication, [0; 16]);
            restored(&model, id, address, &mut digest);
            let cache = model.cache.as_ref().unwrap()[id.index()].clone();
            retire(&mut model, id);
            assert_eq!(model.cache.as_ref().unwrap()[id.index()], cache);
            let main = 0xa15120 + address - 0x20004020;
            assert_eq!(model.read_main_communication(main, Width::Word), Ok(0x1234));
            assert_eq!(
                model.read_main_communication(main + 2, Width::Word),
                Ok(0xabcd)
            );
            assert_eq!(
                model.read_main_communication(main, Width::Long),
                Err(BusError::CommunicationWidth)
            );
            pending(&mut model, id, address);
            let output = model.registers(id).r[2];
            assert!(matches!(
                model.advance(id, false).unwrap(),
                Step::Waiting { .. }
            ));
            assert_eq!(model.registers(id).r[2], output);
            model
                .write_main_communication(main, Width::Word, 0xcdef)
                .unwrap();
            model
                .write_main_communication(main + 2, Width::Word, 0x1357)
                .unwrap();
            assert!(matches!(
                model.advance(id, false).unwrap(),
                Step::Waiting { .. }
            ));
            restored(&model, id, address, &mut digest);
            let cache = model.cache.as_ref().unwrap()[id.index()].clone();
            retire(&mut model, id);
            assert_eq!(model.registers(id).r[2], 0xcdef1357);
            assert_eq!(model.cache.as_ref().unwrap()[id.index()], cache);
            digest.update(model.encode_state().unwrap());
        }
    }
    for address in [0x2000401c, 0x20004022, 0x2000402e, 0x20004030, 0x4020] {
        let mut model = fresh(address);
        let before = model.clone();
        let request = Request {
            address,
            width: Width::Long,
            kind: AccessKind::Data,
            write: Some(0x12345678),
        };
        assert!(matches!(
            port(&mut model, 0).begin(request),
            Reply::Fault(_)
        ));
        assert_eq!(model, before);
    }
    let receipt = digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<Vec<_>>()
        .join("");
    #[cfg(not(target_arch = "wasm32"))]
    println!("X32_435_COMMUNICATION={receipt}");
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_test::console_log!("X32_435_COMMUNICATION={receipt}");
}
