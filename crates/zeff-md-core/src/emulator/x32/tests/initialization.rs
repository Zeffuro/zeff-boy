use super::*;
use zeff_sh2::{ResetKind, Step};

const MODE_PC: u32 = 0x132;
fn boot(slave: bool) -> Vec<u8> {
    let mut bytes = vec![0; 0x300];
    for (offset, value) in [
        (0, 0x100_u32),
        (4, 0x2603fff0),
        (8, 0x100),
        (12, 0x2603ffe0),
        (0x180, 0x200),
        (0x184, 0xffffffe0),
        (0x188, 0xffff8446),
        (0x18c, 0xfffffe92),
        (0x190, if slave { 0x02000500 } else { 0x02000400 }),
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
    literal(&mut code, 1, 0x18c);
    code.extend([0xe011, 0x2100]);
    literal(&mut code, 0, 0x190);
    code.extend([0x402b, 0x0009]);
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
fn image() -> Vec<u8> {
    let mut bytes = rom(&[0x3039, 0xa1, 0x5120, 0x3239, 0xa1, 0x5122, 0x4e71, 0x60fc]);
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
    bytes
}
fn model() -> InstructionModel {
    InstructionModel::new(boot(false), boot(true), vec![0x93; SDRAM_BYTES], [0; 16]).unwrap()
}
fn fresh(region: Region) -> Emulator {
    Emulator::new_synthetic_x32_initialization(
        image(),
        LoadConfig {
            region,
            concurrent_sound: false,
        },
        model(),
    )
    .unwrap()
}
fn retire(machine: &mut Emulator, id: Processor) -> Step {
    for _ in 0..20 {
        let step = machine.advance_synthetic_x32(id, true).unwrap();
        if !matches!(step, Step::Waiting { .. }) {
            return step;
        }
    }
    panic!("bounded initialization instruction");
}
fn future(machine: &Emulator, digest: &mut Sha256) {
    let bytes = machine.encode_frontend_state().unwrap();
    let mut copy = fresh(machine.region());
    copy.decode_frontend_state(&bytes).unwrap();
    let mut expected = machine.clone();
    for i in 0..16 {
        let ticks = if i % 3 == 0 { 4 } else { 0 };
        copy.advance_synthetic_x32_clocks(ticks).unwrap();
        expected.advance_synthetic_x32_clocks(ticks).unwrap();
        let id = if i & 1 == 0 {
            Processor::Master
        } else {
            Processor::Slave
        };
        assert_eq!(
            copy.advance_synthetic_x32(id, i % 3 != 1),
            expected.advance_synthetic_x32(id, i % 3 != 1)
        );
        assert_eq!(copy.step_instruction(), expected.step_instruction());
        assert_eq!(copy, expected);
        assert_eq!(copy.drain_audio_samples(), expected.drain_audio_samples());
        digest.update(copy.encode_frontend_state().unwrap());
    }
    digest.update(bytes);
}
fn rejections(machine: &mut Emulator) {
    let bytes = machine.encode_state().unwrap();
    let before = machine.clone();
    for end in [bytes.len() - 1, bytes.len() - 26, bytes.len() - 34] {
        assert!(machine.decode_state(&bytes[..end]).is_err());
        assert_eq!(*machine, before);
    }
    let mut bad = bytes.clone();
    let phase = bad.len() - 2;
    bad[phase] = 4;
    assert!(machine.decode_state(&bad).is_err());
    assert_eq!(*machine, before);
    let mut old = Emulator::new_synthetic_x32_cached(
        image(),
        LoadConfig {
            region: machine.region(),
            concurrent_sound: false,
        },
        model(),
    )
    .unwrap();
    let old_before = old.clone();
    assert!(old.decode_state(&bytes).is_err());
    assert_eq!(old, old_before);
    assert!(machine.decode_state(&old.encode_state().unwrap()).is_err());
    assert_eq!(*machine, before);
    assert_eq!(
        machine
            .bus
            .x32
            .as_mut()
            .unwrap()
            .reset(Processor::Master, ResetKind::Manual),
        Err(crate::x32::ResetError::InitializationControllerUnavailable)
    );
    assert_eq!(*machine, before);
}
pub(super) fn contract() {
    let mut digest = Sha256::new();
    for region in [Region::NtscUs, Region::Pal, Region::NtscJapan] {
        let mut machine = fresh(region);
        let master = Processor::Master;
        let slave = Processor::Slave;
        future(&machine, &mut digest);
        assert!(matches!(retire(&mut machine, master), Step::Reset(_)));
        for _ in 0..40 {
            if machine.synthetic_x32().unwrap().registers(master).pc == MODE_PC {
                break;
            }
            retire(&mut machine, master);
        }
        assert_eq!(
            machine.synthetic_x32().unwrap().registers(master).pc,
            MODE_PC
        );
        let Step::Waiting { request, .. } = machine.advance_synthetic_x32(master, true).unwrap()
        else {
            panic!("held MODE command");
        };
        assert_eq!(request.address, 0xffff8446);
        rejections(&mut machine);
        future(&machine, &mut digest);
        machine.advance_synthetic_x32_clocks(356).unwrap();
        future(&machine, &mut digest);
        assert!(matches!(
            machine.advance_synthetic_x32(master, true).unwrap(),
            Step::Waiting { .. }
        ));
        future(&machine, &mut digest);
        assert!(matches!(
            machine.advance_synthetic_x32(master, true).unwrap(),
            Step::Instruction { .. }
        ));
        for _ in 0..6 {
            retire(&mut machine, master);
        }
        assert_eq!(
            machine.synthetic_x32().unwrap().registers(master).pc,
            0x02000400
        );
        for _ in 0..5 {
            retire(&mut machine, master);
        }
        assert_eq!(machine.peek(0xa15120), Some(0x56));
        assert_eq!(machine.peek(0xa15121), Some(0x78));
        assert!(matches!(retire(&mut machine, slave), Step::Reset(_)));
        for _ in 0..40 {
            if machine.synthetic_x32().unwrap().registers(slave).pc == 0x02000500 {
                break;
            }
            retire(&mut machine, slave);
        }
        assert_eq!(
            machine.synthetic_x32().unwrap().registers(slave).pc,
            0x02000500
        );
        machine.advance_synthetic_x32_clocks(356).unwrap();
        assert!(matches!(
            machine.advance_synthetic_x32(slave, true).unwrap(),
            Step::Waiting { .. }
        ));
        future(&machine, &mut digest);
        assert!(matches!(
            machine.advance_synthetic_x32(slave, true).unwrap(),
            Step::Waiting { .. }
        ));
        machine.advance_synthetic_x32_clocks(356).unwrap();
        future(&machine, &mut digest);
        assert!(matches!(
            machine.advance_synthetic_x32(slave, true).unwrap(),
            Step::Waiting { .. }
        ));
        for _ in 0..6 {
            assert!(matches!(
                machine.advance_synthetic_x32(slave, true).unwrap(),
                Step::Waiting { .. }
            ));
        }
        assert!(matches!(
            machine.advance_synthetic_x32(slave, true).unwrap(),
            Step::Instruction { .. }
        ));
        for _ in 0..3 {
            retire(&mut machine, slave);
        }
        for _ in 0..2 {
            machine.step_instruction().unwrap();
        }
        assert_eq!(&machine.registers().d[..2], &[0x5678, 0x5678]);
        future(&machine, &mut digest);
        machine.reset();
        rejections(&mut machine);
        future(&machine, &mut digest);
    }
    let receipt = digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<Vec<_>>()
        .join("");
    #[cfg(not(target_arch = "wasm32"))]
    println!("X32_433_INITIALIZATION={receipt}");
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_test::console_log!("X32_433_INITIALIZATION={receipt}");
}
