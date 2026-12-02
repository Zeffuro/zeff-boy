use super::*;
use crate::x32::{
    BlankVideoConfig, BlankVideoPolicy, HintVectorConfig, HintVectorPolicy, video::system::System,
};

const CONTROL: u32 = 0x44e5;
const DATA: [u16; 4] = [0x1023, 0x4578, 0x9abc, 0xdef0];
const NEXT: [u16; 4] = [0xa1b2, 0xc3d4, 0x0123, 0x4567];

fn fixture() -> (InstructionModel, u32) {
    let (boot, enable_pc) = firmware_transfer(TCR, System::SH2_DREQ_FIFO, 8, CONTROL, 8, 16);
    let mut model =
        InstructionModel::new(boot.clone(), boot, vec![0; SDRAM_BYTES], [0; 16]).unwrap();
    model.bind_cartridge(vec![0; 0x1000].into()).unwrap();
    model.enable_cache().unwrap();
    model.enable_initialization().unwrap();
    model.enable_control_boundary(vec![0; 256], 0).unwrap();
    model
        .enable_startup_boundary(StartupPolicy::CompatibleActiveTimersQuiescentAdapter)
        .unwrap();
    model
        .enable_pwm_boundary(PwmPolicy::RestartPhaseOnProgramming { status_unused: 0 })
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
            initial: 0,
            policy: HintVectorPolicy::FunctionalRetainedSupervisorVectorReads,
        })
        .unwrap();
    model.write_main_control(0xa15101, 1).unwrap();
    model.write_main_control(0xa15101, 3).unwrap();
    (model, enable_pc)
}

fn main_write(model: &mut InstructionModel, address: u32, value: u16) {
    model
        .write_main_special(Request {
            address,
            width: Width::Word,
            kind: AccessKind::Data,
            write: Some(u32::from(value)),
        })
        .unwrap();
}

pub(super) fn contract() {
    let (mut model, pc) = fixture();
    for _ in 0..80 {
        if model.registers(CPU).pc == pc {
            break;
        }
        retire(&mut model);
    }
    assert_eq!(model.registers(CPU).pc, pc);
    assert!(matches!(
        retire(&mut model),
        Step::Instruction { opcode: 0x2102, .. }
    ));
    main_write(&mut model, 0xa15110, 8);
    main_write(&mut model, 0xa15106, 4);
    for data in DATA[..3].iter().copied() {
        main_write(&mut model, 0xa15112, data);
        model.advance(CPU, true).unwrap();
        assert_eq!(read_dma(&model, TCR), 8);
    }
    main_write(&mut model, 0xa15112, DATA[3]);
    assert_eq!(model.bootstrap_system_snapshot().unwrap().words, 4);
    for _ in 0..3 {
        model.advance_initialization_clocks(1).unwrap();
        model.advance(CPU, true).unwrap();
        assert_eq!(read_dma(&model, TCR), 8);
    }
    model.advance_initialization_clocks(4 * 0x59 - 3).unwrap();
    model.advance(CPU, false).unwrap();
    assert_eq!(read_dma(&model, TCR), 8);
    model.advance(CPU, true).unwrap();
    assert_eq!(read_dma(&model, TCR), 8);
    assert_eq!(read_dma(&model, DAR), DESTINATION);
    assert_eq!(words(&model, DESTINATION), [0; 3]);
    model.advance(CPU, true).unwrap();
    assert_eq!(read_dma(&model, TCR), 7);
    assert_eq!(words(&model, DESTINATION), [0x1023_0000, 0, 0]);
    for data in NEXT[..3].iter().copied() {
        main_write(&mut model, 0xa15112, data);
    }
    let state = model.encode_state().unwrap();
    let (mut copy, _) = fixture();
    copy.decode_state(&state).unwrap();
    assert_eq!(copy, model);
    let mut invalid = state;
    let phase = invalid
        .windows(8)
        .position(|tag| tag == b"X32DRQ02")
        .unwrap()
        + crate::x32::video::system::DREQ_STATE_BYTES
        - 1;
    invalid[phase] = 5;
    assert!(copy.decode_state(&invalid).is_err());
    assert_eq!(copy, model);
    for remaining in (4..7).rev() {
        for _ in 0..3 {
            tick(&mut model, &mut copy, true);
            assert_eq!(read_dma(&model, TCR), remaining + 1);
        }
        tick(&mut model, &mut copy, true);
        assert_eq!(read_dma(&model, TCR), remaining);
    }
    for _ in 0..8 {
        tick(&mut model, &mut copy, true);
        assert_eq!(read_dma(&model, TCR), 4);
    }
    assert_eq!(words(&model, DESTINATION), [0x1023_4578, 0x9abc_def0, 0]);
    main_write(&mut model, 0xa15112, NEXT[3]);
    main_write(&mut copy, 0xa15112, NEXT[3]);
    assert_eq!(model.bootstrap_system_snapshot().unwrap().words, 0);
    for _ in 0..3 {
        tick(&mut model, &mut copy, true);
        assert_eq!(read_dma(&model, TCR), 4);
    }
    let mut completed = 0;
    for _ in 0..128 {
        if matches!(
            tick(&mut model, &mut copy, true),
            Step::Interrupt { interrupt: IRQ, .. }
        ) {
            completed += 1;
        }
    }
    assert_eq!(completed, 1);
    assert_eq!(
        words(&model, DESTINATION),
        [0x1023_4578, 0x9abc_def0, 0xa1b2_c3d4]
    );
    assert_eq!(
        words(&model, DESTINATION + 8),
        [0xa1b2_c3d4, 0x0123_4567, GUARD]
    );
    assert_eq!(read_dma(&model, SAR), System::SH2_DREQ_FIFO);
    assert_eq!(read_dma(&model, DAR), DESTINATION + 16);
    assert_eq!(model.registers(CPU).r[6..10], [6, 0, 0x3a, 0x56]);
}
