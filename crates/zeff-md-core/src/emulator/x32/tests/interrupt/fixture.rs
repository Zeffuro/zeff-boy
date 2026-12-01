use super::*;
pub(super) const LOOP: u32 = 0xff0010;
pub(super) const DONE: u32 = 0xff003a;

pub(super) fn firmware(slave: bool, pwm: bool) -> (Vec<u8>, u32, u32) {
    let mut words = Vec::<u16>::new();
    let mut literals = Vec::<(usize, u16, u32)>::new();
    let literal = |w: &mut Vec<u16>, l: &mut Vec<(usize, u16, u32)>, r, v| {
        l.push((w.len(), r, v));
        w.push(0);
    };
    literal(&mut words, &mut literals, 1, 0xffffffe0);
    for value in [1, 0xa8, 0x55, 0xab8, 0, 0, 0x59] {
        literal(&mut words, &mut literals, 0, 0xa55a0000 | value);
        words.extend([0x2102, 0x7104]);
    }
    if !slave {
        literal(&mut words, &mut literals, 1, 0xffff8446);
        words.extend([0xe000, 0x2101]);
    }
    literal(&mut words, &mut literals, 1, 0xfffffe91);
    words.extend([0xe000, 0x2100]);
    literal(&mut words, &mut literals, 0, 0x06000000);
    words.push(0x402e);
    literal(&mut words, &mut literals, 1, 0x20004000);
    literal(&mut words, &mut literals, 0, 0x8202);
    let combined = 0x100 + words.len() as u32 * 2;
    words.push(0x2101);
    if pwm && !slave {
        for (address, value) in [
            (0x20004030, 0x105),
            (0x20004032, 0x400),
            (0x20004034, 5),
            (0x20004036, 9),
        ] {
            literal(&mut words, &mut literals, 1, address);
            literal(&mut words, &mut literals, 0, value);
            words.push(0x2101);
        }
    }
    literal(&mut words, &mut literals, 1, 0x20004001);
    words.extend([0xe00f, 0x2100, 0xe000, 0x400e, 9]);
    let looping = 0x100 + words.len() as u32 * 2;
    words.extend([0xaffe, 9]);
    let mut boot = vec![0; 0x400];
    for (offset, value) in [
        (0, 0x100_u32),
        (4, if slave { 0x2603ffe0 } else { 0x2603fff0 }),
        (8, 0x100),
        (12, 0x2603ffd0),
    ] {
        boot[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
    }
    for (slot, (index, r, value)) in literals.into_iter().enumerate() {
        let address = 0x300 + slot * 4;
        let pc = 0x100 + index * 2;
        words[index] = 0xd000 | r << 8 | ((address - ((pc + 4) & !3)) / 4) as u16;
        boot[address..address + 4].copy_from_slice(&value.to_be_bytes());
    }
    for (index, word) in words.into_iter().enumerate() {
        boot[0x100 + index * 2..0x102 + index * 2].copy_from_slice(&word.to_be_bytes());
    }
    (boot, combined, looping)
}
pub(super) fn fresh(pwm: bool) -> Emulator {
    fresh_profile(pwm, false)
}
pub(super) fn fresh_active() -> Emulator {
    fresh_profile(false, true)
}
pub(super) fn fresh_active_with_boot(boot: [Vec<u8>; 2]) -> Emulator {
    fresh_profile_with_boot(false, true, Some(boot), false)
}
fn fresh_profile(pwm: bool, active: bool) -> Emulator {
    fresh_profile_with_boot(pwm, active, None, false)
}
pub(super) fn fresh_mapped_sound(active: bool) -> Emulator {
    fresh_profile_with_boot(false, active, None, true)
}
fn fresh_profile_with_boot(
    pwm: bool,
    active: bool,
    boot: Option<[Vec<u8>; 2]>,
    mapped: bool,
) -> Emulator {
    let boot = boot.unwrap_or_else(|| {
        if active {
            [
                super::active::firmware_video(false),
                super::active::firmware_video(true),
            ]
        } else {
            [firmware(false, pwm).0, firmware(true, pwm).0]
        }
    });
    let ram = [
        0x13fc, 1, 0xa1, 0x5101, 0x13fc, 3, 0xa1, 0x5101, 0x2079, 0xff, 0x100, 0x3039, 0xff, 0x104,
        0x0c39, 0, 0xff, 0x106, 0x6712, 0x0c39, 1, 0xff, 0x106, 0x6704, 0x3080, 0x6006, 0x1080,
        0x6002, 0x1010, 0x4e71, 0x60d2,
    ];
    let mut main = Vec::new();
    for (i, w) in ram.into_iter().enumerate() {
        main.extend([0x33fc, w, 0xff, i as u16 * 2]);
    }
    main.extend([0x4ef9, 0xff, 0]);
    let mut memory = vec![0; SDRAM_BYTES];
    for (i, clear) in [
        0x2000401c_u32,
        0x2000401a,
        0x20004018,
        0x20004016,
        0x20004014,
    ]
    .into_iter()
    .enumerate()
    {
        let start = 0x1000 + i * 0x40;
        memory[(67 + i) * 4..(68 + i) * 4]
            .copy_from_slice(&(0x06000000 + start as u32).to_be_bytes());
        let handler: &[u16] = if active {
            &[0xd107, 0x6211, 0xe000, 0x2101, 0x002b, 9]
        } else {
            &[0xd107, 0xe000, 0x2101, 0x002b, 9]
        };
        for (j, w) in handler.iter().copied().enumerate() {
            memory[start + j * 2..start + j * 2 + 2].copy_from_slice(&w.to_be_bytes());
        }
        memory[start + 0x20..start + 0x24].copy_from_slice(&clear.to_be_bytes());
    }
    let base = crate::x32::HintBootConfig {
        main: crate::x32::MainPostReadyConfig {
            peripherals: crate::x32::PwmStartupConfig {
                timers: crate::x32::StartupPolicy::CompatibleActiveTimersQuiescentAdapter,
                pwm: crate::x32::PwmPolicy::FunctionalFifoDestinationRestartPhase {
                    status_unused: 0,
                },
            },
            unused_sh2_upper: 0,
            unused_main_lower: 0,
        },
        video: crate::x32::BlankVideoConfig {
            policy: crate::x32::BlankVideoPolicy::FunctionalSevenPlusThreeWordsNextAddress,
            unused_main_upper: 0,
            unused_bitmap_upper: 0,
            unused_frame_lower: 0,
        },
        save: None,
        vector: crate::x32::HintVectorConfig {
            policy: crate::x32::HintVectorPolicy::FunctionalRetainedDataWords,
            initial: 0,
        },
    };
    let mut machine = Emulator::new_synthetic_x32_interrupt_post_ready(
        rom(&main),
        LoadConfig {
            region: Region::NtscUs,
            concurrent_sound: true,
        },
        InstructionModel::new(boot[0].clone(), boot[1].clone(), memory, [0; 16]).unwrap(),
        vec![0; 256],
        crate::x32::InterruptBootConfig {
            base: crate::x32::InterruptBaseProfile::Hint(base),
            interrupts: crate::x32::AdapterInterruptConfig {
                policy:
                    crate::x32::AdapterInterruptPolicy::FunctionalLocalEnabledOccurrenceResetEpoch,
                unused_sh2_mask: 0,
                unused_main_command: 0,
            },
        },
    )
    .unwrap();
    if active {
        machine
            .bus
            .x32
            .as_mut()
            .unwrap()
            .enable_active_video(crate::x32::ActiveVideoConfig {
                unused_bitmap_lower: 0,
                unused_frame_upper: 0,
                undefined_irq_clear_word: 0xa55a,
            })
            .unwrap();
    }
    if active {
        machine
            .bus
            .x32
            .as_mut()
            .unwrap()
            .advance_active_video(machine.bus.now.get());
    }
    if mapped {
        machine.enable_synthetic_x32_mapped_sound_rom().unwrap();
    }
    for _ in 0..100 {
        if machine.registers().pc == LOOP {
            return machine;
        }
        machine.step_instruction().unwrap();
    }
    panic!("MAIN IRQ fixture");
}
pub(super) fn guest(
    machine: &mut Emulator,
    address: u32,
    lanes: ByteLanes,
    value: Option<u16>,
) -> u16 {
    machine.bus.ram[0x100..0x104].copy_from_slice(&address.to_be_bytes());
    let word = value.unwrap_or(0);
    machine.bus.ram[0x104..0x106].copy_from_slice(
        &(if lanes == ByteLanes::Upper {
            word >> 8
        } else {
            word
        })
        .to_be_bytes(),
    );
    machine.bus.ram[0x106] = if value.is_none() {
        0
    } else if lanes == ByteLanes::Both {
        2
    } else {
        1
    };
    for i in 0..20 {
        if i != 0 && machine.registers().pc == DONE {
            return machine.registers().d[0] as u16;
        }
        machine.step_instruction().unwrap();
    }
    panic!("MAIN IRQ command");
}
pub(super) fn service(machine: &mut Emulator, role: Processor, grant: bool) -> zeff_sh2::Step {
    machine.advance_synthetic_x32_clocks(1).unwrap();
    machine.advance_synthetic_x32(role, grant).unwrap()
}
pub(super) fn to_pc(machine: &mut Emulator, role: Processor, target: u32) {
    for _ in 0..500 {
        if machine.synthetic_x32().unwrap().registers(role).pc == target {
            return;
        }
        service(machine, role, true);
    }
    panic!("SH2 IRQ fixture");
}
pub(super) fn ready(pwm: bool) -> Emulator {
    let mut m = fresh(pwm);
    to_pc(&mut m, Processor::Master, firmware(false, pwm).2);
    to_pc(&mut m, Processor::Slave, firmware(true, pwm).2);
    m
}
pub(super) fn future(machine: &Emulator, pwm: bool, digest: &mut Sha256) {
    let bytes = machine.encode_frontend_state().unwrap();
    let mut copy = fresh(pwm);
    copy.decode_frontend_state(&bytes).unwrap();
    let mut expected = machine.clone();
    assert_eq!(copy, expected);
    let handover = !machine
        .synthetic_x32()
        .unwrap()
        .blank_video_snapshot()
        .unwrap()
        .fm;
    for i in 0..8 {
        let role = if handover || i & 1 == 0 {
            Processor::Master
        } else {
            Processor::Slave
        };
        assert_eq!(
            service(&mut copy, role, i % 3 != 0),
            service(&mut expected, role, i % 3 != 0)
        );
        assert_eq!(copy, expected);
        assert_eq!(copy.drain_audio_samples(), expected.drain_audio_samples());
        digest.update(copy.encode_frontend_state().unwrap());
    }
}

pub(super) fn combined_wait(machine: &mut Emulator, pc: u32) {
    to_pc(machine, Processor::Master, pc);
    for _ in 0..30 {
        for grant in [false, true] {
            if let zeff_sh2::Step::Waiting { request, .. } =
                service(machine, Processor::Master, grant)
                && request.address == 0x20004000
            {
                return;
            }
        }
    }
    panic!("combined IRQ transaction did not wait");
}
