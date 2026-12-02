use super::*;
use std::sync::Arc;
use zeff_sh2::bus::Request;
use zeff_sh2::{Fault, Step};

fn boot_image(slave: bool) -> Vec<u8> {
    let mut image = vec![0; 0x200];
    for (offset, value) in [
        (0, 0x100_u32),
        (4, 0x2603fff0),
        (8, 0x100),
        (12, 0x2603ffe0),
    ] {
        image[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
    }
    for (index, opcode) in [0xd007_u16, 0x402b, 0x0009].into_iter().enumerate() {
        image[0x100 + index * 2..0x102 + index * 2].copy_from_slice(&opcode.to_be_bytes());
    }
    image[0x120..0x124]
        .copy_from_slice(&(if slave { 0x02000500_u32 } else { 0x22000400 }).to_be_bytes());
    image
}

fn make_model() -> InstructionModel {
    InstructionModel::new(
        boot_image(false),
        boot_image(true),
        vec![0xe7; SDRAM_BYTES],
        [0; 16],
    )
    .unwrap()
}

fn cartridge_image() -> Vec<u8> {
    let main = [
        0x2039, 0, 0x800, 0x2239, 0, 0x804, 0x3439, 0xa1, 0x5120, 0x3639, 0xa1, 0x5122, 0x3839,
        0xa1, 0x5124, 0x3a39, 0xa1, 0x5128, 0x3c39, 0xa1, 0x512a, 0x3e39, 0xa1, 0x512c, 0x4e71,
        0x60fc,
    ];
    let mut image = rom(&main);
    let code = [
        0xd10f_u16, 0x6010, 0xd20f, 0x2201, 0x7102, 0x6011, 0x7202, 0x2201, 0x7102, 0x6012, 0xd30c,
        0x2302, 0x7202, 0x2201, 0xaffe, 0x0009,
    ];
    for (offset, data, comm, ram) in [
        (0x400, 0x02000800_u32, 0x20004020_u32, 0x26000000_u32),
        (0x500, 0x22000800, 0x20004028, 0x26000004),
    ] {
        for (index, opcode) in code.into_iter().enumerate() {
            image[offset + index * 2..offset + 2 + index * 2]
                .copy_from_slice(&opcode.to_be_bytes());
        }
        for (slot, value) in [(0x40, data), (0x44, comm), (0x48, ram)] {
            image[offset + slot..offset + slot + 4].copy_from_slice(&value.to_be_bytes());
        }
    }
    image[0x800..0x808].copy_from_slice(&[0x91, 0xa2, 0xb3, 0xc4, 0xd5, 0xe6, 0xf7, 8]);
    image
}

fn fresh_cart(region: Region) -> Emulator {
    Emulator::new_synthetic_x32_cartridge(
        cartridge_image(),
        LoadConfig {
            region,
            concurrent_sound: false,
        },
        make_model(),
    )
    .unwrap()
}

fn future(machine: &Emulator, digest: &mut Sha256) {
    let bytes = machine.encode_frontend_state().unwrap();
    let mut copy = fresh_cart(machine.region());
    copy.decode_frontend_state(&bytes).unwrap();
    let mut expected = machine.clone();
    for index in 0..8 {
        assert_eq!(copy.step_instruction(), expected.step_instruction());
        let id = if index & 1 == 0 {
            Processor::Master
        } else {
            Processor::Slave
        };
        assert_eq!(
            copy.advance_synthetic_x32(id, index % 3 != 0),
            expected.advance_synthetic_x32(id, index % 3 != 0)
        );
        assert_eq!(copy, expected);
        assert_eq!(copy.drain_audio_samples(), expected.drain_audio_samples());
        digest.update(copy.encode_frontend_state().unwrap());
    }
    digest.update(bytes);
}

fn boot_to_cartridge(machine: &mut Emulator, id: Processor) {
    assert!(matches!(retire(machine, id), Step::Reset(_)));
    for _ in 0..3 {
        assert!(matches!(retire(machine, id), Step::Instruction { .. }));
    }
}

fn state_rejections(machine: &mut Emulator) {
    let state = machine.encode_state().unwrap();
    let before = machine.clone();
    for end in [state.len() - 1, state.len() - 0x40000] {
        assert!(machine.decode_state(&state[..end]).is_err());
        assert_eq!(*machine, before);
    }
    let config = LoadConfig {
        region: machine.region(),
        concurrent_sound: false,
    };
    let mut absent = Emulator::new_synthetic_x32(cartridge_image(), config, make_model()).unwrap();
    let old_state = absent.encode_state().unwrap();
    let old = absent.clone();
    assert!(absent.decode_state(&state).is_err());
    assert_eq!(absent, old);
    assert!(machine.decode_state(&old_state).is_err());
    assert_eq!(*machine, before);
    let mut other_image = cartridge_image();
    other_image[0x808] ^= 1;
    let mut other =
        Emulator::new_synthetic_x32_cartridge(other_image, config, make_model()).unwrap();
    let other_before = other.clone();
    assert!(other.decode_state(&state).is_err());
    assert_eq!(other, other_before);
    let copied = Arc::from(machine.rom_bytes().to_vec());
    assert!(
        machine
            .synthetic_x32()
            .unwrap()
            .validate_cartridge(&copied)
            .is_err()
    );
    machine
        .synthetic_x32()
        .unwrap()
        .validate_cartridge(&machine.bus.cartridge.bytes)
        .unwrap();
    assert!(
        Emulator::new_synthetic_x32(
            cartridge_image(),
            config,
            machine.synthetic_x32().unwrap().clone()
        )
        .is_err()
    );
    let mut busy = make_model();
    busy.advance(Processor::Master, false).unwrap();
    assert!(Emulator::new_synthetic_x32_cartridge(cartridge_image(), config, busy).is_err());
}

fn actual_write_rejection() {
    let mut image = cartridge_image();
    for (index, opcode) in [0xd10f_u16, 0xe02a, 0x2102].into_iter().enumerate() {
        image[0x400 + index * 2..0x402 + index * 2].copy_from_slice(&opcode.to_be_bytes());
    }
    image[0x440..0x444].copy_from_slice(&0x22000800_u32.to_be_bytes());
    let mut machine =
        Emulator::new_synthetic_x32_cartridge(image, LoadConfig::default(), make_model()).unwrap();
    boot_to_cartridge(&mut machine, Processor::Master);
    for _ in 0..2 {
        retire(&mut machine, Processor::Master);
    }
    let bytes = machine.rom_bytes().to_vec();
    assert!(matches!(
        machine.advance_synthetic_x32(Processor::Master, true),
        Err(ServiceError::Cpu(Fault::Bus {
            source: crate::x32::BusError::ReadOnly(0x22000800),
            ..
        }))
    ));
    assert_eq!(machine.rom_bytes(), bytes);
    let state = machine.encode_state().unwrap();
    let mut restored = machine.clone();
    restored.decode_state(&state).unwrap();
    assert_eq!(
        restored.advance_synthetic_x32(Processor::Master, true),
        Err(ServiceError::Cpu(Fault::Halted))
    );
    assert_eq!(restored.rom_bytes(), bytes);
}

pub(super) fn contract() {
    let mut digest = Sha256::new();
    for region in [Region::NtscUs, Region::Pal, Region::NtscJapan] {
        let mut machine = fresh_cart(region);
        for _ in 0..2 {
            machine.step_instruction().unwrap();
        }
        assert_eq!(&machine.registers().d[..2], &[0x91a2b3c4, 0xd5e6f708]);
        future(&machine, &mut digest);
        for id in [Processor::Master, Processor::Slave] {
            boot_to_cartridge(&mut machine, id);
            let pc = machine.synthetic_x32().unwrap().registers(id).pc;
            assert_eq!(
                pc,
                if id == Processor::Master {
                    0x22000400
                } else {
                    0x02000500
                }
            );
            assert!(matches!(
                machine.advance_synthetic_x32(id, false).unwrap(),
                Step::Waiting {
                    request: Request {
                        kind: zeff_sh2::bus::AccessKind::Fetch,
                        ..
                    },
                    ..
                }
            ));
            let held = machine.clone();
            machine.advance_synthetic_x32(id, false).unwrap();
            assert_eq!(machine, held);
            future(&machine, &mut digest);
            assert!(matches!(
                machine.advance_synthetic_x32(id, true).unwrap(),
                Step::Waiting {
                    request: Request {
                        width: Width::Long,
                        kind: zeff_sh2::bus::AccessKind::Data,
                        ..
                    },
                    ..
                }
            ));
            future(&machine, &mut digest);
            retire(&mut machine, id);
            assert!(matches!(
                machine.advance_synthetic_x32(id, true).unwrap(),
                Step::Waiting {
                    request: Request {
                        width: Width::Byte,
                        ..
                    },
                    ..
                }
            ));
            future(&machine, &mut digest);
            retire(&mut machine, id);
            assert_eq!(
                machine.synthetic_x32().unwrap().registers(id).r[0],
                0xffffff91
            );
            for _ in 0..7 {
                retire(&mut machine, id);
            }
            assert!(matches!(
                machine.advance_synthetic_x32(id, true).unwrap(),
                Step::Waiting {
                    request: Request {
                        width: Width::Long,
                        ..
                    },
                    ..
                }
            ));
            future(&machine, &mut digest);
            retire(&mut machine, id);
            for _ in 0..4 {
                retire(&mut machine, id);
            }
            assert_eq!(
                machine.synthetic_x32().unwrap().registers(id).r[0],
                0xd5e6f708
            );
        }
        for _ in 0..6 {
            machine.step_instruction().unwrap();
        }
        assert_eq!(
            &machine.registers().d[2..],
            &[0xff91, 0xb3c4, 0xf708, 0xff91, 0xb3c4, 0xf708]
        );
        let component = machine.synthetic_x32().unwrap().encode_state().unwrap();
        assert_eq!(
            &component[component.len() - SDRAM_BYTES..component.len() - SDRAM_BYTES + 8],
            &[0xd5, 0xe6, 0xf7, 8, 0xd5, 0xe6, 0xf7, 8]
        );
        state_rejections(&mut machine);
        future(&machine, &mut digest);
        machine.reset();
        machine
            .synthetic_x32()
            .unwrap()
            .validate_cartridge(&machine.bus.cartridge.bytes)
            .unwrap();
        future(&machine, &mut digest);
    }
    actual_write_rejection();
    let receipt = digest
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join("");
    #[cfg(not(target_arch = "wasm32"))]
    println!("X32_431_CARTRIDGE={receipt}");
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_test::console_log!("X32_431_CARTRIDGE={receipt}");
}
