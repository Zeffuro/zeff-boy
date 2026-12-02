use super::*;
use zeff_sh2::{Fault, Step};

fn cache_boot(slave: bool) -> Vec<u8> {
    let mut bytes = vec![0; 0x200];
    for (offset, value) in [
        (0, 0x100_u32),
        (4, 0x2603fff0),
        (8, 0x100),
        (12, 0x2603ffe0),
        (0x120, 0xfffffe92),
        (0x124, if slave { 0x02000500 } else { 0x02000400 }),
    ] {
        bytes[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
    }
    for (i, opcode) in [0xd107_u16, 0xe011, 0x2100, 0xd007, 0x402b, 0x0009]
        .into_iter()
        .enumerate()
    {
        bytes[0x100 + i * 2..0x102 + i * 2].copy_from_slice(&opcode.to_be_bytes());
    }
    bytes
}

fn image() -> Vec<u8> {
    let main = [
        0x3039, 0xa1, 0x5120, 0x3239, 0xa1, 0x5122, 0x3439, 0xa1, 0x5124, 0x3639, 0xa1, 0x5126,
        0x3839, 0xa1, 0x5128, 0x4e71, 0x60fc,
    ];
    let mut bytes = rom(&main);
    for (offset, code) in [
        (
            0x400,
            &[
                0xd10f_u16, 0x6012, 0xd20f, 0x2201, 0x6012, 0x7202, 0x2201, 0xd30e, 0x6032, 0x7202,
                0x2201, 0xd10d, 0xe000, 0x2100, 0xe011, 0x2100, 0xd207, 0x6022, 0xd307, 0x7306,
                0x2301, 0xaffe, 0x0009,
            ][..],
        ),
        (
            0x500,
            &[0xd10f_u16, 0xd010, 0x2102, 0xd210, 0x2201, 0xaffe, 0x0009][..],
        ),
    ] {
        for (i, opcode) in code.iter().enumerate() {
            bytes[offset + i * 2..offset + 2 + i * 2].copy_from_slice(&opcode.to_be_bytes());
        }
    }
    for (offset, value) in [
        (0x440, 0x06000000_u32),
        (0x444, 0x20004020),
        (0x448, 0x26000000),
        (0x44c, 0xfffffe92),
        (0x540, 0x26000000),
        (0x544, 0xdeadbeef),
        (0x548, 0x20004028),
    ] {
        bytes[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
    }
    bytes
}

fn model() -> InstructionModel {
    let mut ram = vec![0xe7; SDRAM_BYTES];
    for (i, byte) in ram[..16].iter_mut().enumerate() {
        *byte = 0x10 + i as u8;
    }
    InstructionModel::new(cache_boot(false), cache_boot(true), ram, [0; 16]).unwrap()
}

fn fresh(region: Region) -> Emulator {
    Emulator::new_synthetic_x32_cached(
        image(),
        LoadConfig {
            region,
            concurrent_sound: false,
        },
        model(),
    )
    .unwrap()
}

fn retire_cached(machine: &mut Emulator, id: Processor) -> Step {
    for _ in 0..16 {
        let step = machine.advance_synthetic_x32(id, true).unwrap();
        if !matches!(step, Step::Waiting { .. }) {
            return step;
        }
    }
    panic!("bounded cached instruction");
}

fn future(machine: &Emulator, digest: &mut Sha256) {
    let bytes = machine.encode_frontend_state().unwrap();
    let mut copy = fresh(machine.region());
    copy.decode_frontend_state(&bytes).unwrap();
    let mut expected = machine.clone();
    for i in 0..12 {
        assert_eq!(copy.step_instruction(), expected.step_instruction());
        let id = if i & 1 == 0 {
            Processor::Master
        } else {
            Processor::Slave
        };
        assert_eq!(
            copy.advance_synthetic_x32(id, i % 3 != 0),
            expected.advance_synthetic_x32(id, i % 3 != 0)
        );
        assert_eq!(copy, expected);
        assert_eq!(copy.drain_audio_samples(), expected.drain_audio_samples());
        digest.update(copy.encode_frontend_state().unwrap());
    }
    digest.update(bytes);
}

fn rejections(machine: &mut Emulator) {
    let state = machine.encode_state().unwrap();
    let before = machine.clone();
    for end in [state.len() - 1, state.len() - 8, state.len() - 0x40000] {
        assert!(machine.decode_state(&state[..end]).is_err());
        assert_eq!(*machine, before);
    }
    let config = LoadConfig {
        region: machine.region(),
        concurrent_sound: false,
    };
    let mut old = Emulator::new_synthetic_x32_cartridge(image(), config, model()).unwrap();
    let old_before = old.clone();
    assert!(old.decode_state(&state).is_err());
    assert_eq!(old, old_before);
    let old_state = old.encode_state().unwrap();
    assert!(machine.decode_state(&old_state).is_err());
    assert_eq!(*machine, before);
    assert_eq!(
        machine
            .bus
            .x32
            .as_mut()
            .unwrap()
            .reset(Processor::Master, zeff_sh2::ResetKind::Manual),
        Err(crate::x32::ResetError::Cpu(Fault::ResetBusy))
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
        assert!(matches!(
            retire_cached(&mut machine, master),
            Step::Reset(_)
        ));
        for _ in 0..3 {
            retire_cached(&mut machine, master);
        }
        assert_eq!(machine.synthetic_x32().unwrap().registers(master).pc, 0x106);
        assert!(matches!(
            machine.advance_synthetic_x32(master, false).unwrap(),
            Step::Waiting { .. }
        ));
        rejections(&mut machine);
        future(&machine, &mut digest);
        for _ in 0..3 {
            assert!(matches!(
                machine.advance_synthetic_x32(master, true).unwrap(),
                Step::Waiting { .. }
            ));
            future(&machine, &mut digest);
        }
        retire_cached(&mut machine, master);
        assert!(matches!(
            machine.advance_synthetic_x32(master, false).unwrap(),
            Step::Instruction { .. }
        ));
        assert!(matches!(
            machine.advance_synthetic_x32(master, false).unwrap(),
            Step::Instruction { .. }
        ));
        assert_eq!(
            machine.synthetic_x32().unwrap().registers(master).pc,
            0x02000400
        );
        for _ in 0..4 {
            retire_cached(&mut machine, master);
        }
        assert_eq!(machine.peek(0xa15120), Some(0x12));
        assert_eq!(machine.peek(0xa15121), Some(0x13));
        future(&machine, &mut digest);
        retire_cached(&mut machine, slave);
        for _ in 0..6 {
            retire_cached(&mut machine, slave);
        }
        for _ in 0..5 {
            retire_cached(&mut machine, slave);
        }
        assert_eq!(machine.peek(0xa15128), Some(0xbe));
        assert_eq!(machine.peek(0xa15129), Some(0xef));
        for _ in 0..17 {
            retire_cached(&mut machine, master);
        }
        for _ in 0..5 {
            machine.step_instruction().unwrap();
        }
        assert_eq!(
            &machine.registers().d[..5],
            &[0x1213, 0x1213, 0xbeef, 0xbeef, 0xbeef]
        );
        future(&machine, &mut digest);
        machine.reset();
        future(&machine, &mut digest);
    }
    let receipt = digest
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join("");
    #[cfg(not(target_arch = "wasm32"))]
    println!("X32_432_CACHE={receipt}");
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_test::console_log!("X32_432_CACHE={receipt}");
}
