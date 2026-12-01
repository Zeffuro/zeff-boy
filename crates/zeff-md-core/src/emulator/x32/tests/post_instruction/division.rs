use super::*;

fn firmware(slave: bool, bad: bool) -> Vec<u8> {
    let mut image = vec![0; 0x400];
    for (at, value) in [
        (0, 0x100_u32),
        (4, 0x2603fff0),
        (8, 0x100),
        (12, 0x2603fff0),
    ] {
        image[at..at + 4].copy_from_slice(&value.to_be_bytes());
    }
    // Delay beyond the final 60-clock MAIN release batch.
    let mut code = vec![0xe720, 0x4710, 0x8bfd];
    let mut next = 0x300;
    fn literal(image: &mut [u8], code: &mut Vec<u16>, next: &mut usize, register: u16, value: u32) {
        let pc = 0x100 + code.len() * 2;
        code.push(0xd000 | register << 8 | ((*next - ((pc + 4) & !3)) / 4) as u16);
        image[*next..*next + 4].copy_from_slice(&value.to_be_bytes());
        *next += 4;
    }
    literal(&mut image, &mut code, &mut next, 1, 0xffffff00);
    literal(
        &mut image,
        &mut code,
        &mut next,
        0,
        if bad && !slave {
            0
        } else if slave {
            (-3_i32) as u32
        } else {
            3
        },
    );
    code.push(0x2102);
    if slave {
        literal(&mut image, &mut code, &mut next, 2, 0xffffff04);
        code.extend([0xe0ef, 0x2202]);
    } else {
        literal(&mut image, &mut code, &mut next, 2, 0xffffff10);
        code.extend([0xe0fe, 0x2202]);
        literal(&mut image, &mut code, &mut next, 2, 0xffffff14);
        code.extend([0xe0ff, 0x2202]);
    }
    literal(&mut image, &mut code, &mut next, 2, 0xffffff1c);
    code.extend([9, 0x6322]);
    literal(&mut image, &mut code, &mut next, 2, 0xffffff10);
    code.push(0x6422);
    literal(
        &mut image,
        &mut code,
        &mut next,
        2,
        if slave { 0x20004024 } else { 0x20004020 },
    );
    code.extend([0x2231, 0x7202, 0x2241, 0xaffe, 9]);
    for (i, op) in code.into_iter().enumerate() {
        image[0x100 + i * 2..0x102 + i * 2].copy_from_slice(&op.to_be_bytes());
    }
    image
}

fn fresh(bad: bool) -> Emulator {
    let ram = [
        0x13fc, 1, 0xa1, 0x5101, 0x13fc, 3, 0xa1, 0x5101, 0x13fc, 3, 0xa1, 0x5101, 0x4e71, 0x60fc,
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
    machine
        .enable_synthetic_x32_post_instruction_clock(
            PostInstructionClockPolicy::FunctionalPostInstructionMinimumAndGrantStalls,
        )
        .unwrap();
    machine
}

fn future(machine: &Emulator, bad: bool, digest: &mut Sha256) {
    let state = machine.encode_frontend_state().unwrap();
    let mut copy = fresh(bad);
    copy.decode_frontend_state(&state).unwrap();
    assert_eq!(copy, *machine);
    let mut expected = machine.clone();
    for _ in 0..8 {
        assert_eq!(copy.step_instruction(), expected.step_instruction());
        assert_eq!(copy, expected);
        assert_eq!(copy.drain_audio_samples(), expected.drain_audio_samples());
    }
    digest.update(state);
    digest.update(copy.encode_frontend_state().unwrap());
}

fn pending(model: &InstructionModel) -> [bool; 2] {
    let state = model.encode_state().unwrap();
    let mut reader = zeff_emu_common::save_state::StateReader::new(&state);
    reader.set_position(44);
    std::array::from_fn(|_| {
        let mut cpu = zeff_sh2::Cpu::default();
        cpu.decode_state(reader.read_slice(zeff_sh2::MAX_STATE_BYTES).unwrap())
            .unwrap();
        matches!(cpu.pending_transfer(), Some(zeff_sh2::PendingTransfer::Access { request, .. })
            if (0xffffff00..0xffffff20).contains(&request.address))
    })
}

fn codec(machine: &Emulator) {
    let model = machine.synthetic_x32().unwrap();
    let bytes = model.encode_state().unwrap();
    let clock = bytes.windows(8).position(|w| w == b"X32PCLK1").unwrap();
    let division = bytes.windows(8).position(|w| w == b"X32DIV01").unwrap();
    let shadow = bytes.windows(8).position(|w| w == b"X32DSH01").unwrap();
    assert!(division > clock);
    assert_eq!(shadow, division + 58);
    let mut copy = model.clone();
    for end in [division + 1, division + 8, bytes.len() - 1] {
        assert!(copy.decode_state(&bytes[..end]).is_err());
        assert_eq!(copy, *model);
    }
    let mut corrupt = bytes.clone();
    corrupt[shadow + 8] = 2;
    assert!(copy.decode_state(&corrupt).is_err());
    assert_eq!(copy, *model);
    let clean = fresh(false);
    let old = clean.encode_frontend_state().unwrap();
    assert!(
        !clean
            .synthetic_x32()
            .unwrap()
            .encode_state()
            .unwrap()
            .windows(8)
            .any(|w| w == b"X32DIV01")
    );
    let mut used = machine.clone();
    used.decode_frontend_state(&old).unwrap();
    assert_eq!(used, clean);
    assert_eq!(used.encode_frontend_state().unwrap(), old);
}

pub(super) fn contract() {
    let mut digest = Sha256::new();
    let mut machine = fresh(false);
    let mut witnessed = [false; 2];
    future(&machine, false, &mut digest);
    for _ in 0..500 {
        machine.step_instruction().unwrap();
        let waits = pending(machine.synthetic_x32().unwrap());
        if waits
            .iter()
            .zip(witnessed)
            .any(|(now, before)| *now && !before)
        {
            future(&machine, false, &mut digest);
        }
        for i in 0..2 {
            witnessed[i] |= waits[i];
        }
        if comm(&machine, 0xa15122) == 0xfffe && comm(&machine, 0xa15126) == 0xfffe {
            break;
        }
    }
    assert_eq!(witnessed, [true; 2]);
    assert_eq!(comm(&machine, 0xa15120), 0xaaab);
    assert_eq!(comm(&machine, 0xa15122), 0xfffe);
    assert_eq!(comm(&machine, 0xa15124), 5);
    assert_eq!(comm(&machine, 0xa15126), 0xfffe);
    future(&machine, false, &mut digest);
    codec(&machine);
    let mut faulted = fresh(true);
    let fault = (0..500)
        .find_map(|_| faulted.step_instruction().err())
        .unwrap();
    assert!(matches!(
        fault,
        crate::MachineFault::X32Clock(crate::x32::PostInstructionClockError {
            source: Some(ServiceError::Cpu(zeff_sh2::Fault::Bus {
                source: crate::x32::BusError::DivisionOverflowUnavailable,
                ..
            })),
            ..
        })
    ));
    future(&faulted, true, &mut digest);
    let receipt = digest
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    #[cfg(not(target_arch = "wasm32"))]
    println!("X32_449_DIVU={receipt}");
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_test::console_log!("X32_449_DIVU={receipt}");
}
