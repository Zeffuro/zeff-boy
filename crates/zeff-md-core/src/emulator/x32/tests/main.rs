use super::*;
use zeff_emu_common::time::Reset;

fn profile(input: u8) -> crate::x32::MainPostReadyConfig {
    crate::x32::MainPostReadyConfig {
        peripherals: crate::x32::PwmStartupConfig {
            timers: crate::x32::StartupPolicy::CompatibleActiveTimersQuiescentAdapter,
            pwm: crate::x32::PwmPolicy::RestartPhaseOnProgramming { status_unused: 0 },
        },
        unused_sh2_upper: 0,
        unused_main_lower: input,
    }
}
fn image() -> (Vec<u8>, u32, u32, u32, u32) {
    let mut ram = vec![
        0x1039, 0x00a1, 0x5101, 0x33fc, 0x0100, 0x00a1, 0x1100, 0x33fc, 0x0100, 0x00a1, 0x1200,
        0x0839, 0, 0x00a1, 0x1100, 0x66f6,
    ];
    let copy_pc = 0xff0000 + ram.len() as u32 * 2;
    for (offset, byte) in [0x3e_u16, 1, 0x32, 0x10, 0, 0x3c, 0x18, 0xfa]
        .into_iter()
        .enumerate()
    {
        ram.extend([0x13fc, byte, 0x00a0, offset as u16]);
    }
    ram.extend([0x33fc, 0, 0x00a1, 0x1100]);
    ram.extend([0x13fc, 1, 0x00a1, 0x5101]);
    let held = 0xff0000 + ram.len() as u32 * 2;
    ram.extend([0x4e71, 0x13fc, 3, 0x00a1, 0x5101]);
    let released = 0xff0000 + ram.len() as u32 * 2;
    ram.extend([0x1239, 0x00a1, 0x5101]);
    let looping = 0xff0000 + ram.len() as u32 * 2;
    ram.extend([0x4e71, 0x60fc]);
    let mut main = Vec::new();
    for (i, op) in ram.into_iter().enumerate() {
        main.extend([0x33fc, op, 0x00ff, i as u16 * 2]);
    }
    main.extend([0x4ef9, 0x00ff, 0]);
    (rom(&main), copy_pc, held, released, looping)
}
fn fresh(input: u8) -> Emulator {
    Emulator::new_synthetic_x32_main_post_ready(
        image().0,
        LoadConfig {
            region: Region::NtscUs,
            concurrent_sound: true,
        },
        model(),
        vec![0; 256],
        profile(input),
    )
    .unwrap()
}
fn main_to(machine: &mut Emulator, pc: u32) {
    for _ in 0..250 {
        if machine.registers().pc == pc {
            return;
        }
        machine.step_instruction().unwrap();
    }
    panic!("bounded MAIN startup");
}
fn future(machine: &Emulator, input: u8, digest: &mut Sha256) {
    let bytes = machine.encode_frontend_state().unwrap();
    let mut copy = fresh(input);
    copy.decode_frontend_state(&bytes).unwrap();
    assert_eq!(copy, *machine);
    let mut expected = machine.clone();
    for i in 0..8 {
        assert_eq!(copy.step_instruction(), expected.step_instruction());
        if copy.synthetic_x32().unwrap().processors_released() {
            copy.advance_synthetic_x32_clocks(1).unwrap();
            expected.advance_synthetic_x32_clocks(1).unwrap();
            let id = if i & 1 == 0 {
                Processor::Master
            } else {
                Processor::Slave
            };
            assert_eq!(
                copy.advance_synthetic_x32(id, i % 3 != 0),
                expected.advance_synthetic_x32(id, i % 3 != 0)
            );
        }
        assert_eq!(copy, expected);
        assert_eq!(copy.drain_audio_samples(), expected.drain_audio_samples());
        digest.update(copy.encode_frontend_state().unwrap());
    }
}
pub(super) fn contract() {
    let mut digest = Sha256::new();
    crate::hardware::sound::schedule::x32_contract(&mut digest);
    for input in [0, 0x24, 0x7c] {
        let (_, copy_pc, held, released, looping) = image();
        let mut machine = fresh(input);
        future(&machine, input, &mut digest);
        main_to(&mut machine, copy_pc);
        assert!(machine.sound_bus_requested() && machine.sound_bus_granted());
        assert!(!machine.sound_reset_asserted());
        main_to(&mut machine, held);
        assert_eq!(
            &machine.bus.sound.ram[..8],
            &[0x3e, 1, 0x32, 0x10, 0, 0x3c, 0x18, 0xfa]
        );
        assert_eq!(machine.registers().d[0] & 255, u32::from(0x80 | input));
        assert!(!machine.synthetic_x32().unwrap().processors_released());
        assert!(!machine.sound_reset_asserted());
        future(&machine, input, &mut digest);
        main_to(&mut machine, released);
        assert!(machine.synthetic_x32().unwrap().processors_released());
        main_to(&mut machine, looping);
        assert_eq!(machine.registers().d[1] & 255, u32::from(0x83 | input));
        let sound_cycles = machine.sound_cpu.cycles();
        for _ in 0..100 {
            machine.step_instruction().unwrap();
        }
        assert!(machine.sound_cpu.cycles() > sound_cycles);
        assert_ne!(machine.bus.sound.ram[0x10], 0);
        future(&machine, input, &mut digest);
        let mut copy = fresh(input ^ 4);
        let before = copy.clone();
        assert!(
            copy.decode_frontend_state(&machine.encode_frontend_state().unwrap())
                .is_err()
        );
        assert_eq!(copy, before);
        for (address, lanes, value) in [
            (0xa15100, ByteLanes::Upper, None),
            (0xa15100, ByteLanes::Both, None),
            (0xa15180, ByteLanes::Both, Some(0)),
        ] {
            let before = machine.clone();
            let start = machine.bus.cpu_clock;
            let mut scheduled = ScheduledBus::new(
                &mut machine.bus,
                &mut machine.sound_cpu,
                &mut machine.sound_schedule,
            );
            let rejected = if let Some(value) = value {
                scheduled
                    .write_cycle(access(address, lanes), value, start)
                    .result
                    .is_err()
            } else {
                scheduled
                    .read_cycle(access(address, lanes), start)
                    .result
                    .is_err()
            };
            assert!(rejected);
            assert_eq!(machine, before);
        }
        let mut malformed = machine.clone();
        malformed.sound_schedule.x32_local_only = false;
        assert!(malformed.encode_frontend_state().is_err());
        machine.reset();
        assert!(machine.sound_schedule.x32_local_only);
        assert!(!machine.synthetic_x32().unwrap().processors_released());
        future(&machine, input, &mut digest);
    }
    for input in [1, 2, 0x80] {
        assert!(
            Emulator::new_synthetic_x32_main_post_ready(
                image().0,
                LoadConfig {
                    region: Region::NtscUs,
                    concurrent_sound: true
                },
                model(),
                vec![0; 256],
                profile(input)
            )
            .is_err()
        );
    }
    let receipt = digest
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join("");
    #[cfg(not(target_arch = "wasm32"))]
    println!("X32_438_MAIN={receipt}");
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_test::console_log!("X32_438_MAIN={receipt}");
}
