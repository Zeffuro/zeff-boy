use super::*;
use zeff_emu_common::{save_ram::SaveRamKind, time::Reset};
use zeff_sh2::bus::{AccessKind as ShKind, Request};

fn profile() -> crate::x32::ParallelBootConfig {
    crate::x32::ParallelBootConfig {
        main: crate::x32::MainPostReadyConfig {
            peripherals: crate::x32::PwmStartupConfig {
                timers: crate::x32::StartupPolicy::CompatibleActiveTimersQuiescentAdapter,
                pwm: crate::x32::PwmPolicy::RestartPhaseOnProgramming { status_unused: 0 },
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
        save: crate::x32::ParallelSaveConfig {
            unused_dreq: 0xa0,
            time_readback: 0x5c,
        },
    }
}
fn image(cells: usize) -> (Vec<u8>, u32, u32) {
    let mut ram = vec![0x13fc, 1, 0xa1, 0x5101, 0x13fc, 3, 0xa1, 0x5101];
    ram.extend([
        0x33fc, 0xa0, 0xa1, 0x5106, 0x08f9, 0, 0xa1, 0x5107, 0x3039, 0xa1, 0x5106,
    ]);
    for (address, value) in [
        (0xa130f1, 1),
        (0x200001, 0x5a),
        (0xa130f1, 3),
        (0x200001, 0x77),
    ] {
        ram.extend([0x13fc, value, (address >> 16) as u16, address as u16]);
    }
    ram.extend([0x1239, 0x20, 1, 0x1c39, 0xa1, 0x30f1]);
    for (control, opcode) in [(0, 0x1439), (2, 0x1639)] {
        ram.extend([0x13fc, control, 0xa1, 0x30f1, opcode, 0x20, 1]);
    }
    for (address, value) in [
        (0xa130f1, 1),
        (0x200001, 0x47),
        (0x200003, 0x47),
        (0xa15105, 2),
    ] {
        ram.extend([0x13fc, value, (address >> 16) as u16, address as u16]);
    }
    ram.extend([
        0x08b9, 0, 0xa1, 0x5107, 0x13fc, 0xa5, 0x90, 5, 0x1839, 0x90, 5, 0x33fc, 0xa1, 0xa1, 0x5106,
    ]);
    let blocked = 0xff0000 + ram.len() as u32 * 2;
    ram.extend([0x4e71, 0x08b9, 0, 0xa1, 0x5107, 0x3a39, 0xa1, 0x5106]);
    let looping = 0xff0000 + ram.len() as u32 * 2;
    ram.extend([0x4e71, 0x60fc]);
    let mut main = Vec::new();
    for (index, word) in ram.into_iter().enumerate() {
        main.extend([0x33fc, word, 0xff, index as u16 * 2]);
    }
    main.extend([0x4ef9, 0xff, 0]);
    let mut bytes = rom(&main);
    bytes.resize(0x300000, 0x21);
    bytes[0x100..0x110].copy_from_slice(b"SEGA 32X        ");
    bytes[0x1b0..0x1b8].copy_from_slice(b"RA\xf8\x20\x00\x20\x00\x01");
    bytes[0x1b8..0x1bc].copy_from_slice(&(0x200000 + cells as u32 * 2 - 1).to_be_bytes());
    (bytes, blocked, looping)
}
fn firmware(slave: bool) -> Vec<u8> {
    let mut words = Vec::<u16>::new();
    let mut literals = Vec::<(usize, u8, u32)>::new();
    let literal = |words: &mut Vec<u16>, literals: &mut Vec<(usize, u8, u32)>, reg, value| {
        literals.push((words.len(), reg, value));
        words.push(0);
    };
    literal(&mut words, &mut literals, 1, 0xffffffe0);
    for value in [1, 0xa8, 0x55, 0xab8, 0, 0, 0x59] {
        literal(&mut words, &mut literals, 0, 0xa55a0000 | value);
        words.extend([0x2102, 0x7104]);
    }
    literal(
        &mut words,
        &mut literals,
        1,
        if slave { 0x22200003 } else { 0x22200001 },
    );
    words.extend([
        0x6010,
        0x6203,
        if slave { 0xe066 } else { 0xe055 },
        0x2100,
        0xaffe,
        9,
    ]);
    let mut boot = vec![0; 0x300];
    for (offset, value) in [
        (0, 0x100_u32),
        (4, 0x2603fff0),
        (8, 0x100),
        (12, 0x2603ffe0),
    ] {
        boot[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
    }
    for (slot, (index, reg, value)) in literals.into_iter().enumerate() {
        let address = 0x200 + slot * 4;
        let pc = 0x100 + index * 2;
        words[index] = 0xd000 | u16::from(reg) << 8 | ((address - ((pc + 4) & !3)) / 4) as u16;
        boot[address..address + 4].copy_from_slice(&value.to_be_bytes());
    }
    for (index, word) in words.into_iter().enumerate() {
        boot[0x100 + index * 2..0x102 + index * 2].copy_from_slice(&word.to_be_bytes());
    }
    boot
}
fn fresh(cells: usize) -> Emulator {
    Emulator::new_synthetic_x32_parallel_post_ready(
        image(cells).0,
        LoadConfig {
            region: Region::NtscUs,
            concurrent_sound: true,
        },
        InstructionModel::new(
            firmware(false),
            firmware(true),
            vec![0; SDRAM_BYTES],
            [0; 16],
        )
        .unwrap(),
        vec![0; 256],
        profile(),
    )
    .unwrap()
}
fn to_pc(machine: &mut Emulator, pc: u32) {
    for _ in 0..300 {
        if machine.registers().pc == pc {
            return;
        }
        machine.step_instruction().unwrap();
    }
    panic!("bounded MAIN save fixture");
}
fn future(machine: &Emulator, cells: usize, digest: &mut Sha256) {
    let bytes = machine.encode_frontend_state().unwrap();
    let mut copy = fresh(cells);
    copy.decode_frontend_state(&bytes).unwrap();
    let mut expected = machine.clone();
    assert_eq!(copy, expected);
    for index in 0..8 {
        let step = expected.step_instruction().unwrap();
        assert_eq!(copy.step_instruction().unwrap(), step);
        if expected.synthetic_x32().unwrap().processors_released() {
            copy.advance_synthetic_x32_clocks(index % 3 + 1).unwrap();
            expected
                .advance_synthetic_x32_clocks(index % 3 + 1)
                .unwrap();
            let role = if index & 1 == 0 {
                Processor::Master
            } else {
                Processor::Slave
            };
            let step = expected
                .advance_synthetic_x32(role, index % 3 != 0)
                .unwrap();
            assert_eq!(
                copy.advance_synthetic_x32(role, index % 3 != 0).unwrap(),
                step
            );
        }
        assert_eq!(copy, expected);
        assert_eq!(copy.drain_audio_samples(), expected.drain_audio_samples());
        digest.update(copy.encode_frontend_state().unwrap());
    }
}
fn rejected(machine: &mut Emulator, address: u32, lanes: ByteLanes, value: Option<u16>) {
    let before = machine.clone();
    let start = machine.bus.cpu_clock;
    let mut bus = ScheduledBus::new(
        &mut machine.bus,
        &mut machine.sound_cpu,
        &mut machine.sound_schedule,
    );
    let failed = if let Some(value) = value {
        bus.write_cycle(access(address, lanes), value, start)
            .result
            .is_err()
    } else {
        bus.read_cycle(access(address, lanes), start)
            .result
            .is_err()
    };
    assert!(failed);
    assert_eq!(*machine, before);
}

fn dma_guard() {
    let mut bytes = image(512).0;
    let mut words = Vec::<u16>::new();
    for value in [
        0x8114, 0x8f02, 0x9301, 0x9400, 0x9500, 0x9600, 0x9700, 0x4000,
    ] {
        words.extend([0x33fc, value, 0xc0, 4]);
    }
    words.extend([0x4e71, 0x60fc]);
    for (index, word) in words.into_iter().enumerate() {
        bytes[0x200 + index * 2..0x202 + index * 2].copy_from_slice(&word.to_be_bytes());
    }
    let mut machine = Emulator::new_synthetic_x32_parallel_post_ready(
        bytes,
        LoadConfig {
            region: Region::NtscUs,
            concurrent_sound: true,
        },
        InstructionModel::new(
            firmware(false),
            firmware(true),
            vec![0; SDRAM_BYTES],
            [0; 16],
        )
        .unwrap(),
        vec![0; 256],
        profile(),
    )
    .unwrap();
    to_pc(&mut machine, 0x240);
    crate::Vdp::assert_x32_dma_guard(&machine.bus.cartridge);
    let before = machine.clone();
    let start = machine.bus.cpu_clock;
    let result = ScheduledBus::new(
        &mut machine.bus,
        &mut machine.sound_cpu,
        &mut machine.sound_schedule,
    )
    .write_cycle(access(0xc00004, ByteLanes::Both), 0x80, start);
    assert!(matches!(
        result.result,
        Err(crate::BusError::VdpPort(crate::VdpPortError::Dma(
            crate::VdpDmaError::UnsupportedSource(0)
        )))
    ));
    assert_eq!(machine, before);
}

pub(super) fn contract() {
    dma_guard();
    let mut digest = Sha256::new();
    crate::x32::parallel_cache_contract(&mut digest);
    let mut serial = image(512).0;
    serial[0x1b2..0x1b4].copy_from_slice(&[0xe8, 0x40]);
    assert!(crate::cartridge::Cartridge::new_x32_parallel(serial).is_err());
    for cells in [512, 32768] {
        assert!(crate::cartridge::Cartridge::new(image(cells).0).is_err());
        let mut machine = fresh(cells);
        assert_eq!(
            machine.save_ram_kind(),
            SaveRamKind::known_nonvolatile(cells)
        );
        machine
            .synthetic_x32()
            .unwrap()
            .validate_cartridge(&machine.bus.cartridge.bytes)
            .unwrap();
        let mut malformed = machine.clone();
        malformed
            .bus
            .cartridge
            .save
            .as_mut()
            .unwrap()
            .x32_parallel_control(1);
        assert!(malformed.encode_frontend_state().is_err());
        let (_, blocked, looping) = image(cells);
        to_pc(&mut machine, blocked);
        let regs = machine.registers();
        assert_eq!(
            [
                regs.d[0] & 65535,
                regs.d[1] & 255,
                regs.d[2] & 255,
                regs.d[3] & 255,
                regs.d[4] & 255,
                regs.d[6] & 255
            ],
            [0xa1, 0x5a, 0x21, 0x21, 0xa5, 0x5c]
        );
        assert!(
            machine
                .synthetic_x32()
                .unwrap()
                .parallel_owner()
                .unwrap()
                .rv
        );
        assert_eq!(regs.status_register() & zeff_m68k::ZERO, 0);
        assert_eq!(
            machine
                .bus
                .cartridge
                .save
                .as_ref()
                .unwrap()
                .x32_parallel_byte(0x200005),
            Some(0xa5)
        );
        for (address, lanes, value) in [
            (0x880200, ByteLanes::Both, None),
            (0x900000, ByteLanes::Lower, None),
            (0x200000, ByteLanes::Upper, None),
            (0x200000, ByteLanes::Both, None),
            (0xa130f0, ByteLanes::Lower, Some(4)),
            (0xa130f0, ByteLanes::Both, None),
            (0xa130f0, ByteLanes::Both, Some(1)),
            (0xa130f2, ByteLanes::Lower, Some(1)),
            (0xa15106, ByteLanes::Both, Some(4)),
        ] {
            rejected(&mut machine, address, lanes, value);
        }
        for (role, address) in [
            (Processor::Master, 0x22200001),
            (Processor::Slave, 0x22200003),
        ] {
            let mut found = false;
            for _ in 0..150 {
                if let zeff_sh2::Step::Waiting { request, token } =
                    machine.advance_synthetic_x32(role, true).unwrap()
                    && request
                        == (Request {
                            address,
                            width: Width::Byte,
                            kind: ShKind::Data,
                            write: None,
                        })
                {
                    assert_eq!(token, 1);
                    found = true;
                    break;
                }
            }
            assert!(found, "real SH2 save read did not wait");
            let before = machine.clone();
            assert!(machine.load_save_ram(&vec![0x33; cells]).is_err());
            assert_eq!(machine, before);
        }
        future(&machine, cells, &mut digest);
        to_pc(&mut machine, looping);
        assert!(
            !machine
                .synthetic_x32()
                .unwrap()
                .parallel_owner()
                .unwrap()
                .rv
        );
        assert_eq!(machine.registers().d[5] & 65535, 0xa0);
        rejected(&mut machine, 0xa130f0, ByteLanes::Lower, Some(1));
        for role in [Processor::Master, Processor::Slave] {
            for _ in 0..35 {
                machine.advance_synthetic_x32(role, true).unwrap();
            }
            assert_eq!(machine.synthetic_x32().unwrap().registers(role).r[2], 0x47);
        }
        assert_eq!(&machine.dump_save_ram().unwrap()[..3], &[0x55, 0x66, 0xa5]);
        future(&machine, cells, &mut digest);
        let raw = machine.encode_state().unwrap();
        let mut bad = raw.clone();
        let tag = bad
            .windows(8)
            .rposition(|bytes| bytes == b"X32PAR01")
            .unwrap();
        bad[tag] ^= 1;
        let before = machine.clone();
        assert!(machine.decode_state(&bad).is_err());
        assert_eq!(machine, before);
        for invalid in [0, 1, 2] {
            let mut malformed = machine.clone();
            match invalid {
                0 => malformed.bus.cartridge.save = None,
                1 => {
                    malformed.bus.cartridge.save.as_mut().unwrap().bytes =
                        vec![0; cells - 1].into_boxed_slice()
                }
                _ => {
                    let save = malformed.bus.cartridge.save.as_mut().unwrap();
                    save.enabled = false;
                    save.write_protected = true;
                }
            }
            assert!(malformed.encode_frontend_state().is_err());
        }
        let before = machine.clone();
        assert!(machine.load_save_ram(&vec![0; cells - 1]).is_err());
        assert_eq!(machine, before);
        machine.load_save_ram(&vec![0x38; cells]).unwrap();
        let persisted = machine.dump_save_ram().unwrap();
        machine.reset();
        assert_eq!(machine.dump_save_ram().unwrap(), persisted);
        assert!(!machine.bus.cartridge.save.as_ref().unwrap().enabled);
        assert!(
            !machine
                .synthetic_x32()
                .unwrap()
                .parallel_owner()
                .unwrap()
                .rv
        );
        future(&machine, cells, &mut digest);
    }
    let receipt = digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<Vec<_>>()
        .join("");
    #[cfg(not(target_arch = "wasm32"))]
    println!("X32_440_SAVE={receipt}");
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_test::console_log!("X32_440_SAVE={receipt}");
}
