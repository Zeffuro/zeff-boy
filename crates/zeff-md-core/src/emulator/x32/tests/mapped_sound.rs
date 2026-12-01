use super::*;
mod selector;

fn sound_program(banked: bool) -> Vec<u8> {
    let bank = if banked { 0x120_u16 } else { 0x110 };
    let mut code = Vec::new();
    for bit in 0..9 {
        code.extend([0x3e, ((bank >> bit) & 1) as u8, 0x32, 0, 0x60]);
    }
    code.extend(if banked {
        [0xed, 0x4b, 0, 0x80]
    } else {
        [0xed, 0x4b, 0x5e, 0xc3]
    });
    if banked {
        code.extend([0x18, 0xfa]);
    } else {
        code.extend([
            0x3e, 0x9a, 0x32, 0x11, 0x7f, 0x3e, 0x2a, 0x32, 0, 0x40, 0x3e, 0x66, 0x32, 1, 0x40,
            0x76,
        ]);
    }
    code
}
fn image(banked: bool) -> Vec<u8> {
    let mut stub = vec![
        0x33fc, 0x0100, 0x00a1, 0x1100, 0x33fc, 0x0100, 0x00a1, 0x1200, 0x0839, 0, 0x00a1, 0x1100,
        0x66f6,
    ];
    for (offset, byte) in sound_program(banked).into_iter().enumerate() {
        stub.extend([0x13fc, u16::from(byte), 0x00a0, offset as u16]);
    }
    stub.extend([
        0x33fc, 0, 0x00a1, 0x1200, 0x13fc, 1, 0x00a1, 0x5101, 0x13fc, 3, 0x00a1, 0x5101, 0x33fc, 0,
        0x00a1, 0x1100, 0x33fc, 0x0100, 0x00a1, 0x1200,
    ]);
    if banked {
        stub.extend([0x13fc, 0, 0x00a1, 0x5105, 0x13fc, 1, 0x00a1, 0x5105, 0x60ee]);
    } else {
        stub.extend([0x3839, 0x0088, 0x435e, 0x4e71, 0x60fc]);
    }
    let mut main = Vec::new();
    for (i, word) in stub.into_iter().enumerate() {
        main.extend([0x33fc, word, 0x00ff, i as u16 * 2]);
    }
    main.extend([0x4ef9, 0x00ff, 0]);
    let mut bytes = rom(&main);
    bytes.resize(0x300000, 0);
    bytes[0x100..0x110].copy_from_slice(b"SEGA 32X        ");
    bytes[0x435e..0x4360].copy_from_slice(&[0x42, 0xa5]);
    bytes[0x100000..0x100002].copy_from_slice(&[0x27, 0x96]);
    bytes
}
fn fresh(banked: bool, enabled: bool) -> Emulator {
    let mut machine = Emulator::new_synthetic_x32_main_post_ready(
        image(banked),
        LoadConfig {
            region: Region::NtscUs,
            concurrent_sound: true,
        },
        model(),
        vec![0; 256],
        crate::x32::MainPostReadyConfig {
            peripherals: crate::x32::PwmStartupConfig {
                timers: crate::x32::StartupPolicy::CompatibleActiveTimersQuiescentAdapter,
                pwm: crate::x32::PwmPolicy::RestartPhaseOnProgramming { status_unused: 0 },
            },
            unused_main_lower: 0,
            unused_sh2_upper: 0,
        },
    )
    .unwrap();
    if enabled {
        machine.enable_synthetic_x32_mapped_sound_rom().unwrap();
    }
    machine
}
fn future(machine: &Emulator, banked: bool, digest: &mut Sha256) {
    let bytes = machine.encode_frontend_state().unwrap();
    let mut copy = fresh(banked, true);
    copy.decode_frontend_state(&bytes).unwrap();
    assert_eq!(copy, *machine);
    let mut wrong = fresh(banked, false);
    let before = wrong.clone();
    assert!(wrong.decode_frontend_state(&bytes).is_err());
    assert_eq!(wrong, before);
    let mut expected = machine.clone();
    for _ in 0..8 {
        assert_eq!(copy.step_instruction(), expected.step_instruction());
        assert_eq!(copy, expected);
        assert_eq!(copy.drain_audio_samples(), expected.drain_audio_samples());
        digest.update(copy.encode_frontend_state().unwrap());
    }
    if let Some(tag) = bytes.windows(8).position(|part| part == b"X32SND01")
        && bytes[tag + 8] == 1
    {
        let mut bad = bytes.clone();
        bad[tag + 10] = 4;
        let before = copy.clone();
        assert!(copy.decode_frontend_state(&bad).is_err());
        assert_eq!(copy, before);
        if banked {
            let mut bad = bytes.clone();
            bad[tag + 10] ^= 1;
            assert!(copy.decode_frontend_state(&bad).is_err());
            assert_eq!(copy, before);
        }
    }
}
pub(super) fn contract() {
    let mut digest = Sha256::new();
    crate::hardware::sound::schedule::mapped_contract(&mut digest);
    let mut fixed = fresh(false, true);
    for _ in 0..2000 {
        fixed.step_instruction().unwrap();
        if fixed.sound_cpu().state() == zeff_z80::CpuState::Halted {
            break;
        }
    }
    fixed.bus.audio.flush_pending();
    assert_eq!(fixed.sound_bank(), 0x110);
    assert_eq!(fixed.sound_cpu().regs().bc(), 0xa542);
    assert_eq!(fixed.registers().d[4] & 65535, 0x42a5);
    assert_eq!(fixed.bus.audio.psg.debug_snapshot().volumes[0], 10);
    assert_eq!(fixed.bus.audio.opn2.debug_snapshot().dac, 0x66);
    future(&fixed, false, &mut digest);
    let before = fixed.clone();
    assert!(fixed.enable_synthetic_x32_mapped_sound_rom().is_err());
    assert_eq!(fixed, before);
    fixed.reset();
    future(&fixed, false, &mut digest);

    selector::contract(&mut digest);
    let receipt = digest
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    #[cfg(not(target_arch = "wasm32"))]
    println!("X32_448_SOUND={receipt}");
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_test::console_log!("X32_448_SOUND={receipt}");
}
