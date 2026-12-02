use super::*;
mod fifo;

use crate::{
    cartridge::SaveMemory,
    x32::{
        AdapterInterruptConfig, AdapterInterruptPolicy, HintVectorConfig, HintVectorPolicy,
        ParallelSaveConfig,
    },
};

pub(super) fn contract() {
    rom_rv_contract();
    destination_contract();
    length_contract();
    source_write_contract();
    let role = Processor::Master;
    let word = request(0x20004006, Width::Word, None);
    let mut model = fresh(word, true);
    for invalid in [
        request(0x20004006, Width::Word, Some(0)),
        request(0x20004007, Width::Byte, Some(0)),
        Request {
            kind: AccessKind::Fetch,
            ..word
        },
        request(0x20004006, Width::Long, None),
        request(0x20004007, Width::Word, None),
    ] {
        let before = model.clone();
        assert!(matches!(
            port(&mut model, role, false).begin(invalid),
            Reply::Fault(BusError::VideoUnavailable)
        ));
        assert_eq!(model, before);
    }
    assert!(matches!(
        port(&mut model, role, true).begin(request(0x00004006, Width::Word, None)),
        Reply::Fault(BusError::UnmodeledAddress(0x00004006))
    ));

    let mut rom = vec![0; 0x200400];
    rom[0x100..0x110].copy_from_slice(b"SEGA 32X        ");
    rom[0x1b0..0x1bc].copy_from_slice(b"RA\xf8\x20\x00\x20\x00\x01\x00\x20\x03\xff");
    let save = SaveMemory::new_x32_parallel(&rom).unwrap();
    let rom: Arc<[u8]> = rom.into();
    for (operation, rv, fm, expected) in [
        (word, None, false, 0x4000),
        (word, Some(true), true, 0x4001),
        (
            request(0x20004006, Width::Byte, None),
            Some(true),
            false,
            0x40,
        ),
        (request(0x20004007, Width::Byte, None), Some(true), true, 1),
        (
            request(0x20004007, Width::Byte, None),
            Some(false),
            false,
            0,
        ),
    ] {
        let mut config = config();
        config.policy = BlankVideoPolicy::FunctionalPeerIndependentSevenPlusThreeWordsNextAddress;
        let mut model = fresh_with_rom(operation, false, config, rom.clone());
        let mut save = rv.map(|_| save.clone());
        if let Some(save) = &save {
            model
                .enable_parallel(
                    ParallelSaveConfig {
                        unused_dreq: 0x88b8,
                        time_readback: 0,
                    },
                    save.x32_parallel_geometry().unwrap(),
                )
                .unwrap();
        } else {
            model
                .enable_hint_vector(HintVectorConfig {
                    policy: HintVectorPolicy::FunctionalRetainedDataWords,
                    initial: 0,
                })
                .unwrap();
            model
                .enable_adapter_interrupts(AdapterInterruptConfig {
                    policy: AdapterInterruptPolicy::FunctionalLocalEnabledOccurrenceResetEpoch,
                    unused_sh2_mask: 0,
                    unused_main_command: 0,
                })
                .unwrap();
        }
        let mut restored = model.clone();
        model.write_main_control(0xa15101, 1).unwrap();
        model.write_main_control(0xa15101, 3).unwrap();
        if rv == Some(false) {
            main_write(&mut model, 0xa15107, Width::Byte, 0xb9);
        }
        assert!((0..32).any(|step| {
            matches!(model.advance_with_save(role, step != 0, save.as_mut(), None).unwrap(),
                Step::Waiting { request, token: 1 } if request == operation)
        }));
        assert_eq!(model.video.as_ref().unwrap().pending, [false; 2]);
        if fm {
            main_write(&mut model, 0xa15100, Width::Byte, 0xa4);
        }
        let before = model.clone();
        assert!(matches!(
            port(&mut model, role, true).poll(operation, 2),
            Reply::Fault(BusError::InvalidContinuation)
        ));
        assert_eq!(model, before);
        restored
            .decode_state(&model.encode_state().unwrap())
            .unwrap();
        assert_eq!(model, restored);
        for current in [&mut model, &mut restored] {
            if let Some(rv) = rv {
                main_write(current, 0xa15107, Width::Byte, 0xb8 | u32::from(rv));
            }
            assert!(
                matches!(current.advance_with_save(role, false, save.as_mut(), None).unwrap(),
                Step::Waiting { request, token: 1 } if request == operation)
            );
            assert!(matches!(
                current
                    .advance_with_save(role, true, save.as_mut(), None)
                    .unwrap(),
                Step::Instruction { .. }
            ));
            assert_eq!(current.registers(role).r[0], expected);
            assert_eq!(current.pending, [None; 2]);
        }
        assert_eq!(model, restored);
    }
}

fn destination_contract() {
    let high = 0x2000400c;
    let low = 0x2000400e;
    let long = request(high, Width::Long, None);
    let mut model = fresh(long, true);
    let before = model.clone();
    for rejected in [
        request(high, Width::Byte, None),
        request(low, Width::Long, None),
        request(high, Width::Long, Some(0)),
        request(low, Width::Word, Some(0)),
        Request {
            kind: AccessKind::Fetch,
            ..long
        },
    ] {
        assert!(matches!(
            port(&mut model, Processor::Master, true).begin(rejected),
            Reply::Fault(BusError::VideoUnavailable)
        ));
        assert_eq!(model, before);
    }
    for unsupported in [
        request(high + 1, Width::Word, None),
        request(0x0000400c, Width::Long, None),
    ] {
        assert!(matches!(
            port(&mut model, Processor::Master, true).begin(unsupported),
            Reply::Fault(_)
        ));
        assert_eq!(model, before);
    }
    assert_eq!(
        model.write_main_special(request(0xa1510c, Width::Word, Some(0x1ffff))),
        Err(BusError::VideoUnavailable)
    );
    assert_eq!(model, before);

    for (role, fm) in [(Processor::Master, false), (Processor::Slave, true)] {
        let mut model = before.clone();
        let mut restored = before.clone();
        main_write(&mut model, 0xa15100, Width::Byte, if fm { 0x80 } else { 0 });
        main_write(&mut model, 0xa1510e, Width::Word, 0x8bdf);
        main_write(&mut model, 0xa1510c, Width::Word, 0xa565);
        assert_eq!(
            model.bootstrap_system_snapshot().unwrap().destination,
            0x658bdf
        );
        main_write(&mut model, 0xa1510c, Width::Word, 0xffff);
        for reader in [Processor::Master, Processor::Slave] {
            for (operation, expected) in [
                (request(high, Width::Word, None), 0x00ff),
                (request(low, Width::Word, None), 0x8bdf),
                (long, 0x00ff8bdf),
            ] {
                let mut bus = port(&mut model, reader, true);
                assert_eq!(bus.begin(operation), Reply::Ready(expected));
                assert!(!bus.inner.inner.inner.inner.granted);
            }
        }

        assert!((0..32).any(|step| {
            matches!(model.advance(role, step != 0).unwrap(),
                Step::Waiting { request, token: 1 } if request == long)
        }));
        assert_eq!(model.video.as_ref().unwrap().pending, [false; 2]);
        restored
            .decode_state(&model.encode_state().unwrap())
            .unwrap();
        assert_eq!(model, restored);
        for (operation, token) in [(long, 2), (request(high, Width::Word, None), 1)] {
            assert!(matches!(
                port(&mut restored, role, true).poll(operation, token),
                Reply::Fault(BusError::InvalidContinuation)
            ));
            assert_eq!(model, restored);
        }
        for current in [&mut model, &mut restored] {
            main_write(current, 0xa1510e, Width::Word, 0x1400);
            assert!(matches!(
                current.advance(role, false).unwrap(),
                Step::Waiting { request, token: 1 } if request == long
            ));
            assert!(matches!(
                current.advance(role, true).unwrap(),
                Step::Instruction { .. }
            ));
            assert_eq!(current.registers(role).r[0], 0x00ff1400);
            assert_eq!(current.pending, [None; 2]);
        }
        assert_eq!(model, restored);
    }
}

fn length_contract() {
    let count = request(0x20004010, Width::Word, None);
    let role = Processor::Master;
    let mut model = fresh(count, true);
    assert_eq!(port(&mut model, role, true).begin(count), Reply::Ready(0));
    let before = model.clone();
    for invalid in [
        request(count.address, Width::Word, Some(4)),
        request(count.address, Width::Long, None),
        request(count.address, Width::Byte, None),
    ] {
        assert_eq!(
            port(&mut model, role, true).begin(invalid),
            Reply::Fault(BusError::VideoUnavailable)
        );
        assert_eq!(model, before);
    }
    main_write(&mut model, 0xa15110, Width::Word, 0x0057);
    assert!((0..32).any(|step| {
        matches!(model.advance(role, step != 0).unwrap(),
            Step::Waiting { request, token: 1 } if request == count)
    }));
    let mut restored = before;
    restored
        .decode_state(&model.encode_state().unwrap())
        .unwrap();
    assert_eq!(restored, model);
    for current in [&mut model, &mut restored] {
        assert!(matches!(
            current.advance(role, true).unwrap(),
            Step::Instruction { .. }
        ));
        assert_eq!(current.registers(role).r[0], 0x0054);
        assert_eq!(current.pending, [None; 2]);
    }
    assert_eq!(restored, model);
}

fn source_write_contract() {
    let count = request(0x20004010, Width::Word, None);
    let mut model = fresh(count, true);
    main_write(&mut model, 0xa1510a, Width::Word, 0xd65c);
    main_write(&mut model, 0xa15108, Width::Word, 0xffff);
    assert_eq!(model.bootstrap_system_snapshot().unwrap().source, 0xffd65c);
    main_write(&mut model, 0xa1510a, Width::Word, 0xccf4);
    assert_eq!(model.bootstrap_system_snapshot().unwrap().source, 0xffccf4);

    let invalid = request(0xa15108, Width::Word, Some(0x1ffff));
    assert_eq!(
        model.write_main_special(invalid),
        Err(BusError::VideoUnavailable)
    );
    let mut restored = fresh(count, true);
    restored
        .decode_state(&model.encode_state().unwrap())
        .unwrap();
    assert_eq!(model, restored);
}

fn rom_rv_contract() {
    let read = request(0x22000140, Width::Word, None);
    let mut rom = vec![0; 0x4000];
    rom[0x140..0x142].copy_from_slice(&0x2345_u16.to_be_bytes());
    let mut model = fresh_with_rom(read, false, config(), rom.into());
    model
        .enable_hint_vector(HintVectorConfig {
            policy: HintVectorPolicy::FunctionalRetainedDataWords,
            initial: 0,
        })
        .unwrap();
    model.write_main_control(0xa15101, 1).unwrap();
    model.write_main_control(0xa15101, 3).unwrap();
    configure_bus_controllers(&mut model);
    let legacy = model.encode_state().unwrap();
    let assert_rv = request(0xa15107, Width::Byte, Some(1));
    assert_eq!(
        model.read_main_mapping(0x880140, Width::Word),
        Some(Ok(0x2345))
    );
    let before = model.clone();
    assert_eq!(
        model.write_main_special(Request {
            write: Some(3),
            ..assert_rv
        }),
        Err(BusError::VideoUnavailable)
    );
    assert_eq!(model, before);
    model.write_main_special(assert_rv).unwrap();
    assert_eq!(model.read_main_mapping(0xa15106, Width::Word), Some(Ok(1)));
    assert_eq!(model.read_main_mapping(0xa15106, Width::Byte), Some(Ok(0)));
    assert_eq!(model.read_main_mapping(0xa15107, Width::Byte), Some(Ok(1)));
    assert_eq!(model.read_main_mapping(0, Width::Word), Some(Ok(0)));
    assert_eq!(
        model.read_main_mapping(0x140, Width::Word),
        Some(Ok(0x2345))
    );
    for address in [0x1070, 0x2070, 0x3070, 0x880140, 0x900140] {
        assert_eq!(
            model.read_main_mapping(address, Width::Word),
            Some(Err(BusError::UnmodeledAddress(address)))
        );
    }
    for role in [Processor::Master, Processor::Slave] {
        assert!((0..32).any(|_| matches!(model.advance(role, true).unwrap(),
            Step::Waiting { request, token: 1 } if request == read)));
    }
    let mut restored = before.clone();
    restored
        .decode_state(&model.encode_state().unwrap())
        .unwrap();
    assert_eq!(restored, model);
    for model in [&mut model, &mut restored] {
        model.write_main_special(assert_rv).unwrap();
        for role in [Processor::Master, Processor::Slave] {
            assert!(
                matches!(model.advance(role, true).unwrap(), Step::Waiting { request, token: 1 } if request == read)
            );
        }
        main_write(model, 0xa15107, Width::Byte, 0);
        for role in [Processor::Master, Processor::Slave] {
            assert!(matches!(
                model.advance(role, true).unwrap(),
                Step::Instruction { .. }
            ));
            assert_eq!(model.registers(role).r[0], 0x2345);
        }
    }
    assert_eq!(model, restored);
    model.write_main_special(assert_rv).unwrap();
    model.decode_state(&legacy).unwrap();
    assert_eq!(model, before);
}
