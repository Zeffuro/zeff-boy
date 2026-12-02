use super::*;
mod division;
use crate::x32::{PostInstructionClockPolicy, PostInstructionFaultKind};
const DONE: u32 = 0xff004c;
fn firmware(slave: bool, bad: bool) -> Vec<u8> {
    let mut image = vec![0; 0x300];
    for (at, value) in [
        (0, 0x100_u32),
        (4, 0x2603fff0),
        (8, 0x100),
        (12, 0x2603ffe0),
    ] {
        image[at..at + 4].copy_from_slice(&value.to_be_bytes());
    }
    let mut words = Vec::new();
    if !slave {
        for (r, value) in [
            (1, 0x20004020_u32),
            (2, 0x20004022),
            (3, 0x20004024),
            (4, 0x20004026),
            (5, 0x20004028),
        ] {
            let literal = 0x200 + (r - 1) * 4;
            let pc = 0x100 + words.len() * 2;
            words.push(0xd000 | (r as u16) << 8 | ((literal - ((pc + 4) & !3)) / 4) as u16);
            image[literal..literal + 4].copy_from_slice(&value.to_be_bytes());
        }
        words.extend([0xe001, 0x2401]);
        words.extend([if bad { 0xffff } else { 9 }; 12]);
        words.extend([
            0x6011, 0x8801, 0x8bfc, 0xe001, 0x2201, 0x6011, 0x8802, 0x8bfc, 0x6031, 0x2501, 0xe002,
            0x2201,
        ]);
    }
    words.extend([0xaffe, 9]);
    for (i, word) in words.into_iter().enumerate() {
        image[0x100 + i * 2..0x102 + i * 2].copy_from_slice(&word.to_be_bytes());
    }
    image
}
fn fresh(automatic: bool, bad: bool) -> Emulator {
    let ram = [
        0x13fc, 1, 0xa1, 0x5101, 0x13fc, 3, 0xa1, 0x5101, 0x13fc, 3, 0xa1, 0x5101, 0x0c79, 1, 0xa1,
        0x5126, 0x66f6, 0x33fc, 1, 0xa1, 0x5120, 0x23fc, 0xa1b2, 0xc3d4, 0xa1, 0x5124, 0x33fc, 2,
        0xa1, 0x5120, 0x0c79, 2, 0xa1, 0x5122, 0x66f6, 0x3039, 0xa1, 0x5128, 0x4e71, 0x60fc,
    ];
    let mut main = Vec::new();
    for (i, word) in ram.into_iter().enumerate() {
        main.extend([0x33fc, word, 0xff, (i * 2) as u16]);
    }
    main.extend([0x4ef9, 0xff, 0]);
    let mut machine = Emulator::new_synthetic_x32_main_post_ready(
        rom(&main),
        LoadConfig {
            region: Region::NtscUs,
            concurrent_sound: true,
        },
        InstructionModel::new(
            firmware(false, bad),
            firmware(true, false),
            vec![0; SDRAM_BYTES],
            [0; 16],
        )
        .unwrap(),
        vec![0; 256],
        crate::x32::MainPostReadyConfig {
            peripherals: crate::x32::PwmStartupConfig {
                timers: crate::x32::StartupPolicy::CompatibleActiveTimersQuiescentAdapter,
                pwm: crate::x32::PwmPolicy::RestartPhaseOnProgramming { status_unused: 0 },
            },
            unused_sh2_upper: 0,
            unused_main_lower: 0,
        },
    )
    .unwrap();
    machine.enable_synthetic_x32_mapped_sound_rom().unwrap();
    if automatic {
        machine
            .enable_synthetic_x32_post_instruction_clock(
                PostInstructionClockPolicy::FunctionalPostInstructionMinimumAndGrantStalls,
            )
            .unwrap();
    }
    machine
}
fn comm(machine: &Emulator, address: u32) -> u32 {
    machine
        .synthetic_x32()
        .unwrap()
        .read_main_communication(address, Width::Word)
        .unwrap()
}
fn future(machine: &Emulator, bad: bool, digest: &mut Sha256) {
    let state = machine.encode_frontend_state().unwrap();
    let mut copy = fresh(true, bad);
    copy.decode_frontend_state(&state).unwrap();
    assert_eq!(copy, *machine);
    let mut expected = machine.clone();
    for _ in 0..8 {
        assert_eq!(copy.step_instruction(), expected.step_instruction());
        assert_eq!(copy, expected);
    }
    digest.update(state);
}
fn codec(machine: &Emulator) {
    let model = machine.synthetic_x32().unwrap();
    let state = model.encode_state().unwrap();
    let at = state.windows(8).position(|w| w == b"X32PCLK1").unwrap();
    for offset in [8, 16, 24, 33, 34, 36, 52, 68, 84] {
        let mut corrupt = state.clone();
        corrupt[at + offset] ^= 0x80;
        let mut copy = model.clone();
        let before = copy.clone();
        assert!(copy.decode_state(&corrupt).is_err(), "clock byte {offset}");
        assert_eq!(copy, before);
    }
    let mut detached = fresh(false, false);
    let before = detached.clone();
    assert!(
        detached
            .decode_frontend_state(&machine.encode_frontend_state().unwrap())
            .is_err()
    );
    assert_eq!(detached, before);
}
fn pending(model: &InstructionModel) -> bool {
    let state = model.encode_state().unwrap();
    let mut reader = zeff_emu_common::save_state::StateReader::new(&state);
    reader.set_position(44);
    let mut cpu = zeff_sh2::Cpu::default();
    cpu.decode_state(reader.read_slice(zeff_sh2::MAX_STATE_BYTES).unwrap())
        .unwrap();
    cpu.pending_transfer().is_some()
}
pub(super) fn contract() {
    let mut digest = Sha256::new();
    fresh(false, false)
        .synthetic_x32()
        .unwrap()
        .post_instruction_video_bound_contract();
    let mut legacy = fresh(false, false);
    for _ in 0..500 {
        legacy.step_instruction().unwrap();
        if legacy.synthetic_x32().unwrap().processors_released() {
            legacy.advance_synthetic_x32_clocks(1).unwrap();
            for role in [Processor::Master, Processor::Slave] {
                legacy.advance_synthetic_x32(role, true).unwrap();
            }
        }
    }
    assert_eq!(comm(&legacy, 0xa15120), 2);
    assert_ne!(comm(&legacy, 0xa15122), 2);
    let mut machine = fresh(true, false);
    let before = machine.clone();
    assert!(machine.advance_synthetic_x32_clocks(1).is_err());
    assert_eq!(
        machine.advance_synthetic_x32(Processor::Master, true),
        Err(ServiceError::ClockOwned)
    );
    assert_eq!(machine, before);
    future(&machine, false, &mut digest);
    let mut witnessed = false;
    let mut waiting_owned = None;
    let mut release = None;
    let mut debt = false;
    for _ in 0..500 {
        machine.step_instruction().unwrap();
        let clock = machine
            .synthetic_x32()
            .unwrap()
            .post_instruction_clock()
            .unwrap();
        if machine.synthetic_x32().unwrap().processors_released() {
            if let Some(origin) = release {
                assert_eq!(clock.release_boundary, origin);
            } else {
                assert_eq!(clock.elapsed, 0);
                release = Some(clock.release_boundary);
                future(&machine, false, &mut digest);
            }
        }
        if !debt && clock.debt != [0; 2] {
            debt = true;
            future(&machine, false, &mut digest);
        }
        if comm(&machine, 0xa15120) == 1 {
            assert_eq!(comm(&machine, 0xa15122), 1);
            witnessed = true;
            waiting_owned = Some(machine.synthetic_x32().unwrap().clone());
            future(&machine, false, &mut digest);
        }
        if machine.registers().pc == DONE {
            break;
        }
    }
    assert!(witnessed && debt);
    assert_eq!(machine.registers().pc, DONE);
    assert_eq!(machine.registers().d[0] as u16, 0xa1b2);
    assert_eq!(comm(&machine, 0xa15122), 2);
    assert_eq!(comm(&machine, 0xa15128), 0xa1b2);
    future(&machine, false, &mut digest);
    codec(&machine);
    let mut model = machine.synthetic_x32().unwrap().clone();
    let mut copy = model.clone();
    let start = model.post_instruction_clock().unwrap().master;
    model
        .finish_post_instruction(start + 7, 7, None, None)
        .unwrap();
    for n in 1..=7 {
        copy.finish_post_instruction(start + n, 1, None, None)
            .unwrap();
    }
    assert_eq!(copy, model);
    copy.finish_post_instruction(start + 8, 1, None, None)
        .unwrap();
    assert_eq!(copy.post_instruction_clock().unwrap().fraction, 3);
    let state = copy.encode_state().unwrap();
    model.decode_state(&state).unwrap();
    assert_eq!(copy, model);
    digest.update(state);
    let mut waiting = waiting_owned.unwrap();
    for _ in 0..30 {
        if pending(&waiting) {
            break;
        }
        let at = waiting.post_instruction_clock().unwrap().master;
        waiting
            .finish_post_instruction(at + 1, 1, None, None)
            .unwrap();
    }
    assert!(pending(&waiting));
    let state = waiting.encode_state().unwrap();
    let mut restored = machine.synthetic_x32().unwrap().clone();
    restored.decode_state(&state).unwrap();
    for _ in 0..8 {
        let at = waiting.post_instruction_clock().unwrap().master;
        assert_eq!(
            restored.finish_post_instruction(at + 7, 7, None, None),
            waiting.finish_post_instruction(at + 7, 7, None, None)
        );
        assert_eq!(restored, waiting);
    }
    digest.update(state);
    let mut faulted = fresh(true, true);
    let fault = (0..500)
        .find_map(|_| faulted.step_instruction().err())
        .expect("real SH2 fault");
    assert!(matches!(
        &fault,
        crate::MachineFault::X32Clock(crate::x32::PostInstructionClockError {
            fault: crate::x32::PostInstructionClockFault {
                processor: Some(Processor::Master),
                kind: PostInstructionFaultKind::Cpu,
                ..
            },
            source: Some(_)
        })
    ));
    let crate::MachineFault::X32Clock(mut sticky) = fault else {
        unreachable!()
    };
    sticky.source = None;
    let before = faulted.clone();
    assert_eq!(
        faulted.step_instruction(),
        Err(crate::MachineFault::X32Clock(sticky))
    );
    assert_eq!(faulted, before);
    future(&faulted, true, &mut digest);
    zeff_emu_common::time::Reset::reset(&mut faulted);
    let c = faulted
        .synthetic_x32()
        .unwrap()
        .post_instruction_clock()
        .unwrap();
    assert_eq!(
        (c.elapsed, c.fraction, c.debt, c.fault),
        (0, 0, [0; 2], None)
    );
    future(&faulted, true, &mut digest);
    let receipt = digest
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    #[cfg(not(target_arch = "wasm32"))]
    println!("X32_448_CLOCK={receipt}");
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_test::console_log!("X32_448_CLOCK={receipt}");
    division::contract();
}
