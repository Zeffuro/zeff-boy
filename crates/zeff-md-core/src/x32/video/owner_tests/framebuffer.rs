use super::*;
use crate::x32::{
    ActiveVideoConfig, AdapterInterruptConfig, AdapterInterruptPolicy, HintVectorConfig,
    HintVectorPolicy,
};

fn fresh_read(operation: Request, control: u8) -> InstructionModel {
    let mut boot = vec![0; 0x180];
    let transfer = match operation.width {
        Width::Byte => 0x6010,
        Width::Word => 0x6011,
        Width::Long => 0x6012,
    };
    let (mut literals, mut program): (Vec<(usize, u32)>, Vec<u16>) = if control & 1 == 0 {
        (
            vec![
                (0x140, 0xfffffe92),
                (0x144, operation.address & !0x20000000),
            ],
            vec![
                0xd10f,
                0xe000 | u16::from(control),
                0x2100,
                0xd10f,
                transfer,
                0xaffd,
                9,
            ],
        )
    } else {
        (
            vec![
                (0x140, 0xfffffe91),
                (0x144, 0xfffffe92),
                (0x148, operation.address & !0x20000000),
            ],
            vec![
                0xd10f,
                0xe000,
                0x2100,
                0xd10f,
                0xe000 | u16::from(control),
                0x2100,
                0xd10e,
                transfer,
                0xaffd,
                9,
            ],
        )
    };
    if let Some(value) = operation.write {
        assert_eq!(control, 0x11);
        literals.extend([(0x14c, value), (0x150, operation.address)]);
        program.truncate(8);
        program.extend([
            0xd00e,
            0xd10f,
            match operation.width {
                Width::Byte => 0x2100,
                Width::Word => 0x2101,
                Width::Long => 0x2102,
            },
            0xaffd,
            9,
        ]);
    }
    for (offset, value) in [(0, 0x100_u32), (4, 0x2603fff0)]
        .into_iter()
        .chain(literals)
    {
        boot[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
    }
    for (i, opcode) in program.into_iter().enumerate() {
        boot[0x100 + i * 2..0x102 + i * 2].copy_from_slice(&opcode.to_be_bytes());
    }
    active_model(boot.clone(), boot)
}

fn active_model(master: Vec<u8>, slave: Vec<u8>) -> InstructionModel {
    let mut model = InstructionModel::new(master, slave, vec![0; SDRAM_BYTES], [0; 16]).unwrap();
    model.bind_cartridge(vec![0; 0x1000].into()).unwrap();
    model.enable_cache().unwrap();
    model.enable_initialization().unwrap();
    model.enable_control_boundary(vec![0; 256], 0).unwrap();
    model
        .enable_startup_boundary(crate::x32::StartupPolicy::CompatibleActiveTimersQuiescentAdapter)
        .unwrap();
    model
        .enable_pwm_boundary(crate::x32::PwmPolicy::RestartPhaseOnProgramming { status_unused: 0 })
        .unwrap();
    model.enable_main_boundary(0).unwrap();
    model
        .enable_blank_video(
            BlankVideoConfig {
                policy: BlankVideoPolicy::FunctionalPeerIndependentSevenPlusThreeWordsNextAddress,
                unused_main_upper: 0,
                unused_bitmap_upper: 0,
                unused_frame_lower: 0,
            },
            false,
        )
        .unwrap();
    model
        .enable_hint_vector(HintVectorConfig {
            policy: HintVectorPolicy::FunctionalRetainedDataWords,
            initial: 0,
        })
        .unwrap();
    model
        .enable_adapter_interrupts(AdapterInterruptConfig {
            policy: AdapterInterruptPolicy::FunctionalLocalEnabledOccurrenceResetEpoch,
            unused_sh2_mask: 0,
            unused_main_command: 0,
        })
        .unwrap();
    model
        .enable_active_video(ActiveVideoConfig {
            unused_bitmap_lower: 0,
            unused_frame_upper: 0,
            undefined_irq_clear_word: 0,
        })
        .unwrap();
    model.write_main_control(0xa15101, 1).unwrap();
    model.write_main_control(0xa15101, 3).unwrap();
    for word in 0..8 {
        model
            .write_main_special(request(
                0x840000 + word * 2,
                Width::Word,
                Some(0x9100 + word),
            ))
            .unwrap();
    }
    model
        .write_main_special(request(0xa15100, Width::Byte, Some(0x80)))
        .unwrap();
    model
}

fn fresh_roundtrip(
    model: &InstructionModel,
    operation: Request,
    control: u8,
    role: Processor,
    digest: &mut Sha256,
) {
    let state = model.encode_state().unwrap();
    let mut restored = fresh_read(operation, control);
    restored.decode_state(&state).unwrap();
    assert_eq!(restored, *model);
    let mut original = model.clone();
    for grant in [false, true, false, true, true, true, false, true] {
        assert_eq!(restored.advance(role, grant), original.advance(role, grant));
        assert_eq!(restored, original);
    }
    digest.update(state);
}

fn malformed(model: &InstructionModel, operation: Request, control: u8) {
    let state = model.encode_state().unwrap();
    let tail = state
        .windows(8)
        .position(|bytes| bytes == b"X32FBR01")
        .unwrap();
    for (offset, value) in [(8, 0), (13, 3), (14, 3), (15, 4), (16, 8), (31, 1)] {
        let mut bad = state.clone();
        bad[tail + offset] = value;
        let mut restored = fresh_read(operation, control);
        let before = restored.clone();
        assert!(restored.decode_state(&bad).is_err());
        assert_eq!(restored, before);
    }
    let mut duplicate = state.clone();
    duplicate.extend_from_slice(&state[tail..]);
    for bad in [&state[..tail], duplicate.as_slice()] {
        let mut restored = fresh_read(operation, control);
        let before = restored.clone();
        assert!(restored.decode_state(bad).is_err());
        assert_eq!(restored, before);
    }
}

fn fill_waits_for_palette_long() {
    let palette = request(0x20004254, Width::Long, Some(0x1234abcd));
    let fill = request(0x20004108, Width::Word, Some(0x0202));
    let fresh = || active_model(write_boot(palette), write_boot(fill));
    let mut model = fresh();
    for (address, value) in [(0x20004106, 0x7829), (0x20004104, 5)] {
        model
            .video
            .as_mut()
            .unwrap()
            .access(Side::Sh2, request(address, Width::Word, Some(value)))
            .unwrap();
    }
    pending(&mut model, Processor::Master, palette);
    assert!(matches!(
        model.advance(Processor::Master, true).unwrap(),
        Step::Waiting { request, .. } if request == palette
    ));
    pending(&mut model, Processor::Slave, fill);
    let mut restored = fresh();
    restored
        .decode_state(&model.encode_state().unwrap())
        .unwrap();
    assert_eq!(model, restored);
    assert!(matches!(
        restored.advance(Processor::Slave, true).unwrap(),
        Step::Waiting { request, .. } if request == fill
    ));
    let video = restored.video.as_ref().unwrap();
    assert_eq!(&video.palette[42..44], &[0x1234, 0]);
    assert!(!video.busy());

    finish(&mut restored, Processor::Master, 0x2102);
    let video = restored.video.as_ref().unwrap();
    assert_eq!(&video.palette[42..44], &[0x1234, 0xabcd]);
    assert!(!video.busy());

    finish(&mut restored, Processor::Slave, 0x2101);
    assert_eq!(
        restored.video.as_ref().unwrap().snapshot().busy_remaining,
        25
    );
    restored.advance_initialization_clocks(25).unwrap();
    assert_eq!(
        &restored.video.as_ref().unwrap().banks[1][0x7829..0x782f],
        &[0x0202; 6]
    );
}

pub(in crate::x32) fn contract(digest: &mut Sha256) {
    fill_waits_for_palette_long();
    for role in [Processor::Master, Processor::Slave] {
        for control in [0x10, 0x15, 0x11] {
            for operation in [
                request(0x04000000, Width::Byte, None),
                request(0x04000001, Width::Byte, None),
                request(0x04000006, Width::Word, None),
                request(0x0400000c, Width::Long, None),
            ] {
                let mut model = fresh_read(operation, control);
                let storage = model.clone();
                for _ in 0..64 {
                    let grant = control & 1 == 0 || model.registers(role).pc != 0x10e;
                    if matches!(model.advance(role, grant).unwrap(),
                        Step::Waiting { request, token: 1 } if request == operation)
                    {
                        break;
                    }
                }
                assert_eq!(model.pending[role.index()], Some(operation));
                assert_eq!(
                    model.control.as_ref().unwrap().active[role.index()],
                    control & 1 != 0
                );
                malformed(&model, operation, control);
                let before = model.clone();
                assert_eq!(
                    port(&mut model, role, true).poll(operation, 2),
                    Reply::Fault(BusError::InvalidContinuation)
                );
                assert_eq!(model, before);
                let wrong = Request {
                    address: operation.address ^ 0x10,
                    ..operation
                };
                assert_eq!(
                    port(&mut model, role, true).poll(wrong, 1),
                    Reply::Fault(BusError::InvalidContinuation)
                );
                assert_eq!(model, before);
                let peer = model.cpus[1 - role.index()].clone();
                let peer_cache = model.cache.as_ref().unwrap()[1 - role.index()].clone();
                let beats = if control == 0x11 {
                    8
                } else if operation.width == Width::Long {
                    2
                } else {
                    1
                };
                for beat in 0..beats {
                    fresh_roundtrip(&model, operation, control, role, digest);
                    let before = model.clone();
                    assert!(
                        matches!(model.advance(role, false).unwrap(), Step::Waiting { request, token: 1 } if request == operation)
                    );
                    assert_eq!(model, before);
                    let result = model.advance(role, true).unwrap();
                    assert!(Arc::ptr_eq(&model.sdram, &storage.sdram));
                    for bank in 0..2 {
                        assert!(Arc::ptr_eq(
                            &model.video.as_ref().unwrap().banks[bank],
                            &storage.video.as_ref().unwrap().banks[bank],
                        ));
                    }
                    if beat + 1 == beats {
                        let opcode = match operation.width {
                            Width::Byte => 0x6010,
                            Width::Word => 0x6011,
                            Width::Long => 0x6012,
                        };
                        assert!(
                            matches!(result, Step::Instruction { opcode: actual, .. } if actual == opcode)
                        );
                    } else {
                        assert!(
                            matches!(result, Step::Waiting { request, token: 1 } if request == operation)
                        );
                    }
                }
                let expected = match (operation.address, operation.width) {
                    (0x04000000, Width::Byte) => 0xffffff91,
                    (0x04000001, Width::Byte) => 0,
                    (0x04000006, Width::Word) => 0xffff9103,
                    (0x0400000c, Width::Long) => 0x91069107,
                    _ => unreachable!(),
                };
                assert_eq!(model.registers(role).r[0], expected);
                assert_eq!(model.cpus[1 - role.index()], peer);
                assert_eq!(model.cache.as_ref().unwrap()[1 - role.index()], peer_cache);
                fresh_roundtrip(&model, operation, control, role, digest);
                assert!(
                    !model
                        .encode_state()
                        .unwrap()
                        .windows(8)
                        .any(|tag| tag == b"X32FBR01")
                );
            }
        }
    }
}

mod write;
pub(in crate::x32) use write::contract as write_contract;
