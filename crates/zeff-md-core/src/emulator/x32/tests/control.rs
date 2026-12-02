mod startup;
use super::*;
use crate::x32::ServiceError;
use zeff_sh2::{Fault, ResetKind, Step};

const HOLD_PC: u32 = 0xff0036;

fn vector() -> Vec<u8> {
    let mut bytes = vec![0xe7; 256];
    bytes[4..8].copy_from_slice(&0x00880200_u32.to_be_bytes());
    bytes
}
fn control_boot(slave: bool, short: bool) -> Vec<u8> {
    let mut bytes = vec![0; 0x300];
    for (offset, value) in [
        (0, 0x100_u32),
        (4, 0x2603fff0),
        (8, 0x180),
        (12, 0x2603ffe0),
        (0x180, 0x200),
        (0x184, 0xffffffe0),
        (0x188, 0xffff8446),
        (0x18c, 0xfffffe92),
        (0x190, if slave { 0x02000500 } else { 0x02000400 }),
        (0x194, 0xfffffe91),
    ] {
        bytes[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
    }
    let mut code = vec![0xd81f, 0xd920];
    for _ in 0..7 {
        code.extend([0x6086, 0x2902, 0x7904]);
    }
    fn literal(code: &mut Vec<u16>, register: u16, address: u32) {
        let pc = 0x100 + code.len() as u32 * 2;
        code.push(0xd000 | register << 8 | ((address - ((pc + 4) & !3)) / 4) as u16);
    }
    if !slave {
        literal(&mut code, 1, 0x188);
        code.extend([0xe000, 0x2101]);
    }
    literal(&mut code, 1, 0x194);
    code.extend([0xe000, 0x2100]);
    literal(&mut code, 1, 0x18c);
    code.extend([0xe011, 0x2100]);
    literal(&mut code, 0, 0x190);
    code.extend([0x402b, 0x0009]);
    if short {
        code = vec![0xd103, 0x6010, 0xc802, 0x0229, 0xaffe, 0x0009];
        bytes[0x110..0x114].copy_from_slice(&0x20004000_u32.to_be_bytes());
    }
    for (i, op) in code.into_iter().enumerate() {
        bytes[0x100 + i * 2..0x102 + i * 2].copy_from_slice(&op.to_be_bytes());
    }
    for (i, value) in [1_u32, 0xa8, 0x55, 0xab8, 8, 0, 0x59]
        .into_iter()
        .enumerate()
    {
        bytes[0x200 + i * 4..0x204 + i * 4].copy_from_slice(&(0xa55a0000 | value).to_be_bytes());
    }
    bytes
}
fn image(short: bool) -> (Vec<u8>, u32, u32) {
    let mut ram = if short {
        vec![]
    } else {
        vec![0x2639, 0x00a1, 0x30ec]
    };
    ram.extend([0x13fc, 1, 0x00a1, 0x5101]);
    let held = 0xff0000 + ram.len() as u32 * 2;
    if !short {
        ram.extend([
            0x3039, 0x0088, 0x0010, 0x2239, 0, 4, 0x13fc, 1, 0x00a1, 0x5105, 0x3439, 0x0090,
            0x0010, 0x4eb9, 0x0088, 0x0600,
        ]);
    }
    ram.extend([0x13fc, 3, 0x00a1, 0x5101]);
    let released = 0xff0000 + ram.len() as u32 * 2;
    ram.extend([0x13fc, 1, 0x00a1, 0x5101, 0x4e71, 0x60fc]);
    let mut bytes = ram_image(&ram);
    if !short {
        bytes.resize(0x100020, 0);
        bytes[0x10..0x12].copy_from_slice(&0x1234_u16.to_be_bytes());
        bytes[0x100010..0x100012].copy_from_slice(&0xabcd_u16.to_be_bytes());
    }
    for (offset, code) in [
        (
            0x400,
            &[0xd10f_u16, 0xd010, 0x2102, 0xd210, 0x2201, 0xaffe, 9][..],
        ),
        (0x500, &[0xd10f_u16, 0x6012, 0xd20f, 0x2201, 0xaffe, 9][..]),
    ] {
        for (i, op) in code.iter().enumerate() {
            bytes[offset + i * 2..offset + 2 + i * 2].copy_from_slice(&op.to_be_bytes());
        }
    }
    for (offset, value) in [
        (0x440, 0x06000000_u32),
        (0x444, 0x12345678),
        (0x448, 0x20004020),
        (0x540, 0x06000000),
        (0x544, 0x20004022),
    ] {
        bytes[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
    }
    bytes[0x600..0x604].copy_from_slice(&[0x78, 0x55, 0x4e, 0x75]);
    (bytes, held, released)
}
fn ram_image(ram: &[u16]) -> Vec<u8> {
    let mut main = Vec::new();
    for (i, op) in ram.iter().enumerate() {
        main.extend([0x33fc, *op, 0x00ff, i as u16 * 2]);
    }
    main.extend([0x4ef9, 0x00ff, 0]);
    rom(&main)
}
fn model(short: bool) -> InstructionModel {
    InstructionModel::new(
        control_boot(false, short),
        control_boot(true, short),
        vec![0x93; SDRAM_BYTES],
        [0; 16],
    )
    .unwrap()
}
fn fresh(region: Region, unused: u8, short: bool) -> Emulator {
    Emulator::new_synthetic_x32_control_boundary(
        image(short).0,
        LoadConfig {
            region,
            concurrent_sound: false,
        },
        model(short),
        vector(),
        unused,
    )
    .unwrap()
}
fn main_to(machine: &mut Emulator, pc: u32) {
    for _ in 0..100 {
        if machine.registers().pc == pc {
            return;
        }
        machine.step_instruction().unwrap();
    }
    panic!("bounded MAIN boundary");
}
fn retire(machine: &mut Emulator, id: Processor) -> Step {
    for _ in 0..20 {
        let step = machine.advance_synthetic_x32(id, true).unwrap();
        if !matches!(step, Step::Waiting { .. }) {
            return step;
        }
    }
    panic!("bounded controlled instruction");
}
fn future(machine: &Emulator, digest: &mut Sha256) {
    let state = machine.encode_frontend_state().unwrap();
    let mut copy = fresh(machine.region(), 0x24, false);
    copy.decode_frontend_state(&state).unwrap();
    let mut expected = machine.clone();
    for i in 0..16 {
        if copy.registers().pc != HOLD_PC {
            assert_eq!(copy.step_instruction(), expected.step_instruction());
        }
        let id = if i & 1 == 0 {
            Processor::Master
        } else {
            Processor::Slave
        };
        assert_eq!(
            copy.advance_synthetic_x32(id, i % 3 != 1),
            expected.advance_synthetic_x32(id, i % 3 != 1)
        );
        assert_eq!(copy, expected);
        assert_eq!(copy.drain_audio_samples(), expected.drain_audio_samples());
        digest.update(copy.encode_frontend_state().unwrap());
    }
    digest.update(state);
}
fn held_rejections(machine: &mut Emulator) {
    let bytes = machine.encode_state().unwrap();
    let before = machine.clone();
    for (back, value) in [(7, 0x80), (6, 2), (5, 4), (4, 1), (2, 1)] {
        let mut bad = bytes.clone();
        let offset = bad.len() - back;
        bad[offset] = value;
        assert!(machine.decode_state(&bad).is_err());
        assert_eq!(*machine, before);
    }
    assert!(machine.decode_state(&bytes[..bytes.len() - 1]).is_err());
    assert_eq!(*machine, before);
    assert!(machine.advance_synthetic_x32_clocks(4).is_err());
    assert_eq!(*machine, before);
    for id in [Processor::Master, Processor::Slave] {
        assert_eq!(
            machine.advance_synthetic_x32(id, true),
            Err(ServiceError::ResetHeld)
        );
        assert_eq!(*machine, before);
    }
}
fn sample_inputs(digest: &mut Sha256) {
    let (_, held, released) = image(true);
    for unused in (0..32).map(|n| n << 2) {
        let mut machine = fresh(Region::NtscUs, unused, true);
        main_to(&mut machine, held);
        assert_eq!(
            machine.advance_synthetic_x32(Processor::Master, true),
            Err(ServiceError::ResetHeld)
        );
        machine.step_instruction().unwrap();
        assert_eq!(machine.registers().pc, released);
        for id in [Processor::Master, Processor::Slave] {
            assert_eq!(retire(&mut machine, id), Step::Reset(ResetKind::PowerOn));
            retire(&mut machine, id);
            let Step::Waiting { request, .. } = machine.advance_synthetic_x32(id, true).unwrap()
            else {
                panic!("external control read");
            };
            assert_eq!(request.address, 0x20004000);
            if unused == 0 {
                let state = machine.encode_frontend_state().unwrap();
                for grant in [false, true] {
                    let mut restored = fresh(Region::NtscUs, unused, true);
                    restored.decode_frontend_state(&state).unwrap();
                    let mut expected = machine.clone();
                    assert_eq!(
                        restored.advance_synthetic_x32(id, grant),
                        expected.advance_synthetic_x32(id, grant)
                    );
                    assert_eq!(restored, expected);
                }
            }
            for _ in 0..3 {
                retire(&mut machine, id);
            }
            let registers = machine.synthetic_x32().unwrap().registers(id);
            assert_eq!(
                (registers.r[0], registers.r[2], registers.sr & 1),
                (u32::from(unused | 2), 0, 0)
            );
        }
        digest.update(machine.encode_state().unwrap());
    }
}
fn rejected_accesses() {
    let config = LoadConfig {
        region: Region::NtscUs,
        concurrent_sound: false,
    };
    for (input, bytes) in [(0x80, vector()), (1, vector()), (0, vec![0; 255])] {
        assert!(
            Emulator::new_synthetic_x32_control_boundary(
                image(true).0,
                config,
                model(true),
                bytes,
                input
            )
            .is_err()
        );
    }
    for words in [
        vec![0x33fc, 1, 0x00a1, 0x5100],
        vec![0x13fc, 0, 0x00a1, 0x5100],
        vec![0x1039, 0x00a1, 0x5101],
        vec![0x13fc, 4, 0x00a1, 0x5105],
    ] {
        let mut machine = Emulator::new_synthetic_x32_control_boundary(
            rom(&words),
            config,
            model(true),
            vector(),
            0,
        )
        .unwrap();
        let owner = machine.synthetic_x32().unwrap().clone();
        assert!(machine.step_instruction().is_err());
        assert_eq!(machine.synthetic_x32().unwrap(), &owner);
    }
    for (extra, target) in [(vec![], 0x100_u16), (vec![0x13fc, 3, 0x00a1, 0x5105], 0)] {
        let mut ram = vec![0x13fc, 1, 0x00a1, 0x5101];
        ram.extend(extra);
        let pc = 0xff0000 + ram.len() as u32 * 2;
        ram.extend([0x3039, if target == 0 { 0x0090 } else { 0 }, target]);
        let mut machine = Emulator::new_synthetic_x32_control_boundary(
            ram_image(&ram),
            config,
            model(true),
            vector(),
            0,
        )
        .unwrap();
        main_to(&mut machine, pc);
        let owner = machine.synthetic_x32().unwrap().clone();
        assert!(machine.step_instruction().is_err());
        assert_eq!(machine.synthetic_x32().unwrap(), &owner);
    }
    let (_, _, release) = image(true);
    for address in [0xfffffe92_u32, 0xfffffe91] {
        let mut code = control_boot(false, true);
        for (i, op) in [0xd103_u16, 0xd004, 0x2100].into_iter().enumerate() {
            code[0x100 + i * 2..0x102 + i * 2].copy_from_slice(&op.to_be_bytes());
        }
        code[0x110..0x114].copy_from_slice(&address.to_be_bytes());
        code[0x114..0x118]
            .copy_from_slice(&(if address & 1 == 0 { 0x11_u32 } else { 0x9f }).to_be_bytes());
        let owner =
            InstructionModel::new(code.clone(), code, vec![0; SDRAM_BYTES], [0; 16]).unwrap();
        let mut machine =
            Emulator::new_synthetic_x32_control_boundary(image(true).0, config, owner, vector(), 0)
                .unwrap();
        main_to(&mut machine, release);
        retire(&mut machine, Processor::Master);
        for _ in 0..2 {
            retire(&mut machine, Processor::Master);
        }
        let error = machine
            .advance_synthetic_x32(Processor::Master, true)
            .unwrap_err();
        assert!(
            matches!(error, ServiceError::Cpu(Fault::Bus { request, .. }) if request.address == address)
        );
        machine.encode_state().unwrap();
    }
}
fn ordinary() {
    let bytes = rom(&[
        0x33fc, 0x1234, 0x00ff, 0x0200, 0x13fc, 0x009f, 0x00c0, 0x0011, 0x4e71, 0x60fc,
    ]);
    let mut digest = Sha256::new();
    for region in [Region::NtscUs, Region::Pal, Region::NtscJapan] {
        let mut machine = Emulator::new(
            bytes.clone(),
            LoadConfig {
                region,
                concurrent_sound: false,
            },
        )
        .unwrap();
        for index in 0..120 {
            machine.step_instruction().unwrap();
            if index % 30 == 0 {
                machine.drain_audio_samples();
                digest.update(machine.encode_frontend_state().unwrap());
            }
        }
    }
    let receipt = digest
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join("");
    assert_eq!(
        receipt,
        "f92d7f0e37123d3ad2a0e4f306885a00d48731e0574f2e2e58a120cfb42e259e"
    );
    #[cfg(not(target_arch = "wasm32"))]
    println!("X32_430_BASELINE={receipt}");
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_test::console_log!("X32_430_BASELINE={receipt}");
}
pub(super) fn contract() {
    ordinary();
    rejected_accesses();
    let mut digest = Sha256::new();
    sample_inputs(&mut digest);
    for region in [Region::NtscUs, Region::Pal, Region::NtscJapan] {
        let (_, held, released) = image(false);
        assert_eq!(released, HOLD_PC);
        let mut machine = fresh(region, 0x24, false);
        let master = Processor::Master;
        let slave = Processor::Slave;
        held_rejections(&mut machine);
        future(&machine, &mut digest);
        main_to(&mut machine, held);
        held_rejections(&mut machine);
        future(&machine, &mut digest);
        main_to(&mut machine, released);
        assert_eq!(
            &machine.registers().d[..5],
            &[0x1234, 0x00880200, 0xabcd, 0x4d415253, 0x55]
        );
        future(&machine, &mut digest);
        assert_eq!(
            retire(&mut machine, master),
            Step::Reset(ResetKind::PowerOn)
        );
        assert_eq!(machine.synthetic_x32().unwrap().registers(master).pc, 0x100);
        for _ in 0..45 {
            if machine.synthetic_x32().unwrap().registers(master).pc == 0x02000400 {
                break;
            }
            retire(&mut machine, master);
        }
        assert_eq!(
            machine.synthetic_x32().unwrap().registers(master).pc,
            0x02000400
        );
        assert!(matches!(
            machine.advance_synthetic_x32(master, false).unwrap(),
            Step::Waiting { .. }
        ));
        future(&machine, &mut digest);
        let owner = machine.synthetic_x32().unwrap().clone();
        let mut busy = machine.clone();
        assert!(busy.step_instruction().is_err());
        assert_eq!(busy.synthetic_x32().unwrap(), &owner);
        assert_eq!(busy.peek(4), machine.peek(4));
        for _ in 0..5 {
            retire(&mut machine, master);
        }
        assert_eq!(retire(&mut machine, slave), Step::Reset(ResetKind::PowerOn));
        for _ in 0..45 {
            if machine.synthetic_x32().unwrap().registers(slave).pc == 0x02000500 {
                break;
            }
            retire(&mut machine, slave);
        }
        assert_eq!(
            machine.synthetic_x32().unwrap().registers(slave).pc,
            0x02000500
        );
        for _ in 0..4 {
            retire(&mut machine, slave);
        }
        assert_eq!(machine.peek(0xa15120), Some(0x56));
        assert_eq!(machine.peek(0xa15122), Some(0x56));
        future(&machine, &mut digest);
        machine.step_instruction().unwrap();
        held_rejections(&mut machine);
        future(&machine, &mut digest);
        assert_eq!(machine.peek(0x900010), Some(0xab));
        machine.reset();
        held_rejections(&mut machine);
        assert_eq!(machine.peek(4), Some(image(false).0[4]));
        future(&machine, &mut digest);
    }
    let receipt = digest
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join("");
    #[cfg(not(target_arch = "wasm32"))]
    println!("X32_434_CONTROL={receipt}");
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_test::console_log!("X32_434_CONTROL={receipt}");
    startup::contract();
}
