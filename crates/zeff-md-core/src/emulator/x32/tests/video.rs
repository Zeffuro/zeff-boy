use super::*;
use zeff_sh2::bus::{AccessKind as ShKind, Request};

fn video_config() -> crate::x32::BlankVideoConfig {
    crate::x32::BlankVideoConfig {
        policy: crate::x32::BlankVideoPolicy::FunctionalSevenPlusThreeWordsNextAddress,
        unused_main_upper: 0x24,
        unused_bitmap_upper: 0x12,
        unused_frame_lower: 0x80,
    }
}
fn fresh() -> Emulator {
    fresh_with_payload(None)
}
fn fresh_with_payload(payload: Option<u16>) -> Emulator {
    let main = crate::x32::MainPostReadyConfig {
        peripherals: crate::x32::PwmStartupConfig {
            timers: crate::x32::StartupPolicy::CompatibleActiveTimersQuiescentAdapter,
            pwm: crate::x32::PwmPolicy::RestartPhaseOnProgramming { status_unused: 0 },
        },
        unused_main_lower: 0,
        unused_sh2_upper: 0,
    };
    let words = if let Some(payload) = payload {
        vec![
            0x13fc, 1, 0x00a1, 0x5101, 0x13fc, 3, 0x00a1, 0x5101, 0x12bc, payload, 0x12bc, 1,
            0x12bc, 0xff, 0x4e71, 0x60fc,
        ]
    } else {
        vec![
            0x13fc, 1, 0x00a1, 0x5101, 0x13fc, 3, 0x00a1, 0x5101, 0x0891, 7, 0x4e71, 0x60fc,
        ]
    };
    let mut ram = vec![0x227c, 0x00a1, 0x5100];
    ram.extend(words);
    let mut main_words = Vec::new();
    for (i, op) in ram.into_iter().enumerate() {
        main_words.extend([0x33fc, op, 0xff, i as u16 * 2]);
    }
    main_words.extend([0x4ef9, 0xff, 0]);
    Emulator::new_synthetic_x32_blank_video_post_ready(
        rom(&main_words),
        LoadConfig {
            region: Region::NtscUs,
            concurrent_sound: true,
        },
        model(),
        vec![0; 256],
        main,
        video_config(),
    )
    .unwrap()
}
fn write(machine: &mut Emulator, address: u32, width: Width, value: u32) {
    machine
        .bus
        .x32
        .as_mut()
        .unwrap()
        .write_main_special(sh_request(address, width, Some(value)))
        .unwrap();
}
fn sh_request(address: u32, width: Width, write: Option<u32>) -> Request {
    Request {
        address,
        width,
        write,
        kind: ShKind::Data,
    }
}
fn future(machine: &Emulator, digest: &mut Sha256) {
    let encoded = machine.encode_frontend_state().unwrap();
    let mut copy = fresh();
    copy.decode_frontend_state(&encoded).unwrap();
    assert_eq!(copy, *machine);
    let mut expected = machine.clone();
    for _ in 0..8 {
        assert_eq!(copy.step_instruction(), expected.step_instruction());
        copy.advance_synthetic_x32_clocks(2).unwrap();
        expected.advance_synthetic_x32_clocks(2).unwrap();
        assert_eq!(copy, expected);
        assert_eq!(copy.drain_audio_samples(), expected.drain_audio_samples());
        digest.update(copy.encode_frontend_state().unwrap());
    }
    let tag = encoded
        .windows(8)
        .position(|bytes| bytes == b"X32VID01")
        .unwrap();
    let mut bad = encoded;
    bad[tag] ^= 1;
    let before = copy.clone();
    assert!(copy.decode_frontend_state(&bad).is_err());
    assert_eq!(copy, before);
}
pub(super) fn contract() {
    module_write_frontend();
    let mut digest = Sha256::new();
    crate::x32::video_contract(&mut digest);
    crate::x32::video_owner_contract(&mut digest);
    let mut held = fresh();
    let before = held.clone();
    assert!(
        held.bus
            .x32
            .as_mut()
            .unwrap()
            .write_main_special(sh_request(0xa15134, Width::Word, Some(1)))
            .is_err()
    );
    assert_eq!(held, before);
    let mut machine = fresh();
    for _ in 0..40 {
        if machine.registers().pc == 0xff0016 {
            break;
        }
        machine.step_instruction().unwrap();
    }
    assert_eq!(machine.registers().pc, 0xff0016);
    assert!(machine.synthetic_x32().unwrap().processors_released());
    assert!(
        !machine
            .synthetic_x32()
            .unwrap()
            .blank_video_snapshot()
            .unwrap()
            .fm
    );
    write(&mut machine, 0xa15100, Width::Byte, 0xa4);
    assert!(
        machine
            .synthetic_x32()
            .unwrap()
            .blank_video_snapshot()
            .unwrap()
            .fm
    );
    machine.step_instruction().unwrap();
    assert_eq!(machine.registers().pc, 0xff001a);
    assert_eq!(machine.registers().status_register() & zeff_m68k::ZERO, 0);
    assert!(
        !machine
            .synthetic_x32()
            .unwrap()
            .blank_video_snapshot()
            .unwrap()
            .fm
    );
    write(&mut machine, 0xa15108, Width::Word, 0x12);
    write(&mut machine, 0xa1510a, Width::Word, 0x3456);
    write(&mut machine, 0xa1510c, Width::Word, 0xab);
    write(&mut machine, 0xa1510e, Width::Word, 0xcdef);
    write(&mut machine, 0xa15110, Width::Word, 7);
    let system = machine
        .synthetic_x32()
        .unwrap()
        .bootstrap_system_snapshot()
        .unwrap();
    assert_eq!(
        (system.source, system.destination, system.words),
        (0x123456, 0xabcdef, 4)
    );
    write(&mut machine, 0xa15104, Width::Word, 1);
    write(&mut machine, 0xa15104, Width::Word, 0);
    write(&mut machine, 0xa15134, Width::Word, 123);
    write(&mut machine, 0xa15138, Width::Word, 0);
    assert_eq!(
        machine
            .synthetic_x32()
            .unwrap()
            .pwm_snapshot()
            .unwrap()
            .queued,
        [2, 1]
    );
    write(&mut machine, 0xa15184, Width::Word, 3);
    write(&mut machine, 0xa15186, Width::Word, 0x20fe);
    write(&mut machine, 0xa15188, Width::Word, 0x5aa5);
    assert_eq!(
        machine
            .synthetic_x32()
            .unwrap()
            .blank_video_snapshot()
            .unwrap()
            .busy_remaining,
        19
    );
    let before = machine.clone();
    let start = machine.bus.cpu_clock;
    let result = ScheduledBus::new(
        &mut machine.bus,
        &mut machine.sound_cpu,
        &mut machine.sound_schedule,
    )
    .write_cycle(access(0xa15100, ByteLanes::Upper), 0xa400, start);
    assert!(result.result.is_err());
    assert_eq!(machine, before);
    future(&machine, &mut digest);
    machine.advance_synthetic_x32_clocks(19).unwrap();
    write(&mut machine, 0xa15100, Width::Byte, 0xa4);
    assert!(
        machine
            .synthetic_x32()
            .unwrap()
            .blank_video_snapshot()
            .unwrap()
            .fm
    );
    for id in [Processor::Master, Processor::Slave] {
        for _ in 0..20 {
            if machine.synthetic_x32().unwrap().registers(id).pc == 0x100 {
                break;
            }
            machine.advance_synthetic_x32(id, true).unwrap();
        }
        assert_eq!(machine.synthetic_x32().unwrap().registers(id).pc, 0x100);
    }
    let encoded = machine.encode_frontend_state().unwrap();
    let mut copy = fresh();
    copy.decode_frontend_state(&encoded).unwrap();
    assert_eq!(copy, machine);
    for (address, width, value) in [
        (0xa15106, Width::Word, Some(4)),
        (0xa15106, Width::Word, Some(1)),
        (0xa15112, Width::Word, Some(0)),
    ] {
        let before = machine.clone();
        assert!(
            machine
                .bus
                .x32
                .as_mut()
                .unwrap()
                .write_main_special(sh_request(address, width, value))
                .is_err()
        );
        assert_eq!(machine, before);
    }
    let receipt = digest
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join("");
    #[cfg(not(target_arch = "wasm32"))]
    println!("X32_439_VIDEO={receipt}");
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_test::console_log!("X32_439_VIDEO={receipt}");
}

fn module_write_frontend() {
    let mut machine = fresh_with_payload(Some(0x81));
    for _ in 0..64 {
        if machine.registers().pc == 0xff0016 {
            break;
        }
        machine.step_instruction().unwrap();
    }
    assert_eq!(machine.registers().pc, 0xff0016);
    for (pc, readback) in [(0xff001a, 0xa4), (0xff001e, 0x24), (0xff0022, 0xa4)] {
        machine.step_instruction().unwrap();
        assert_eq!(machine.registers().pc, pc);
        assert_eq!(machine.peek(0xa15100), Some(readback));
    }
    let bytes = machine.encode_frontend_state().unwrap();
    let mut copy = fresh_with_payload(Some(0x81));
    copy.decode_frontend_state(&bytes).unwrap();
    assert_eq!(copy, machine);
    for _ in 0..8 {
        assert_eq!(copy.step_instruction(), machine.step_instruction());
        copy.advance_synthetic_x32_clocks(2).unwrap();
        machine.advance_synthetic_x32_clocks(2).unwrap();
        assert_eq!(copy, machine);
        assert_eq!(copy.drain_audio_samples(), machine.drain_audio_samples());
    }
}
