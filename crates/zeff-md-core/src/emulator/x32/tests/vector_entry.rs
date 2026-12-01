use super::*;
use zeff_m68k::timing::TimedOutcome;

const SEED: u32 = 0x00ee0600;
fn store(words: &mut Vec<u16>, address: u32, value: u16) {
    words.extend([0x33fc, value, (address >> 16) as u16, address as u16]);
}
fn image(parallel: bool) -> (Vec<u8>, u32, u32) {
    let mut ram = vec![0x13fc, 1, 0xa1, 0x5101, 0x13fc, 3, 0xa1, 0x5101];
    if parallel {
        store(&mut ram, 0xa15106, 1);
    }
    store(&mut ram, 0x70, 0xff);
    let partial = 0xff0000 + ram.len() as u32 * 2;
    store(&mut ram, 0x72, 0x400);
    ram.extend([0x46fc, 0x2000]);
    let ready = 0xff0000 + ram.len() as u32 * 2;
    ram.extend([0x4e71, 0x60fc]);
    let mut main = Vec::new();
    for (i, w) in ram.into_iter().enumerate() {
        store(&mut main, 0xff0000 + i as u32 * 2, w);
    }
    for (i, w) in [0x702a, 0x4e73, 0x4e71].into_iter().enumerate() {
        store(&mut main, 0xff0400 + i as u32 * 2, w);
    }
    main.extend([0x4ef9, 0xff, 0]);
    let mut bytes = rom(&main);
    bytes[0x70..0x74].copy_from_slice(&0xdeadbeef_u32.to_be_bytes());
    if parallel {
        bytes.resize(0x300000, 0x21);
        bytes[0x100..0x110].copy_from_slice(b"SEGA 32X        ");
        bytes[0x1b0..0x1bc].copy_from_slice(b"RA\xf8\x20\x00\x20\x00\x01\x00\x20\x03\xff");
    }
    (bytes, partial, ready)
}
fn fresh(parallel: bool, vector: bool) -> Emulator {
    let mut config = hint::config(parallel, SEED);
    if vector {
        config.vector.policy =
            crate::x32::HintVectorPolicy::FunctionalRetainedSupervisorVectorReads;
    }
    Emulator::new_synthetic_x32_hint_post_ready(
        image(parallel).0,
        LoadConfig {
            region: Region::NtscUs,
            concurrent_sound: true,
        },
        model(),
        vec![0x93; 256],
        config,
    )
    .unwrap()
}
fn to_pc(m: &mut Emulator, target: u32) {
    for _ in 0..160 {
        if m.registers().pc == target {
            return;
        }
        m.step_instruction().unwrap();
    }
    panic!("vector guest boundary");
}
fn future(m: &Emulator, parallel: bool, digest: &mut Sha256) {
    let bytes = m.encode_frontend_state().unwrap();
    let mut copy = fresh(parallel, true);
    copy.decode_frontend_state(&bytes).unwrap();
    let mut expected = m.clone();
    assert_eq!(copy, expected);
    for _ in 0..4 {
        assert_eq!(copy.step_instruction(), expected.step_instruction());
        assert_eq!(copy, expected);
        assert_eq!(copy.drain_audio_samples(), expected.drain_audio_samples());
        digest.update(copy.encode_frontend_state().unwrap());
    }
}
fn reject(m: &Emulator, access: BusAccess, value: Option<u16>) {
    let mut copy = m.clone();
    let start = copy.bus.cpu_clock;
    let mut bus = crate::hardware::bus::scheduled::ScheduledBus::new(
        &mut copy.bus,
        &mut copy.sound_cpu,
        &mut copy.sound_schedule,
    );
    let failed = if let Some(value) = value {
        bus.write_cycle(access, value, start).result.is_err()
    } else {
        bus.read_cycle(access, start).result.is_err()
    };
    assert!(failed);
    assert_eq!(&copy, m);
}
pub(super) fn contract() {
    let mut digest = Sha256::new();
    crate::x32::shared_control_contract(&mut digest);
    for parallel in [false, true] {
        let mut m = fresh(parallel, true);
        let (_, partial, ready) = image(parallel);
        to_pc(&mut m, partial);
        assert_eq!(
            m.synthetic_x32().unwrap().hint_vector_value(),
            Some(0x00ff0600)
        );
        future(&m, parallel, &mut digest);
        to_pc(&mut m, ready);
        assert_eq!(
            m.synthetic_x32().unwrap().hint_vector_value(),
            Some(0x00ff0400)
        );
        for kind in [
            AccessKind::Opcode,
            AccessKind::Extension,
            AccessKind::Prefetch,
            AccessKind::Stack,
            AccessKind::ResetVector,
            AccessKind::Discard,
            AccessKind::InterruptAcknowledge,
        ] {
            let mut a = access(0x70, ByteLanes::Both);
            a.kind = kind;
            reject(&m, a, None);
        }
        for address in [0x70, 0x72] {
            let mut a = access(address, ByteLanes::Both);
            a.kind = AccessKind::Vector;
            reject(&m, a, Some(0));
            for fc in [
                FunctionCode::UserData,
                FunctionCode::UserProgram,
                FunctionCode::SupervisorProgram,
                FunctionCode::CpuSpace,
            ] {
                a.function_code = fc;
                reject(&m, a, None);
            }
            a.function_code = FunctionCode::SupervisorData;
            for lanes in [ByteLanes::Upper, ByteLanes::Lower] {
                a.lanes = lanes;
                reject(&m, a, None);
            }
            a.lanes = ByteLanes::Both;
            a.logical_address += 2;
            reject(&m, a, None);
        }
        let state = m.encode_frontend_state().unwrap();
        let mut old = fresh(parallel, false);
        let before = old.clone();
        assert!(old.decode_frontend_state(&state).is_err());
        assert_eq!(old, before);
        let oldstate = old.encode_frontend_state().unwrap();
        let before = m.clone();
        assert!(m.decode_frontend_state(&oldstate).is_err());
        assert_eq!(m, before);
        assert!(m.set_interrupt_level(4));
        future(&m, parallel, &mut digest);
        let mut entered = None;
        for _ in 0..4 {
            let pc = m.registers().pc;
            let sp = m.registers().ssp;
            match m.step_instruction().unwrap().cpu {
                TimedOutcome::Interrupt {
                    level: 4,
                    vector: 28,
                    clocks: 44,
                } => {
                    entered = Some((pc, sp));
                    break;
                }
                TimedOutcome::Instruction(_) => future(&m, parallel, &mut digest),
                other => panic!("unexpected vector entry {other:?}"),
            }
        }
        let (saved_pc, sp) = entered.expect("IRQ sampling reached entry");
        assert_eq!(m.registers().pc, 0xff0400);
        assert_eq!(m.registers().ssp, sp - 6);
        assert_eq!(m.queued_words(), Some([0x702a, 0x4e73]));
        assert_eq!(
            &m.bus.ram[(sp as usize - 6) & 65535..(sp as usize) & 65535],
            &[
                0x20,
                0,
                (saved_pc >> 24) as u8,
                (saved_pc >> 16) as u8,
                (saved_pc >> 8) as u8,
                saved_pc as u8
            ]
        );
        assert!(m.set_interrupt_level(0));
        future(&m, parallel, &mut digest);
        m.step_instruction().unwrap();
        assert_eq!(m.registers().d[0], 42);
        future(&m, parallel, &mut digest);
        m.step_instruction().unwrap();
        assert_eq!(m.registers().pc, saved_pc);
        assert_eq!(m.registers().ssp, sp);
        future(&m, parallel, &mut digest);
    }
    let receipt = digest
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    #[cfg(not(target_arch = "wasm32"))]
    println!("X32_444_CONTROL={receipt}");
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_test::console_log!("X32_444_CONTROL={receipt}");
}
