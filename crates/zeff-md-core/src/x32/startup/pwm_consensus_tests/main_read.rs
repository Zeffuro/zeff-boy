use super::*;
use crate::{Emulator, LoadConfig, Region};

fn fresh_main() -> Emulator {
    let program = [
        0x13fc_u16, 1, 0xa1, 0x5101, 0x13fc, 3, 0xa1, 0x5101, 0x33fc, 5, 0xa1, 0x5130, 0x3039,
        0xa1, 0x5130, 0x4e71, 0x60fc,
    ];
    let mut words = Vec::new();
    for (index, word) in program.into_iter().enumerate() {
        words.extend([0x33fc, word, 0xff, index as u16 * 2]);
    }
    words.extend([0x4ef9, 0xff, 0]);
    let mut rom = vec![0; 0x1000];
    rom[..4].copy_from_slice(&0xff1000_u32.to_be_bytes());
    rom[4..8].copy_from_slice(&0x200_u32.to_be_bytes());
    rom[0x100..0x110].copy_from_slice(b"SEGA MEGA DRIVE ");
    for (index, word) in words.into_iter().enumerate() {
        rom[0x200 + index * 2..0x202 + index * 2].copy_from_slice(&word.to_be_bytes());
    }
    let mut boot = vec![0; 256];
    boot[..4].copy_from_slice(&0x80_u32.to_be_bytes());
    boot[4..8].copy_from_slice(&0x2603fff0_u32.to_be_bytes());
    boot[0x80..0x84].copy_from_slice(&[0xaf, 0xfe, 0, 9]);
    let model = InstructionModel::new(boot.clone(), boot, vec![0; SDRAM_BYTES], [0; 16]).unwrap();
    Emulator::new_synthetic_x32_blank_video_post_ready(
        rom,
        LoadConfig {
            region: Region::NtscUs,
            concurrent_sound: true,
        },
        model,
        vec![0; 256],
        MainPostReadyConfig {
            peripherals: PwmStartupConfig {
                timers: Policy::CompatibleActiveTimersQuiescentAdapter,
                pwm: policy(),
            },
            unused_sh2_upper: 0,
            unused_main_lower: 0,
        },
        BlankVideoConfig {
            policy: BlankVideoPolicy::FunctionalSevenPlusThreeWordsNextAddress,
            unused_main_upper: 0,
            unused_bitmap_upper: 0,
            unused_frame_lower: 0,
        },
    )
    .unwrap()
}

pub(super) fn contract(digest: &mut Sha256) {
    let mut machine = fresh_main();
    for _ in 0..100 {
        if machine.registers().pc == 0xff0018 {
            break;
        }
        machine.step_instruction().unwrap();
    }
    assert_eq!(machine.registers().pc, 0xff0018);
    let before = machine.synthetic_x32().unwrap().pwm_snapshot().unwrap();
    assert_eq!(before.control, 5);
    let saved = machine.encode_frontend_state().unwrap();
    let mut copy = fresh_main();
    copy.decode_frontend_state(&saved).unwrap();
    assert_eq!(machine.step_instruction(), copy.step_instruction());
    assert_eq!(machine.registers().pc, 0xff001e);
    assert_eq!(machine.registers().d[0] & 0xffff, 0xa055);
    assert_eq!(
        machine.synthetic_x32().unwrap().pwm_snapshot().unwrap(),
        before
    );
    assert_eq!(
        machine.encode_frontend_state().unwrap(),
        copy.encode_frontend_state().unwrap()
    );
    for _ in 0..8 {
        assert_eq!(machine.step_instruction(), copy.step_instruction());
        assert_eq!(
            machine.encode_frontend_state().unwrap(),
            copy.encode_frontend_state().unwrap()
        );
    }
    digest.update(saved);
    digest.update(machine.encode_frontend_state().unwrap());
}
