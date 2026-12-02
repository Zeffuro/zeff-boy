use super::*;
mod cache;
mod cartridge;
mod control;
mod hint;
mod initialization;
mod interrupt;
mod main;
mod mapped_sound;
mod parallel;
mod post_instruction;
mod sdram_write;
mod serial;
mod vector_entry;
mod video;
use crate::x32::{Processor, SDRAM_BYTES, ServiceError, Width};
use sha2::{Digest, Sha256};
use zeff_m68k::bus::{AccessKind, BusAccess, ByteLanes, Direction, FunctionCode};
use zeff_m68k::timing::ClockedBus;

fn boot(slave: bool) -> Vec<u8> {
    let mut image = vec![0; 0x200];
    for (offset, value) in [
        (0, 0x100_u32),
        (4, 0x2603fff0),
        (8, 0x100),
        (12, 0x2603ffe0),
    ] {
        image[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
    }
    for (i, word) in [
        0xd10f_u16,
        0x6011,
        0x7102,
        0x6211,
        if slave { 0xe066 } else { 0xe055 },
        0x2101,
        0xaffe,
        0x0009,
    ]
    .into_iter()
    .enumerate()
    {
        image[0x100 + i * 2..0x102 + i * 2].copy_from_slice(&word.to_be_bytes());
    }
    image[0x140..0x144]
        .copy_from_slice(&(if slave { 0x20004024_u32 } else { 0x20004020 }).to_be_bytes());
    image
}

fn model() -> InstructionModel {
    InstructionModel::new(boot(false), boot(true), vec![0xe7; SDRAM_BYTES], [0x5a; 16]).unwrap()
}

fn rom(words: &[u16]) -> Vec<u8> {
    let mut bytes = vec![0; 0x1000];
    bytes[..8].copy_from_slice(&[0, 0xff, 0x10, 0, 0, 0, 2, 0]);
    bytes[0x100..0x110].copy_from_slice(b"SEGA MEGA DRIVE ");
    for (i, word) in words.iter().enumerate() {
        bytes[0x200 + i * 2..0x202 + i * 2].copy_from_slice(&word.to_be_bytes());
    }
    bytes
}

fn program() -> Vec<u16> {
    let mut words = Vec::new();
    for index in 0..8_u16 {
        let address = 0x5120 + index * 2;
        words.extend_from_slice(&[0x33fc, 0x1000 + index, 0x00a1, address]);
        words.extend_from_slice(&[0x13fc, 0x80 + index, 0x00a1, address]);
        words.extend_from_slice(&[0x13fc, 0x20 + index, 0x00a1, address + 1]);
    }
    words.extend_from_slice(&[
        0x33fc, 0x1234, 0x00a1, 0x5120, 0x13fc, 0xab, 0x00a1, 0x5122, 0x13fc, 0xcd, 0x00a1, 0x5123,
        0x23fc, 0x1122, 0x3344, 0x00a1, 0x5124,
    ]);
    for index in 0..8_u16 {
        words.extend_from_slice(&[0x3039 + (index << 9), 0x00a1, 0x5120 + index * 2]);
    }
    words.extend_from_slice(&[0x2439, 0x00a1, 0x5124, 0x4e71, 0x60fc]);
    words
}

fn fresh(region: Region) -> Emulator {
    Emulator::new_synthetic_x32(
        rom(&program()),
        LoadConfig {
            region,
            concurrent_sound: false,
        },
        model(),
    )
    .unwrap()
}

fn retire(machine: &mut Emulator, processor: Processor) -> zeff_sh2::Step {
    for _ in 0..6 {
        let step = machine.advance_synthetic_x32(processor, true).unwrap();
        if !matches!(step, zeff_sh2::Step::Waiting { .. }) {
            return step;
        }
    }
    panic!("bounded SH2 progress");
}

fn restored_future(machine: &Emulator, digest: &mut Sha256) {
    let bytes = machine.encode_frontend_state().unwrap();
    let mut restored = fresh(machine.region());
    restored.decode_frontend_state(&bytes).unwrap();
    let mut expected = machine.clone();
    assert_eq!(restored, expected);
    for index in 0..8 {
        expected.step_instruction().unwrap();
        restored.step_instruction().unwrap();
        let id = if index & 1 == 0 {
            Processor::Master
        } else {
            Processor::Slave
        };
        assert_eq!(
            expected.advance_synthetic_x32(id, index % 3 != 0),
            restored.advance_synthetic_x32(id, index % 3 != 0)
        );
        assert_eq!(expected, restored);
        assert_eq!(expected.framebuffer(), restored.framebuffer());
        assert_eq!(
            expected.drain_audio_samples(),
            restored.drain_audio_samples()
        );
        digest.update(expected.encode_frontend_state().unwrap());
    }
    digest.update(bytes);
}

fn access(address: u32, lanes: ByteLanes) -> BusAccess {
    BusAccess {
        logical_address: address + u32::from(lanes == ByteLanes::Lower),
        bus_address: address,
        lanes,
        kind: AccessKind::Data,
        function_code: FunctionCode::SupervisorData,
    }
}

fn rejection(machine: &mut Emulator) {
    for address in [0xa15100, 0xa15102, 0xa1511e, 0xa15130, 0xa151fe] {
        for lanes in [ByteLanes::Both, ByteLanes::Upper, ByteLanes::Lower] {
            let before = machine.clone();
            let start = machine.bus.cpu_clock;
            assert!(matches!(
                machine.bus.read_cycle(access(address, lanes), start).result,
                Err(BusError::X32 {
                    direction: Direction::Read,
                    ..
                })
            ));
            assert_eq!(*machine, before);
            assert!(matches!(
                machine
                    .bus
                    .write_cycle(access(address, lanes), 0xffff, start)
                    .result,
                Err(BusError::X32 {
                    direction: Direction::Write,
                    ..
                })
            ));
            assert_eq!(*machine, before);
        }
    }
    let before = machine.clone();
    assert!(machine.reset_cpu().is_err());
    assert!(machine.check_warm_reset().is_err());
    assert!(machine.warm_reset().is_err());
    assert_eq!(
        machine.step_sound_instruction(),
        Err(SoundFault::ExpansionUnavailable)
    );
    assert_eq!(*machine, before);
    let start = machine.bus.cpu_clock;
    assert_eq!(
        machine.bus.begin_reset_output(start).unwrap(),
        zeff_m68k::bus::BusResponse::Unsupported
    );
    assert_eq!(*machine, before);
    assert!(
        machine
            .bus
            .write_cycle(access(0xa11200, ByteLanes::Both), 0x100, start)
            .result
            .is_err()
    );
    assert_eq!(*machine, before);
    let state = machine.encode_state().unwrap();
    for length in [state.len() - 1, state.len() - 100, state.len() - 0x40000] {
        assert!(machine.decode_state(&state[..length]).is_err());
        assert_eq!(*machine, before);
    }
    let mut bare = Emulator::new(
        rom(&program()),
        LoadConfig {
            region: machine.region(),
            concurrent_sound: false,
        },
    )
    .unwrap();
    let bare_before = bare.clone();
    assert!(bare.decode_state(&state).is_err());
    assert_eq!(bare, bare_before);
    let absent = bare.encode_state().unwrap();
    assert!(machine.decode_state(&absent).is_err());
    assert_eq!(*machine, before);
    assert_eq!(
        bare.advance_synthetic_x32(Processor::Master, true),
        Err(ServiceError::Absent)
    );
    assert_eq!(bare, bare_before);
    let mut firmware = boot(false);
    firmware[0x180] ^= 1;
    let wrong =
        InstructionModel::new(firmware, boot(true), vec![0xe7; SDRAM_BYTES], [0x5a; 16]).unwrap();
    let mut other = Emulator::new_synthetic_x32(
        rom(&program()),
        LoadConfig {
            region: machine.region(),
            concurrent_sound: false,
        },
        wrong,
    )
    .unwrap();
    let other_before = other.clone();
    assert!(other.decode_state(&state).is_err());
    assert_eq!(other, other_before);
    assert!(
        Emulator::new_synthetic_x32(
            rom(&program()),
            LoadConfig {
                region: machine.region(),
                concurrent_sound: true
            },
            model()
        )
        .is_err()
    );
}

fn partial_longword() {
    let words = [0x23fc, 0xdead, 0xbeef, 0x00a1, 0x512e, 0x4e71, 0x60fe];
    let mut machine =
        Emulator::new_synthetic_x32(rom(&words), LoadConfig::default(), model()).unwrap();
    assert!(machine.step_instruction().is_err());
    assert_eq!(
        machine
            .synthetic_x32()
            .unwrap()
            .read_main_communication(0xa1512e, Width::Word),
        Ok(0xdead)
    );
    assert_eq!(
        machine
            .synthetic_x32()
            .unwrap()
            .read_main_communication(0xa1512c, Width::Word),
        Ok(0x5a5a)
    );
    let mut reset = Emulator::new_synthetic_x32(
        rom(&[0x4e70, 0x4e71, 0x60fe]),
        LoadConfig::default(),
        model(),
    )
    .unwrap();
    let expansion = reset.synthetic_x32().unwrap().clone();
    assert!(reset.step_instruction().is_err());
    assert_eq!(reset.synthetic_x32().unwrap(), &expansion);
    assert_eq!(reset.reset_pulses(), 0);
}

pub(crate) fn communication_bridge_contract() {
    let mut digest = Sha256::new();
    for region in [Region::NtscUs, Region::Pal, Region::NtscJapan] {
        let mut machine = fresh(region);
        restored_future(&machine, &mut digest);
        for _ in 0..28 {
            machine.step_instruction().unwrap();
        }
        assert_eq!(machine.peek(0xa15120), Some(0x12));
        assert_eq!(machine.peek(0xa15121), Some(0x34));
        for id in [Processor::Master, Processor::Slave] {
            assert_eq!(
                retire(&mut machine, id),
                zeff_sh2::Step::Reset(zeff_sh2::ResetKind::PowerOn)
            );
            for _ in 0..2 {
                retire(&mut machine, id);
            }
        }
        assert_eq!(
            machine
                .synthetic_x32()
                .unwrap()
                .registers(Processor::Master)
                .r[0],
            0x1234
        );
        assert_eq!(
            machine
                .synthetic_x32()
                .unwrap()
                .registers(Processor::Slave)
                .r[0],
            0x1122
        );
        restored_future(&machine, &mut digest);
        for id in [Processor::Master, Processor::Slave] {
            for _ in 0..3 {
                retire(&mut machine, id);
            }
            assert!(matches!(
                machine.advance_synthetic_x32(id, true).unwrap(),
                zeff_sh2::Step::Waiting { .. }
            ));
            let held = machine.synthetic_x32().unwrap().clone();
            machine.advance_synthetic_x32(id, false).unwrap();
            assert_eq!(machine.synthetic_x32().unwrap(), &held);
            restored_future(&machine, &mut digest);
            retire(&mut machine, id);
        }
        assert_eq!(
            machine
                .synthetic_x32()
                .unwrap()
                .registers(Processor::Master)
                .r[2],
            0xffffabcd
        );
        assert_eq!(
            machine
                .synthetic_x32()
                .unwrap()
                .registers(Processor::Slave)
                .r[2],
            0x3344
        );
        for _ in 0..9 {
            machine.step_instruction().unwrap();
        }
        let data = machine.registers().d;
        assert_eq!(data[0], 0x1234);
        assert_eq!(data[1], 0x55);
        assert_eq!(data[2], 0x11220066);
        assert_eq!(data[3], 0x66);
        for (index, value) in data.iter().enumerate().skip(4) {
            assert_eq!(
                value & 0xffff,
                0x8000 + ((index as u32) << 8) + 0x20 + index as u32
            );
        }
        rejection(&mut machine);
        let communication: Vec<_> = (0..16)
            .map(|offset| machine.peek(0xa15120 + offset))
            .collect();
        machine.reset();
        assert_eq!(
            machine
                .synthetic_x32()
                .unwrap()
                .registers(Processor::Master),
            zeff_sh2::Registers::default()
        );
        assert_eq!(
            (0..16)
                .map(|offset| machine.peek(0xa15120 + offset))
                .collect::<Vec<_>>(),
            communication
        );
        restored_future(&machine, &mut digest);
    }
    partial_longword();
    let receipt = digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<Vec<_>>()
        .join("");
    #[cfg(not(target_arch = "wasm32"))]
    println!("X32_430_BRIDGE={receipt}");
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_test::console_log!("X32_430_BRIDGE={receipt}");
    cartridge::contract();
    cache::contract();
    initialization::contract();
    control::contract();
    main::contract();
    video::contract();
    parallel::contract();
    hint::contract();
    serial::contract();
    interrupt::contract();
    vector_entry::contract();
    interrupt::active_contract();
    sdram_write::contract();
    mapped_sound::contract();
    post_instruction::contract();
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn external_memory_editor_refuses_active_expansion_without_changing_legacy_ram_api() {
    let mut emu = fresh(Region::NtscUs);
    let before = emu.clone();
    emu.debug_write_memory(&[]).unwrap();
    assert_eq!(emu, before);
    for writes in [
        vec![(0xff0041, 0xa5)],
        vec![(0xa10009, 0x40)],
        vec![(0xff0041, 0xa5), (0xa10003, 0)],
    ] {
        assert_eq!(emu.validate_debug_memory_writes(&writes), Err(writes[0].0));
        assert_eq!(emu.debug_write_memory(&writes), Err(writes[0].0));
        assert_eq!(emu, before);
    }
    emu.debug_write_ram(&[(0xff0041, 0xa5)]).unwrap();
    assert_eq!(emu.peek(0xff0041), Some(0xa5));
}
