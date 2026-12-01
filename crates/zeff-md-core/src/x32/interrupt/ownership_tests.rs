use super::*;
use crate::x32::{
    BlankVideoConfig, BlankVideoPolicy, HintVectorConfig, HintVectorPolicy, InstructionModel,
    Processor, SDRAM_BYTES, StartupPolicy,
};
use zeff_sh2::Step;

fn fresh() -> InstructionModel {
    fresh_with_combined(0x8200)
}
fn fresh_with_combined(value: u32) -> InstructionModel {
    let mut boot = vec![0; 0x180];
    for (offset, value) in [
        (0, 0x100_u32),
        (4, 0x2603fff0),
        (0x140, 0x20004001),
        (0x144, 0x20004000),
        (0x148, value),
    ] {
        boot[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
    }
    for (index, opcode) in [
        0xd10f_u16, 0xe002, 0x2100, 0xd10f, 0xd00f, 0x2101, 0xaffe, 9,
    ]
    .into_iter()
    .enumerate()
    {
        boot[0x100 + index * 2..0x102 + index * 2].copy_from_slice(&opcode.to_be_bytes());
    }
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
                policy: BlankVideoPolicy::FunctionalSevenPlusThreeWordsNextAddress,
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
        .enable_adapter_interrupts(Config {
            policy: Policy::FunctionalLocalEnabledOccurrenceResetEpoch,
            unused_sh2_mask: 0,
            unused_main_command: 0,
        })
        .unwrap();
    model.write_main_control(0xa15101, 1).unwrap();
    model.write_main_control(0xa15101, 3).unwrap();
    model
}

pub(super) fn contract(digest: &mut Sha256) {
    reserved_module_contract();
    let mut model = fresh();
    let target = request(0x20004000, Width::Word, Some(0x8200));
    let mut found = false;
    for index in 0..64 {
        if let Step::Waiting { request, token } =
            model.advance(Processor::Master, index % 2 != 0).unwrap()
            && request == target
        {
            assert_eq!(token, 1);
            found = true;
            break;
        }
    }
    assert!(found);
    assert_eq!(model.adapter_interrupt_snapshot().unwrap().masks, [2, 0]);
    assert!(!model.blank_video_snapshot().unwrap().fm);
    model.validate_owner().unwrap();
    let bytes = model.encode_state().unwrap();
    let mut forged = bytes.clone();
    let tail = |tag: &[u8]| {
        bytes
            .windows(tag.len())
            .rposition(|part| part == tag)
            .unwrap()
            + tag.len()
    };
    // Reassign the real CPU request to the older FM-only route, which would omit mask disable.
    forged[tail(b"X32IRQ01") + 9] = 0;
    forged[tail(b"X32VID01") + 24] = 1;
    let mut rejected = model.clone();
    assert!(rejected.decode_state(&forged).is_err());
    assert_eq!(rejected, model);
    let mut restored = fresh();
    restored.decode_state(&bytes).unwrap();
    assert_eq!(restored, model);
    let mut completed = false;
    for _ in 0..8 {
        let step = model.advance(Processor::Master, true).unwrap();
        assert_eq!(restored.advance(Processor::Master, true).unwrap(), step);
        assert_eq!(restored, model);
        if matches!(step, Step::Instruction { opcode: 0x2101, .. }) {
            completed = true;
            break;
        }
    }
    assert!(completed);
    assert_eq!(model.adapter_interrupt_snapshot().unwrap().masks, [0, 0]);
    assert!(model.blank_video_snapshot().unwrap().fm);
    digest.update(model.encode_state().unwrap());
}

fn reserved_module_contract() {
    for role in [Processor::Master, Processor::Slave] {
        let mut model = fresh_with_combined(0x8104);
        let target = request(0x20004000, Width::Word, Some(0x8104));
        let mut found = false;
        for index in 0..64 {
            if matches!(model.advance(role, index % 2 != 0).unwrap(), Step::Waiting { request, .. } if request == target)
            {
                found = true;
                break;
            }
        }
        assert!(found);
        let bytes = model.encode_state().unwrap();
        let mut copy = fresh_with_combined(0x8104);
        copy.decode_state(&bytes).unwrap();
        assert_eq!(copy, model);
        for grant in [false, false, true, true, false, true, true, true] {
            assert_eq!(copy.advance(role, grant), model.advance(role, grant));
            assert_eq!(copy, model);
            copy.encode_state().unwrap();
        }
        assert!(model.blank_video_snapshot().unwrap().fm);
        assert_eq!(
            model.adapter_interrupt_snapshot().unwrap().masks[role.index()],
            4
        );
        assert_eq!(
            model.adapter_interrupt_snapshot().unwrap().masks[1 - role.index()],
            0
        );
    }
}
