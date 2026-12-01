use super::*;
use sha2::{Digest, Sha256};
use zeff_sh2::bus::{Bus, Reply};

mod main_read;
mod stereo_write;

fn policy() -> pwm::Policy {
    pwm::Policy::FunctionalConsensusMonoWaitControlBytesRestartPhase {
        status_unused: 0x12ab,
        control_unused: 0xa050,
    }
}
fn request(address: u32, width: Width, write: Option<u32>) -> Request {
    Request {
        address,
        width,
        kind: AccessKind::Data,
        write,
    }
}
fn fresh(operation: Request) -> InstructionModel {
    let mut boot = vec![0; 0x180];
    for (offset, value) in [
        (0, 0x100_u32),
        (4, 0x2603fff0),
        (0x140, operation.address),
        (0x144, operation.write.unwrap_or(0)),
    ] {
        boot[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
    }
    let opcode = match (operation.width, operation.write.is_some()) {
        (Width::Byte, true) => 0x2100,
        (Width::Long, true) => 0x2102,
        (Width::Word, false) => 0x6011,
        (Width::Byte, false) => 0x6010,
        _ => unreachable!(),
    };
    for (index, word) in [0xd10f_u16, 0xd010, opcode, 0xaffe, 9]
        .into_iter()
        .enumerate()
    {
        boot[0x100 + 2 * index..0x102 + 2 * index].copy_from_slice(&word.to_be_bytes());
    }
    let mut model =
        InstructionModel::new(boot.clone(), boot, vec![0; SDRAM_BYTES], [0; 16]).unwrap();
    model.bind_cartridge(vec![0; 0x1000].into()).unwrap();
    model.enable_cache().unwrap();
    model.enable_initialization().unwrap();
    model.enable_control_boundary(vec![0; 256], 0).unwrap();
    model
        .enable_startup_boundary(Policy::CompatibleActiveTimersQuiescentAdapter)
        .unwrap();
    model.enable_pwm_boundary(policy()).unwrap();
    model.enable_main_boundary(0).unwrap();
    model
        .enable_blank_video(
            BlankVideoConfig {
                policy: BlankVideoPolicy::FunctionalSevenPlusThreeWordsNextAddress,
                unused_main_upper: 0,
                unused_bitmap_upper: 0,
                unused_frame_lower: 0,
            },
            false,
        )
        .unwrap();
    model.write_main_control(0xa15101, 1).unwrap();
    model.write_main_control(0xa15101, 3).unwrap();
    model
}
fn write(model: &mut InstructionModel, address: u32, value: u32) {
    assert_eq!(
        tests::port(model, 0, true).begin(request(address, Width::Word, Some(value))),
        Reply::Ready(0)
    );
}
fn restored(model: &InstructionModel, operation: Request) -> InstructionModel {
    let mut copy = fresh(operation);
    copy.decode_state(&model.encode_state().unwrap()).unwrap();
    assert_eq!(copy, *model);
    copy
}
fn futures(model: &InstructionModel, operation: Request, role: Processor) {
    let mut copy = restored(model, operation);
    let mut expected = model.clone();
    for clocks in [0, 1, 0, 3, 2, 0, 5, 1] {
        copy.advance_initialization_clocks(clocks).unwrap();
        expected.advance_initialization_clocks(clocks).unwrap();
        assert_eq!(
            copy.advance(role, clocks != 0),
            expected.advance(role, clocks != 0)
        );
        assert_eq!(copy, expected);
    }
}
pub(super) fn contract() {
    stereo_write::contract();
    let mut digest = Sha256::new();
    pwm::consensus_contract(&mut digest);
    for role in [Processor::Master, Processor::Slave] {
        for (address, width, value) in [
            (0x20004034, Width::Byte, 0xffffff92),
            (0x20004035, Width::Byte, 0xffffffab),
            (0x20004036, Width::Byte, 0x12),
            (0x20004037, Width::Byte, 0xffffffab),
            (0x20004030, Width::Word, 0xffffa255),
        ] {
            let operation = request(address, width, None);
            let mut model = fresh(operation);
            write(&mut model, 0x20004030, 0x205);
            for sample in [1, 2, 3] {
                write(&mut model, 0x20004034, sample);
            }
            write(&mut model, 0x20004036, 4);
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
            let mut model = restored(&model, operation);
            let before = model.pwm_snapshot().unwrap();
            tests::retire(&mut model, role);
            assert_eq!(model.registers(role).r[0], value);
            assert_eq!(model.pwm_snapshot().unwrap(), before);
            digest.update(model.encode_state().unwrap());
        }
        for width in [Width::Word, Width::Byte] {
            let operation = request(0x20004038, width, None);
            let mut model = fresh(operation);
            write(&mut model, 0x20004030, 0x105);
            write(&mut model, 0x20004032, 2);
            write(&mut model, 0x20004034, 3);
            write(&mut model, 0x20004036, 5);
            write(&mut model, 0x20004036, 7);
            for _ in 0..3 {
                tests::retire(&mut model, role);
            }
            assert_eq!(
                tests::pending(&mut model, role, operation.address),
                operation
            );
            digest.update(model.encode_state().unwrap());
            futures(&model, operation, role);
            let mut model = restored(&model, operation);
            model.advance_initialization_clocks(1).unwrap();
            assert_eq!(model.pwm_snapshot().unwrap().queued, [0, 1]);
            for grant in [false, true, true] {
                let before = model.clone();
                assert!(
                    matches!(model.advance(role, grant).unwrap(), Step::Waiting { request, token: 1, .. } if request == operation)
                );
                assert_eq!(model, before);
            }
            let model = restored(&model, operation);
            digest.update(model.encode_state().unwrap());
            futures(&model, operation, role);
            let mut model = model;
            let peer = 1 - role.index();
            assert_eq!(
                tests::port(&mut model, peer, true).begin(request(
                    0x20004034,
                    Width::Word,
                    Some(9)
                )),
                Reply::Ready(0)
            );
            assert_eq!(model.pwm_snapshot().unwrap().queued, [1, 1]);
            let mut peer_copy = restored(&model, operation);
            let before = peer_copy.pwm_snapshot().unwrap();
            tests::retire(&mut peer_copy, role);
            assert_eq!(
                peer_copy.registers(role).r[0],
                if width == Width::Word { 0x12ab } else { 0x12 }
            );
            assert_eq!(peer_copy.pwm_snapshot().unwrap(), before);
            model.advance_initialization_clocks(1).unwrap();
            let before = model.pwm_snapshot().unwrap();
            assert_eq!(before.queued, [0, 0]);
            tests::retire(&mut model, role);
            assert_eq!(model.pwm_snapshot().unwrap(), before);
            assert_eq!(
                model.registers(role).r[0],
                if width == Width::Word { 0x52ab } else { 0x52 }
            );
            digest.update(model.encode_state().unwrap());
            futures(&model, operation, role);
        }
        let operation = request(0x20004030, Width::Byte, Some(1));
        let mut model = fresh(operation);
        write(&mut model, 0x20004030, 0x305);
        write(&mut model, 0x20004032, 10);
        model.advance_initialization_clocks(3).unwrap();
        for _ in 0..3 {
            tests::retire(&mut model, role);
        }
        assert_eq!(
            tests::pending(&mut model, role, operation.address),
            operation
        );
        futures(&model, operation, role);
        let mut copy = restored(&model, operation);
        tests::retire(&mut copy, role);
        let state = copy.pwm_snapshot().unwrap();
        assert_eq!(
            (state.control, state.phase, state.interrupt_divider),
            (0x105, 0, 0)
        );
        digest.update(copy.encode_state().unwrap());
        futures(&copy, operation, role);
    }
    let operation = request(0x20004038, Width::Word, None);
    let mut model = fresh(operation);
    write(&mut model, 0x20004030, 0x205);
    for address in [0xa15130, 0xa15131] {
        let before = model.clone();
        assert_eq!(
            model.write_main_special(request(address, Width::Byte, Some(1))),
            Err(BusError::PwmProfileUnavailable)
        );
        assert_eq!(model, before);
    }
    model
        .write_main_special(request(0xa15130, Width::Word, Some(0xa)))
        .unwrap();
    assert_eq!(model.pwm_snapshot().unwrap().control, 0x20a);
    let before = model.clone();
    assert_eq!(
        model
            .read_main_special(0xa15130, Width::Word)
            .unwrap()
            .unwrap(),
        0xa25a
    );
    assert_eq!(model, before);
    write(&mut model, 0x20004034, 1);
    let before = model.clone();
    assert_eq!(
        model.preflight_main_special(request(0xa15138, Width::Word, None)),
        Err(BusError::PwmProfileUnavailable)
    );
    assert_eq!(model, before);
    assert_eq!(
        model
            .read_main_special(0xa15139, Width::Byte)
            .unwrap()
            .unwrap(),
        0xab
    );
    digest.update(model.encode_state().unwrap());
    main_read::contract(&mut digest);
    let receipt = digest
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    #[cfg(not(target_arch = "wasm32"))]
    println!("X32_446_PWM={receipt}");
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_test::console_log!("X32_446_PWM={receipt}");
}
