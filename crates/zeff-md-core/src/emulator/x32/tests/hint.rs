use super::*;
use crate::hardware::bus::scheduled::ScheduledBus;
use zeff_emu_common::time::Reset;

mod boot_write;

const SEED: u32 = 0x11223344;

pub(super) fn config(parallel: bool, initial: u32) -> crate::x32::HintBootConfig {
    crate::x32::HintBootConfig {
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
        save: parallel.then_some(crate::x32::ParallelSaveConfig {
            unused_dreq: 0,
            time_readback: 0,
        }),
        vector: crate::x32::HintVectorConfig {
            policy: crate::x32::HintVectorPolicy::FunctionalRetainedDataWords,
            initial,
        },
    }
}
fn g_rom() -> Vec<u8> {
    (0..256).map(|index| (index * 13 + 7) as u8).collect()
}
fn store(words: &mut Vec<u16>, address: u32, value: u16) {
    words.extend([0x33fc, value, (address >> 16) as u16, address as u16]);
}
fn image(parallel: bool) -> (Vec<u8>, [u32; 4]) {
    let mut words = vec![
        0x2e39, 0, 0x70, 0x13fc, 1, 0xa1, 0x5101, 0x13fc, 3, 0xa1, 0x5101,
    ];
    if parallel {
        store(&mut words, 0xa15106, 1);
    }
    words.extend([0x23fc, 0xa512, 0x3456, 0, 0x70, 0x2039, 0, 0x70]);
    store(&mut words, 0x70, 0xabcd);
    let partial = 0xff0000 + words.len() as u32 * 2;
    store(&mut words, 0x72, 0x9876);
    words.extend([0x2239, 0, 0x70]);
    store(&mut words, 0x72, 0x1357);
    let reverse = 0xff0000 + words.len() as u32 * 2;
    store(&mut words, 0x70, 0x2468);
    words.extend([
        0x2439, 0, 0x70, 0x3639, 0, 0x6e, 0x3839, 0, 0x74, 0x3a39, 0, 0x78,
    ]);
    words.extend([0x13fc, 1, 0xa1, 0x5101]);
    let held = 0xff0000 + words.len() as u32 * 2;
    words.extend([
        0x2c39, 0, 0x70, 0x13fc, 3, 0xa1, 0x5101, 0x3e39, 0x100, 0x70,
    ]);
    let done = 0xff0000 + words.len() as u32 * 2;
    words.extend([0x4e71, 0x60fc]);
    let mut main = Vec::new();
    for (index, word) in words.into_iter().enumerate() {
        store(&mut main, 0xff0000 + index as u32 * 2, word);
    }
    main.extend([0x4ef9, 0xff, 0]);
    let mut bytes = rom(&main);
    bytes[0x70..0x74].copy_from_slice(&0xdeadbeef_u32.to_be_bytes());
    if parallel {
        bytes.resize(0x300000, 0x21);
        bytes[0x100..0x110].copy_from_slice(b"SEGA 32X        ");
        bytes[0x1b0..0x1bc].copy_from_slice(b"RA\xf8\x20\x00\x20\x00\x01\x00\x20\x03\xff");
    }
    (bytes, [partial, reverse, held, done])
}
fn from_rom(bytes: Vec<u8>, parallel: bool, initial: u32) -> Emulator {
    Emulator::new_synthetic_x32_hint_post_ready(
        bytes,
        LoadConfig {
            region: Region::NtscUs,
            concurrent_sound: true,
        },
        model(),
        g_rom(),
        config(parallel, initial),
    )
    .unwrap()
}
fn fresh(parallel: bool, initial: u32) -> Emulator {
    from_rom(image(parallel).0, parallel, initial)
}
fn value(machine: &Emulator) -> u32 {
    machine
        .synthetic_x32()
        .unwrap()
        .hint_vector_value()
        .unwrap()
}
fn to_pc(machine: &mut Emulator, target: u32) {
    for _ in 0..300 {
        if machine.registers().pc == target {
            return;
        }
        machine.step_instruction().unwrap();
    }
    panic!("bounded vector guest");
}
fn future(machine: &Emulator, parallel: bool, digest: &mut Sha256) {
    let state = machine.encode_frontend_state().unwrap();
    let mut copy = fresh(parallel, SEED);
    copy.decode_frontend_state(&state).unwrap();
    let mut expected = machine.clone();
    assert_eq!(copy, expected);
    for _ in 0..5 {
        assert_eq!(
            copy.step_instruction().unwrap(),
            expected.step_instruction().unwrap()
        );
        if expected.synthetic_x32().unwrap().processors_released() {
            copy.advance_synthetic_x32_clocks(2).unwrap();
            expected.advance_synthetic_x32_clocks(2).unwrap();
        }
        assert_eq!(copy, expected);
        assert_eq!(copy.drain_audio_samples(), expected.drain_audio_samples());
        digest.update(copy.encode_frontend_state().unwrap());
    }
}
fn reject(machine: &mut Emulator, access: BusAccess, write: Option<u16>) {
    let before = machine.clone();
    let start = machine.bus.cpu_clock;
    let mut bus = ScheduledBus::new(
        &mut machine.bus,
        &mut machine.sound_cpu,
        &mut machine.sound_schedule,
    );
    let failed = if let Some(word) = write {
        bus.write_cycle(access, word, start).result.is_err()
    } else {
        bus.read_cycle(access, start).result.is_err()
    };
    assert!(failed);
    assert_eq!(*machine, before);
}
fn invalid_accesses(machine: &mut Emulator) {
    for address in [0x70, 0x72] {
        for lanes in [ByteLanes::Upper, ByteLanes::Lower] {
            for write in [None, Some(0xffff)] {
                reject(machine, access(address, lanes), write);
            }
        }
        for kind in [
            AccessKind::Vector,
            AccessKind::Prefetch,
            AccessKind::Opcode,
            AccessKind::Extension,
            AccessKind::ResetVector,
            AccessKind::Stack,
            AccessKind::Discard,
            AccessKind::InterruptAcknowledge,
        ] {
            let mut request = access(address, ByteLanes::Both);
            request.kind = kind;
            for write in [None, Some(0xffff)] {
                reject(machine, request, write);
            }
        }
        for function_code in [
            FunctionCode::UserProgram,
            FunctionCode::SupervisorProgram,
            FunctionCode::CpuSpace,
        ] {
            let mut request = access(address, ByteLanes::Both);
            request.function_code = function_code;
            reject(machine, request, None);
        }
        let mut malformed = access(address, ByteLanes::Both);
        malformed.logical_address += 2;
        reject(machine, malformed, Some(0xffff));
        assert_eq!(machine.peek(address), None);
        assert_eq!(machine.peek(address + 1), None);
    }
    for address in [0x1070, 0x2070, 0x3070] {
        reject(machine, access(address, ByteLanes::Both), Some(0xffff));
    }
}
fn dma_guard() {
    let mut words = Vec::new();
    for word in [
        0x8114, 0x8f02, 0x9301, 0x9400, 0x9500, 0x9600, 0x9700, 0x4000,
    ] {
        store(&mut words, 0xc00004, word);
    }
    words.extend([0x4e71, 0x60fc]);
    let mut machine = from_rom(rom(&words), false, SEED);
    to_pc(&mut machine, 0x240);
    assert!(machine.bus.cartridge.save.is_none());
    reject(&mut machine, access(0xc00004, ByteLanes::Both), Some(0x80));
    let mut forged = machine.clone();
    forged.bus.vdp.write_control(0x80, Region::NtscUs).unwrap();
    assert!(forged.encode_frontend_state().is_err());
    let source = crate::hardware::vdp::VdpDmaSource::from_cartridge(
        &machine.bus.cartridge,
        &machine.bus.ram,
    )
    .with_x32_cart(machine.synthetic_x32());
    assert!(
        forged
            .bus
            .vdp
            .external_dma_release(Region::NtscUs, source)
            .is_err()
    );
}

fn rom_dma_rv_image(source: u16) -> (Vec<u8>, u32, u32) {
    let mut ram = vec![0x13fc, 1, 0xa1, 0x5101, 0x13fc, 3, 0xa1, 0x5101];
    ram.extend([0x08f9, 0, 0xa1, 0x5107]);
    let [high, low] = (source / 2).to_be_bytes();
    for word in [
        0x8114,
        0x8f02,
        0x9308,
        0x9400,
        0x9500 | u16::from(low),
        0x9600 | u16::from(high),
        0x9700,
        0x4000,
    ] {
        store(&mut ram, 0xc00004, word);
    }
    let active = 0xff0000 + ram.len() as u32 * 2;
    ram.extend([0x08b9, 0, 0xa1, 0x5107]);
    let end = 0xff0000 + ram.len() as u32 * 2;
    ram.extend([0x4e71, 0x60fc]);
    let mut main = Vec::new();
    for (index, word) in ram.into_iter().enumerate() {
        store(&mut main, 0xff0000 + index as u32 * 2, word);
    }
    main.extend([0x4ef9, 0xff, 0]);
    (rom(&main), active, end)
}

fn low_rom_open_bus() {
    use crate::hardware::bus::Prefetch;

    let (mut image, active, _) = rom_dma_rv_image(0x400);
    image[0x400..0x402].copy_from_slice(&[0xa4, 0xc7]);
    let mut machine = from_rom(image, false, SEED);
    to_pc(&mut machine, 0xff0010);
    let mut disconnected = machine.clone();
    disconnected.bus.prefetch = Prefetch::Empty;
    reject(&mut disconnected, access(0x400, ByteLanes::Both), None);
    disconnected.bus.prefetch = Prefetch::Full(0x1234);
    for address in [0x1070, 0x2070, 0x3070] {
        reject(&mut disconnected, access(address, ByteLanes::Both), None);
    }
    let mut fetch = access(0x400, ByteLanes::Both);
    fetch.kind = AccessKind::Prefetch;
    reject(&mut disconnected, fetch, None);
    reject(
        &mut disconnected,
        access(0x400, ByteLanes::Both),
        Some(0xabcd),
    );
    assert_eq!(disconnected.peek(0x400), None);
    for (lanes, expected) in [
        (ByteLanes::Both, 0x1234),
        (ByteLanes::Upper, 0x1200),
        (ByteLanes::Lower, 0x0034),
    ] {
        let request = access(0x400, lanes);
        let start = disconnected.bus.cpu_clock;
        let mut bus = ScheduledBus::new(
            &mut disconnected.bus,
            &mut disconnected.sound_cpu,
            &mut disconnected.sound_schedule,
        );
        assert_eq!(bus.read_cycle(request, start).result.unwrap(), expected);
        assert_eq!(disconnected.bus.prefetch, Prefetch::Full(0x1234));
    }
    to_pc(&mut machine, active);
    assert_eq!(machine.peek(0xa15107), Some(1));
    assert_eq!(machine.peek(0x400), Some(0xa4));
    assert_eq!(machine.peek(0x401), Some(0xc7));
}

fn rom_dma_rv() {
    let payload: [u8; 16] = std::array::from_fn(|i| (3 * i + 1) as u8);
    let (mut image, active, end) = rom_dma_rv_image(0x400);
    image[0x400..0x410].copy_from_slice(&payload);

    let mut original = from_rom(image.clone(), false, SEED);
    to_pc(&mut original, active);
    assert_eq!(original.peek(0xa15107), Some(1));
    let source = crate::hardware::vdp::VdpDmaSource::from_cartridge(
        &original.bus.cartridge,
        &original.bus.ram,
    )
    .with_x32_cart(original.bus.x32.as_deref());
    original
        .bus
        .vdp
        .write_control_from(0x0080, Region::NtscUs, source)
        .unwrap();
    assert!(
        original
            .bus
            .vdp
            .external_dma_release(Region::NtscUs, source)
            .unwrap()
            .is_some()
    );
    let mut restored = from_rom(image, false, SEED);
    restored
        .decode_frontend_state(&original.encode_frontend_state().unwrap())
        .unwrap();
    assert_eq!(restored, original);

    let mut missing_rv = original.encode_state().unwrap();
    let tail = missing_rv
        .windows(8)
        .rposition(|bytes| bytes == b"ZMDX32C1")
        .unwrap()
        + 8;
    let rv = missing_rv[tail..]
        .windows(8)
        .position(|bytes| bytes == b"X32RV001")
        .unwrap()
        + tail;
    missing_rv.drain(rv..rv + 8);
    let len = (missing_rv.len() - tail - 4) as u32;
    missing_rv[tail..tail + 4].copy_from_slice(&len.to_le_bytes());
    let error = restored.decode_state(&missing_rv).unwrap_err();
    assert!(error.to_string().contains("unowned 32X cartridge DMA"));
    assert_eq!(restored, original);

    for machine in [&mut original, &mut restored] {
        to_pc(machine, end);
        assert_eq!(machine.peek(0xa15107), Some(0));
        assert_eq!(&machine.bus.vdp.memory().vram()[..payload.len()], &payload);
    }
    assert_eq!(restored, original);

    let (mut image, active, _) = rom_dma_rv_image(0x106e);
    image.resize(0x2000, 0);
    let mut crossing = from_rom(image, false, SEED);
    to_pc(&mut crossing, active);
    assert_eq!(crossing.peek(0xa15107), Some(1));
    reject(
        &mut crossing,
        access(0xc00004, ByteLanes::Both),
        Some(0x0080),
    );
}

pub(super) fn contract() {
    dma_guard();
    low_rom_open_bus();
    rom_dma_rv();
    let mut digest = Sha256::new();
    for parallel in [false, true] {
        let mut machine = fresh(parallel, SEED);
        assert_eq!(value(&machine), SEED);
        assert_eq!(machine.peek(0x70), Some(0xde));
        let initial = machine.encode_state().unwrap();
        let mut bad_initial = initial.clone();
        let tag = bad_initial
            .windows(8)
            .rposition(|bytes| bytes == b"X32HNT01")
            .unwrap();
        bad_initial[tag + 8] ^= 1;
        let before = machine.clone();
        assert!(machine.decode_state(&bad_initial).is_err());
        assert_eq!(machine, before);
        let [partial, reverse, held, done] = image(parallel).1;
        to_pc(&mut machine, 0xff0000);
        machine.step_instruction().unwrap();
        assert_eq!(machine.registers().d[7], 0xdeadbeef);
        to_pc(&mut machine, partial);
        assert_eq!(machine.registers().d[0], 0xa5123456);
        assert_eq!(value(&machine), 0xabcd3456);
        future(&machine, parallel, &mut digest);
        to_pc(&mut machine, reverse);
        assert_eq!(machine.registers().d[1], 0xabcd9876);
        assert_eq!(value(&machine), 0xabcd1357);
        future(&machine, parallel, &mut digest);
        to_pc(&mut machine, held);
        assert!(!machine.synthetic_x32().unwrap().processors_released());
        assert_eq!(value(&machine), 0x24681357);
        future(&machine, parallel, &mut digest);
        to_pc(&mut machine, done);
        let registers = machine.registers();
        assert_eq!(registers.d[2], 0x24681357);
        assert_eq!(registers.d[6], 0x24681357);
        assert_eq!(registers.d[7] & 65535, 0x2468);
        let g = g_rom();
        for (register, address) in [(3, 0x6e), (4, 0x74), (5, 0x78)] {
            assert_eq!(
                registers.d[register] & 65535,
                u32::from(u16::from_be_bytes([g[address], g[address + 1]]))
            );
        }
        invalid_accesses(&mut machine);
        let mut crossing = machine.clone();
        for (address, word, accepted) in [(0x72, 0xbeef, true), (0x74, 0x9876, true)] {
            let begin = crossing.bus.cpu_clock;
            let result = ScheduledBus::new(
                &mut crossing.bus,
                &mut crossing.sound_cpu,
                &mut crossing.sound_schedule,
            )
            .write_cycle(access(address, ByteLanes::Both), word, begin);
            assert_eq!(result.result.is_ok(), accepted);
        }
        assert_eq!(value(&crossing), 0x2468beef);
        assert_eq!(crossing.peek(0x74), Some(g[0x74]));
        let encoded = machine.encode_state().unwrap();
        let mut wrong_seed = fresh(parallel, SEED ^ 1);
        let before = wrong_seed.clone();
        assert!(wrong_seed.decode_state(&encoded).is_err());
        assert_eq!(wrong_seed, before);
        let mut bad = encoded.clone();
        let tag = bad
            .windows(8)
            .rposition(|bytes| bytes == b"X32HNT01")
            .unwrap();
        bad[tag] ^= 1;
        let before = machine.clone();
        assert!(machine.decode_state(&bad).is_err());
        assert_eq!(machine, before);
        future(&machine, parallel, &mut digest);
        machine.reset();
        assert_eq!(value(&machine), SEED);
        assert_eq!(machine.peek(0x70), Some(0xde));
        future(&machine, parallel, &mut digest);
    }
    let receipt = digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<Vec<_>>()
        .join("");
    #[cfg(not(target_arch = "wasm32"))]
    println!("X32_441_VECTOR={receipt}");
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_test::console_log!("X32_441_VECTOR={receipt}");
    boot_write::contract();
}
