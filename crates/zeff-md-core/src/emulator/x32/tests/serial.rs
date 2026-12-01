use super::*;
use zeff_emu_common::time::Reset;

fn fresh(region: Region) -> Emulator {
    let ram = [
        0x13fc, 1, 0xa1, 0x5101, 0x13fc, 3, 0xa1, 0x5101, 0x13fc, 1, 0xa1, 0x5107, 0x2079, 0xff,
        0x100, 0x3039, 0xff, 0x104, 0x0c39, 0, 0xff, 0x106, 0x6712, 0x0c39, 1, 0xff, 0x106, 0x6704,
        0x3080, 0x6006, 0x1080, 0x6002, 0x1010, 0x4e71, 0x60d2,
    ];
    let mut code = Vec::new();
    for (index, word) in ram.into_iter().enumerate() {
        code.extend([0x33fc, word, 0xff, index as u16 * 2]);
    }
    code.extend([0x4ef9, 0xff, 0]);
    let mut image = rom(&code);
    image.resize(0x300000, 0x21);
    image[0x100..0x110].copy_from_slice(b"SEGA 32X        ");
    image[0x1b0..0x1bc].copy_from_slice(b"RA\xe8\x40\x00\x20\x00\x00\x00\x20\x00\x01");
    let mut machine = Emulator::new_synthetic_x32_serial_post_ready(image,
        LoadConfig {region, concurrent_sound:true}, model(), vec![0;256],
        crate::x32::SerialBootConfig {
            main: crate::x32::MainPostReadyConfig {
                peripherals: crate::x32::PwmStartupConfig {
                    timers: crate::x32::StartupPolicy::CompatibleActiveTimersQuiescentAdapter,
                    pwm: crate::x32::PwmPolicy::RestartPhaseOnProgramming {status_unused:0},
                }, unused_sh2_upper:0, unused_main_lower:0,
            },
            video: crate::x32::BlankVideoConfig {
                policy: crate::x32::BlankVideoPolicy::FunctionalSevenPlusThreeWordsNextAddress,
                unused_main_upper:0, unused_bitmap_upper:0, unused_frame_lower:0,
            },
            vector: crate::x32::HintVectorConfig {
                policy: crate::x32::HintVectorPolicy::FunctionalRetainedDataWords, initial:0,
            },
            save: crate::x32::SerialSaveConfig {unused_dreq:0,unused_sda:0xa4,
                policy:crate::x32::SerialSavePolicy::FunctionalMainGpioSh2RomWriteEnabledFiveMsRetainedReset},
        }).unwrap();
    for _ in 0..80 {
        if machine.registers().pc == 0xff0018 {
            return machine;
        }
        machine.step_instruction().unwrap();
    }
    panic!("serial guest startup");
}

fn access(address: u32, lanes: ByteLanes) -> BusAccess {
    BusAccess {
        logical_address: address,
        bus_address: address & !1,
        function_code: FunctionCode::SupervisorData,
        kind: AccessKind::Data,
        lanes,
    }
}
fn transfer(
    machine: &mut Emulator,
    address: u32,
    lanes: ByteLanes,
    value: Option<u16>,
) -> Result<u16, crate::hardware::bus::BusError> {
    let start = machine.bus.cpu_clock;
    let mut bus = ScheduledBus::new(
        &mut machine.bus,
        &mut machine.sound_cpu,
        &mut machine.sound_schedule,
    );
    match value {
        Some(value) => bus
            .write_cycle(access(address, lanes), value, start)
            .result
            .map(|()| 0),
        None => bus.read_cycle(access(address, lanes), start).result,
    }
}
fn guest_transfer(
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
    for index in 0..20 {
        if index != 0 && machine.registers().pc == 0xff0042 {
            return machine.registers().d[0] as u16;
        }
        machine.step_instruction().unwrap();
    }
    panic!("bounded MAIN GPIO dispatch");
}
fn line(machine: &mut Emulator, scl: bool, value: bool) {
    guest_transfer(
        machine,
        0x200000 + u32::from(!scl),
        if scl {
            ByteLanes::Upper
        } else {
            ByteLanes::Lower
        },
        Some(if scl {
            u16::from(value) << 8
        } else {
            u16::from(value)
        }),
    );
}
fn start(machine: &mut Emulator) {
    line(machine, true, false);
    line(machine, false, true);
    line(machine, true, true);
    line(machine, false, false);
    line(machine, true, false);
}
fn stop(machine: &mut Emulator) {
    line(machine, true, false);
    line(machine, false, false);
    line(machine, true, true);
    line(machine, false, true);
}
fn sda(machine: &mut Emulator) -> u8 {
    let value = guest_transfer(machine, 0x200001, ByteLanes::Lower, None) as u8;
    assert_eq!(value & 0xfe, 0xa4);
    value & 1
}
fn send(machine: &mut Emulator, value: u8) -> bool {
    for bit in (0..8).rev() {
        line(machine, false, value & (1 << bit) != 0);
        line(machine, true, true);
        line(machine, true, false);
    }
    line(machine, false, true);
    line(machine, true, true);
    let ack = sda(machine) == 0;
    line(machine, true, false);
    ack
}
fn receive(machine: &mut Emulator) -> u8 {
    line(machine, false, true);
    let mut value = 0;
    for _ in 0..8 {
        line(machine, true, true);
        value = (value << 1) | sda(machine);
        line(machine, true, false);
    }
    line(machine, false, true);
    line(machine, true, true);
    line(machine, true, false);
    value
}
fn future(machine: &Emulator, region: Region, digest: &mut Sha256) {
    let bytes = machine.encode_frontend_state().unwrap();
    let mut restored = fresh(region);
    restored.decode_frontend_state(&bytes).unwrap();
    let mut expected = machine.clone();
    assert_eq!(restored, expected);
    let mut gpio = false;
    for index in 0..32 {
        gpio |= matches!(expected.registers().pc, 0xff0038 | 0xff003c | 0xff0040);
        assert_eq!(
            restored.step_instruction().unwrap(),
            expected.step_instruction().unwrap()
        );
        for machine in [&mut restored, &mut expected] {
            machine.advance_synthetic_x32_clocks(1).unwrap();
        }
        let role = if index & 1 == 0 {
            Processor::Master
        } else {
            Processor::Slave
        };
        assert_eq!(
            restored.advance_synthetic_x32(role, index != 2),
            expected.advance_synthetic_x32(role, index != 2)
        );
        assert_eq!(restored, expected);
        assert_eq!(
            restored.drain_audio_samples(),
            expected.drain_audio_samples()
        );
        if gpio && expected.registers().pc == 0xff0042 {
            break;
        }
    }
    assert!(gpio && expected.registers().pc == 0xff0042);
    for machine in [&mut restored, &mut expected] {
        line(machine, true, false);
        line(machine, true, true);
    }
    assert_eq!(restored, expected);
    assert_eq!(
        restored.drain_audio_samples(),
        expected.drain_audio_samples()
    );
    digest.update(restored.encode_frontend_state().unwrap());
}
fn reject(machine: &mut Emulator, address: u32, lanes: ByteLanes, value: Option<u16>) {
    let before = machine.clone();
    assert!(transfer(machine, address, lanes, value).is_err());
    assert_eq!(*machine, before);
}
fn corrupt(machine: &Emulator, relative: usize, value: &[u8]) {
    let mut bytes = machine.encode_state().unwrap();
    let positions = bytes
        .windows(4)
        .enumerate()
        .filter_map(|(i, b)| (b == 0x58333253_u32.to_le_bytes()).then_some(i))
        .collect::<Vec<_>>();
    assert_eq!(positions.len(), 1);
    let base = positions[0] + 10 + 1 + 256;
    bytes[base + relative..base + relative + value.len()].copy_from_slice(value);
    let mut copy = machine.clone();
    assert!(copy.decode_state(&bytes).is_err());
    assert_eq!(copy, *machine);
}

pub(super) fn contract() {
    let mut digest = Sha256::new();
    for region in [Region::NtscUs, Region::Pal] {
        let mut machine = fresh(region);
        assert_eq!(machine.dump_save_ram(), Some(vec![0xff; 256]));
        let before = machine.clone();
        assert_eq!(
            machine.bus.x32.as_mut().unwrap().advance_with_save(
                Processor::Master,
                true,
                machine.bus.cartridge.save.as_mut(),
                None
            ),
            Err(ServiceError::CartridgeSaveUnavailable)
        );
        assert_eq!(machine, before);
        let mut overflow = machine.clone();
        overflow.bus.now = zeff_emu_common::time::MasterTicks::new(
            u64::MAX - region.master_hz().div_ceil(200) - 14,
        );
        reject(&mut overflow, 0x200001, ByteLanes::Lower, Some(1));
        for function_code in [FunctionCode::SupervisorProgram, FunctionCode::CpuSpace] {
            let mut invalid = access(0x200001, ByteLanes::Lower);
            invalid.function_code = function_code;
            let start = machine.bus.cpu_clock;
            assert!(
                ScheduledBus::new(
                    &mut machine.bus,
                    &mut machine.sound_cpu,
                    &mut machine.sound_schedule
                )
                .write_cycle(invalid, 1, start)
                .result
                .is_err()
            );
            assert_eq!(machine, before);
        }
        for _ in 0..2 {
            guest_transfer(&mut machine, 0x200000, ByteLanes::Both, Some(0));
        }
        for (address, lanes, value) in [
            (0x200000, ByteLanes::Upper, None),
            (0x200000, ByteLanes::Both, None),
            (0x200000, ByteLanes::Both, Some(1)),
            (0xa130f1, ByteLanes::Lower, Some(1)),
        ] {
            reject(&mut machine, address, lanes, value);
        }
        start(&mut machine);
        assert!(send(&mut machine, 0xae));
        assert!(send(&mut machine, 6));
        let busy = machine.bus.now.get() + region.master_hz().div_ceil(200);
        corrupt(&machine, 19, &busy.to_le_bytes());
        assert!(send(&mut machine, 0x31));
        assert!(send(&mut machine, 0x52));
        future(&machine, region, &mut digest);
        for _ in 0..3 {
            line(&mut machine, false, true);
            line(&mut machine, true, true);
            line(&mut machine, true, false);
        }
        future(&machine, region, &mut digest);
        reject(&mut machine, 0x200000, ByteLanes::Both, Some(0));
        let before = machine.clone();
        assert!(machine.load_save_ram(&[0; 256]).is_err());
        assert_eq!(machine, before);
        for bit in (0..5).rev() {
            line(&mut machine, false, 0x75 & (1 << bit) != 0);
            line(&mut machine, true, true);
            line(&mut machine, true, false);
        }
        line(&mut machine, false, true);
        line(&mut machine, true, true);
        assert_eq!(sda(&mut machine), 0);
        line(&mut machine, true, false);
        stop(&mut machine);
        let cells = machine.dump_save_ram().unwrap();
        assert_eq!((cells[6], cells[7], cells[0]), (0x31, 0x52, 0xf5));
        let before = machine.clone();
        assert!(machine.load_save_ram(&[0; 256]).is_err());
        assert_eq!(machine, before);
        for _ in 0..2 {
            guest_transfer(&mut machine, 0x200000, ByteLanes::Both, Some(0));
        }
        start(&mut machine);
        assert!(!send(&mut machine, 0xa0));
        stop(&mut machine);
        future(&machine, region, &mut digest);
        let mut reset = machine.clone();
        reset.reset();
        assert_eq!(reset.dump_save_ram(), Some(cells));
        assert!(
            !reset
                .bus
                .cartridge
                .save
                .as_ref()
                .unwrap()
                .x32_serial_import_ready(0)
        );
        let end = machine.bus.now.get() + region.master_hz().div_ceil(200);
        while machine.bus.now.get() < end {
            guest_transfer(&mut machine, 0x200001, ByteLanes::Lower, None);
        }
        start(&mut machine);
        assert!(send(&mut machine, 0xa2));
        assert!(send(&mut machine, 6));
        start(&mut machine);
        assert!(send(&mut machine, 0xa5));
        corrupt(&machine, 2, &[1]);
        corrupt(&machine, 5, &[0xaa]);
        future(&machine, region, &mut digest);
        assert_eq!(receive(&mut machine), 0x31);
        stop(&mut machine);
        machine.load_save_ram(&[0x9b; 256]).unwrap();
        assert_eq!(machine.dump_save_ram(), Some(vec![0x9b; 256]));
    }
    crate::x32::serial_cache_contract(&mut digest);
    let receipt = digest
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    #[cfg(not(target_arch = "wasm32"))]
    println!("X32_442_SERIAL={receipt}");
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_test::console_log!("X32_442_SERIAL={receipt}");
}
