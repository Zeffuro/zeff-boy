use super::*;

fn fresh() -> (Emulator, u32, u32) {
    let mut words = vec![0x13fc, 1, 0xa1, 0x5101, 0x13fc, 3, 0xa1, 0x5101];
    let before = 0xff0000 + words.len() as u32 * 2;
    store(&mut words, 0x20, 0);
    words.extend([0x23fc, 0xffff, 0xffff, 0, 0x78]);
    words.extend([0x13fc, 0xab, 0, 0, 0x13fc, 0xcd, 0, 0xff]);
    words.extend([0x2039, 0, 0x20, 0x2239, 0, 0x78]);
    words.extend([0x23fc, 0xa512, 0x3456, 0, 0x70, 0x2439, 0, 0x70]);
    let done = 0xff0000 + words.len() as u32 * 2;
    words.extend([0x4e71, 0x60fc]);
    let mut loader = Vec::new();
    for (index, word) in words.into_iter().enumerate() {
        store(&mut loader, 0xff0000 + index as u32 * 2, word);
    }
    loader.extend([0x4ef9, 0xff, 0]);
    (from_rom(rom(&loader), false, SEED), before, done)
}

fn immutable(machine: &Emulator) {
    let g = g_rom();
    for address in 0..256_u32 {
        assert_eq!(
            machine
                .synthetic_x32()
                .unwrap()
                .read_main_mapping(address, Width::Byte),
            Some(Ok(u32::from(g[address as usize])))
        );
    }
}

fn future(machine: &Emulator) {
    let bytes = machine.encode_frontend_state().unwrap();
    let mut restored = fresh().0;
    restored.decode_frontend_state(&bytes).unwrap();
    let mut expected = machine.clone();
    assert_eq!(restored, expected);
    for _ in 0..8 {
        assert_eq!(restored.step_instruction(), expected.step_instruction());
        assert_eq!(restored, expected);
        assert_eq!(
            restored.drain_audio_samples(),
            expected.drain_audio_samples()
        );
    }
}

fn write(machine: &mut Emulator, request: BusAccess) -> bool {
    let begin = machine.bus.cpu_clock;
    ScheduledBus::new(
        &mut machine.bus,
        &mut machine.sound_cpu,
        &mut machine.sound_schedule,
    )
    .write_cycle(request, 0xffff, begin)
    .result
    .is_ok()
}

pub(super) fn contract() {
    let (mut machine, before, done) = fresh();
    assert_eq!(
        machine
            .synthetic_x32()
            .unwrap()
            .read_main_mapping(0x20, Width::Word),
        None
    );
    to_pc(&mut machine, before);
    immutable(&machine);
    future(&machine);
    to_pc(&mut machine, done);
    immutable(&machine);
    let g = g_rom();
    assert_eq!(
        machine.registers().d[0],
        u32::from_be_bytes(g[0x20..0x24].try_into().unwrap())
    );
    assert_eq!(
        machine.registers().d[1],
        u32::from_be_bytes(g[0x78..0x7c].try_into().unwrap())
    );
    assert_eq!(machine.registers().d[2], 0xa5123456);
    assert_eq!(value(&machine), 0xa5123456);
    future(&machine);
    for address in [0, 0x20, 0x6e, 0x74, 0x78, 0xfe] {
        for lanes in [ByteLanes::Both, ByteLanes::Upper, ByteLanes::Lower] {
            for function_code in [FunctionCode::UserData, FunctionCode::SupervisorData] {
                let mut copy = machine.clone();
                assert!(write(
                    &mut copy,
                    BusAccess {
                        function_code,
                        ..access(address, lanes)
                    }
                ));
                immutable(&copy);
                assert_eq!(value(&copy), value(&machine));
                assert_eq!(copy.bus.cartridge, machine.bus.cartridge);
            }
        }
    }
    let mut direct = machine.clone();
    let begin = direct.bus.cpu_clock;
    assert!(
        direct
            .bus
            .write_cycle(access(0x20, ByteLanes::Both), 0xabcd, begin)
            .result
            .is_ok()
    );
    immutable(&direct);
    for address in [0x100, 0x1070, 0x880000] {
        let mut copy = machine.clone();
        reject(&mut copy, access(address, ByteLanes::Both), Some(0xffff));
    }
    for kind in [
        AccessKind::Stack,
        AccessKind::Vector,
        AccessKind::ResetVector,
        AccessKind::Prefetch,
    ] {
        let mut copy = machine.clone();
        reject(
            &mut copy,
            BusAccess {
                kind,
                ..access(0x20, ByteLanes::Both)
            },
            Some(0),
        );
    }
    for function_code in [
        FunctionCode::UserProgram,
        FunctionCode::SupervisorProgram,
        FunctionCode::CpuSpace,
    ] {
        let mut copy = machine.clone();
        reject(
            &mut copy,
            BusAccess {
                function_code,
                ..access(0x20, ByteLanes::Both)
            },
            Some(0),
        );
    }
    for lanes in [ByteLanes::Upper, ByteLanes::Lower] {
        let mut copy = machine.clone();
        reject(&mut copy, access(0x21, lanes), Some(0xffff));
    }
    let mut copy = machine.clone();
    reject(
        &mut copy,
        BusAccess {
            logical_address: 0x22,
            ..access(0x20, ByteLanes::Both)
        },
        Some(0),
    );
    reject(&mut copy, access(0x70, ByteLanes::Upper), Some(0xffff));
    reject(&mut copy, access(0x72, ByteLanes::Lower), Some(0xffff));
    assert_eq!(value(&copy), value(&machine));
}
