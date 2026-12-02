use super::*;
use zeff_emu_common::save_state::{StateReader, StateWriter};
use zeff_sh2::bus::{Bus, Reply};

fn request(address: u32, width: Width, write: Option<u32>) -> Request {
    Request {
        address,
        width,
        kind: AccessKind::Data,
        write,
    }
}
fn read(timer: &mut timer::Timer, slot: u32) -> u32 {
    timer
        .access(request(0xfffffe10 + slot, Width::Byte, None), false)
        .unwrap()
}
fn write(timer: &mut timer::Timer, slot: u32, value: u32) {
    timer
        .access(request(0xfffffe10 + slot, Width::Byte, Some(value)), false)
        .unwrap();
}
fn word(timer: &mut timer::Timer, slot: u32, value: u16) {
    write(timer, slot, u32::from(value >> 8));
    write(timer, slot + 1, u32::from(value & 255));
}
fn count(timer: &mut timer::Timer) -> u32 {
    (read(timer, 2) << 8) | read(timer, 3)
}
fn timer_bytes(timer: &timer::Timer) -> Vec<u8> {
    let mut writer = StateWriter::new();
    timer.write_state(&mut writer);
    writer.into_bytes()
}
fn timer_contract(digest: &mut Sha256) {
    let mut timer = timer::Timer::default();
    assert_eq!(read(&mut timer, 0), 1);
    assert!(
        timer
            .access(request(0xfffffe13, Width::Byte, None), false)
            .is_err()
    );
    word(&mut timer, 2, 0xffff);
    write(&mut timer, 7, 0xffffffe3);
    assert_eq!(read(&mut timer, 1), 0);
    timer.advance(7);
    assert_eq!(count(&mut timer), 0xffff);
    timer.advance(1);
    write(&mut timer, 1, 0);
    assert_eq!(read(&mut timer, 1), 14);
    assert_eq!(count(&mut timer), 0);
    write(&mut timer, 1, 0);
    assert_eq!(read(&mut timer, 1), 0);
    write(&mut timer, 1, 14);
    assert_eq!(read(&mut timer, 1), 0);
    assert_eq!(timer_bytes(&timer).last(), Some(&3));
    let mut armed = timer::Timer::default();
    word(&mut armed, 2, 0xfffe);
    word(&mut armed, 4, 3);
    write(&mut armed, 7, 0xf3);
    word(&mut armed, 4, 0xffff);
    write(&mut armed, 1, 1);
    armed.advance(48);
    assert_eq!(count(&mut armed), 0);
    assert_eq!(read(&mut armed, 1), 15);
    write(&mut armed, 0, 1);
    assert_eq!(count(&mut armed), 0);
    assert_eq!(read(&mut armed, 1), 15);
    let bytes = timer_bytes(&armed);
    let mut copy = timer::Timer::read_state(&mut StateReader::new(&bytes)).unwrap();
    write(&mut armed, 1, 1);
    write(&mut copy, 1, 1);
    armed.advance(104);
    copy.advance(104);
    assert_eq!(armed, copy);
    assert_eq!(read(&mut armed, 1), 9);
    digest.update(timer_bytes(&armed));
    let mut compatible = timer::Timer::default();
    let tocr = request(0xfffffe17, Width::Byte, Some(0xffffffc2));
    let before = compatible.clone();
    assert!(compatible.access(tocr, false).is_err());
    assert_eq!(compatible, before);
    compatible.access(tocr, true).unwrap();
    assert_eq!(read(&mut compatible, 7), 0xe2);
    assert_eq!(timer_bytes(&compatible).last(), Some(&0));
    word(&mut compatible, 4, 0);
    compatible.advance(8);
    assert_eq!(timer_bytes(&compatible).last(), Some(&2));
    let before = compatible.clone();
    assert!(
        compatible
            .access(request(0xfffffe17, Width::Byte, Some(0xcc)), true)
            .is_err()
    );
    assert_eq!(compatible, before);
    digest.update(timer_bytes(&compatible));
    for (frc, a, b, clear) in [
        (0, 0, 0, true),
        (0xffff, 0xffff, 0xffff, true),
        (0xfffe, 3, 0xffff, true),
        (42, 37, 13, true),
        (12, 37, 37, false),
    ] {
        let mut base = timer::Timer::default();
        word(&mut base, 2, frc);
        word(&mut base, 4, a);
        write(&mut base, 7, 0xf3);
        word(&mut base, 4, b);
        write(&mut base, 1, u32::from(clear));
        for clocks in [0, 1, 7, 8, 9, 524_288, u64::MAX] {
            let mut one = base.clone();
            let mut split = base.clone();
            one.advance(clocks);
            split.advance(clocks / 2);
            split.advance(clocks - clocks / 2);
            assert_eq!(one, split);
            one.validate_elapsed(clocks).unwrap();
            digest.update(timer_bytes(&one));
        }
        if clear && frc == a && a == b {
            base.advance(8);
            assert_eq!(count(&mut base), 0);
            assert_eq!(read(&mut base, 1), 13);
        }
    }
    let mut timer = timer::Timer::default();
    word(&mut timer, 2, 0x1234);
    word(&mut timer, 4, 0xabcd);
    assert_eq!(read(&mut timer, 2), 0x12);
    timer.advance(8);
    assert_eq!(
        (
            read(&mut timer, 4),
            read(&mut timer, 5),
            read(&mut timer, 3)
        ),
        (0xab, 0xcd, 0x34)
    );
    write(&mut timer, 2, 0x56);
    write(&mut timer, 4, 0x78);
    write(&mut timer, 3, 0x9a);
    assert_eq!(count(&mut timer), 0x789a);
    read(&mut timer, 2);
    let bytes = timer_bytes(&timer);
    let mut copy = timer::Timer::read_state(&mut StateReader::new(&bytes)).unwrap();
    timer.advance(80);
    copy.advance(80);
    assert_eq!(timer, copy);
    assert_eq!(read(&mut copy, 3), 0x9a);
    for (slot, width, value) in [
        (0, Width::Byte, 0),
        (0, Width::Byte, 9),
        (6, Width::Byte, 1),
        (7, Width::Byte, 0),
        (8, Width::Byte, 1),
        (0, Width::Word, 1),
    ] {
        let before = timer.clone();
        assert!(
            timer
                .access(request(0xfffffe10 + slot, width, Some(value)), false)
                .is_err()
        );
        assert_eq!(timer, before);
    }
    digest.update(timer_bytes(&timer));
}
fn fresh(policy: Policy, clear: u32) -> InstructionModel {
    let mut boot = vec![0; 0x180];
    for (offset, value) in [
        (0, 0x100_u32),
        (4, 0x2603fff0),
        (0x140, 0xfffffe10),
        (0x144, clear),
        (0x148, if clear == 0x20004001 { 0 } else { 0x4f4b }),
        (0x14c, 0xfffffe12),
    ] {
        boot[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
    }
    for (i, op) in [
        0xd10f_u16,
        0xe000,
        0x2100,
        0x6010,
        0xd10e,
        0xd00f,
        if clear == 0x20004001 { 0x2100 } else { 0x2101 },
        0xd10f,
        0x6010,
        0x7101,
        0x6210,
        0xd10d,
        0x71ff,
        0x6010,
        0xe000,
        0x2100,
        0xaffe,
        9,
    ]
    .into_iter()
    .enumerate()
    {
        boot[0x100 + i * 2..0x102 + i * 2].copy_from_slice(&op.to_be_bytes());
    }
    let mut model =
        InstructionModel::new(boot.clone(), boot, vec![0; SDRAM_BYTES], [0; 16]).unwrap();
    model.bind_cartridge(vec![0; 0x1000].into()).unwrap();
    model.enable_cache().unwrap();
    model.enable_initialization().unwrap();
    model.enable_control_boundary(vec![0; 256], 0).unwrap();
    model.enable_startup_boundary(policy).unwrap();
    model.write_main_control(0xa15101, 1).unwrap();
    model.write_main_control(0xa15101, 3).unwrap();
    model
}
pub(super) fn retire(model: &mut InstructionModel, id: Processor) {
    for _ in 0..20 {
        if !matches!(model.advance(id, true).unwrap(), Step::Waiting { .. }) {
            return;
        }
    }
    panic!("bounded startup instruction");
}
pub(super) fn pending(model: &mut InstructionModel, id: Processor, clear: u32) -> Request {
    let mut grant = false;
    for _ in 0..20 {
        let Step::Waiting { request, .. } = model.advance(id, grant).unwrap() else {
            panic!("expected clear transaction");
        };
        if request.address == clear && request.kind == AccessKind::Data {
            return request;
        }
        grant = true;
    }
    panic!("bounded startup transaction");
}
pub(super) fn port(model: &mut InstructionModel, index: usize, granted: bool) -> Port<'_> {
    Port {
        inner: control::Port {
            inner: initialization::Port {
                inner: cache::Port {
                    sdram_write_through: false,
                    rom_rv: false,
                    boot: &model.boot[index],
                    save: None,
                    cartridge: model.cartridge.as_deref().unwrap(),
                    binding: model.bindings[index],
                    sdram: &mut model.sdram,
                    communication: &mut model.communication,
                    pending: &mut model.pending[index],
                    cache: &mut model.cache.as_mut().unwrap()[index],
                    granted,
                },
                controller: model.initialization.as_mut().unwrap(),
                processor: index,
            },
            control: model.control.as_mut().unwrap(),
            processor: index,
        },
        startup: model.startup.as_mut().unwrap(),
        processor: index,
    }
}
fn restore(model: &InstructionModel, id: Processor, clear: u32, digest: &mut Sha256) {
    let bytes = model.encode_state().unwrap();
    for grant in [false, true] {
        let mut copy = fresh(Policy::CompatibleActiveTimersQuiescentAdapter, clear);
        copy.decode_state(&bytes).unwrap();
        let mut expected = model.clone();
        assert_eq!(copy.advance(id, grant), expected.advance(id, grant));
        assert_eq!(copy, expected);
        digest.update(copy.encode_state().unwrap());
    }
    for (back, value) in [
        (37, 1),
        (38, 0),
        (36 - id.index(), 0),
        (35 + id.index(), 1),
        (20, 1),
        (21, 1),
    ] {
        let mut bad = bytes.clone();
        let offset = bad.len() - back;
        bad[offset] = value;
        let mut copy = fresh(Policy::CompatibleActiveTimersQuiescentAdapter, clear);
        let before = copy.clone();
        assert!(copy.decode_state(&bad).is_err());
        assert_eq!(copy, before);
    }
    digest.update(bytes);
}
fn refresh_contract(digest: &mut Sha256) {
    let mut model = fresh(Policy::CompatibleActiveTimersQuiescentAdapter, 0x20004016);
    for (slot, value) in [1_u32, 0xa8, 0x55, 0xab8, 8, 0, 0x59]
        .into_iter()
        .enumerate()
    {
        assert_eq!(
            port(&mut model, 0, false).begin(request(
                0xffffffe0 + slot as u32 * 4,
                Width::Long,
                Some(0xa55a0000 | value)
            )),
            Reply::Ready(0)
        );
    }
    model.advance_initialization_clocks(356).unwrap();
    let controller = model.initialization.clone();
    assert_eq!(
        port(&mut model, 0, false).begin(request(0xfffffe10, Width::Byte, Some(0))),
        Reply::Ready(0)
    );
    assert_eq!(model.initialization, controller);
    for _ in 0..7 {
        retire(&mut model, Processor::Master);
    }
    pending(&mut model, Processor::Master, 0x20004016);
    model.advance_initialization_clocks(356).unwrap();
    restore(&model, Processor::Master, 0x20004016, digest);
    assert!(
        matches!(model.advance(Processor::Master, true).unwrap(), Step::Waiting { request, .. } if request.address == 0x20004016)
    );
    assert!(matches!(
        model.advance(Processor::Master, true).unwrap(),
        Step::Instruction { .. }
    ));
    digest.update(model.encode_state().unwrap());
}
pub(in crate::x32) fn contract() {
    let mut digest = Sha256::new();
    timer_contract(&mut digest);
    refresh_contract(&mut digest);
    let mut mirrored = fresh(Policy::CompatibleActiveTimersQuiescentAdapter, 0x20004016);
    for (address, value) in [(0xfffffc17, 0x13), (0xfffffe17, 0)] {
        assert_eq!(
            port(&mut mirrored, 1, false).begin(request(address, Width::Byte, Some(value))),
            Reply::Ready(0)
        );
        assert_eq!(
            port(&mut mirrored, 1, false).begin(request(address ^ 0x200, Width::Byte, None)),
            Reply::Ready(0xe0 | value)
        );
        assert_eq!(
            port(&mut mirrored, 0, false).begin(request(address, Width::Byte, None)),
            Reply::Ready(0xe0)
        );
    }
    for clear in [
        0x20004014, 0x20004016, 0x20004018, 0x2000401a, 0x2000401c, 0x20004001,
    ] {
        for id in [Processor::Master, Processor::Slave] {
            let mut model = fresh(Policy::CompatibleActiveTimersQuiescentAdapter, clear);
            model.advance_initialization_clocks(12).unwrap();
            for _ in 0..7 {
                retire(&mut model, id);
            }
            assert_eq!(model.registers(id).pc, 0x10c);
            assert_eq!(
                model.registers(id).r[0],
                if clear == 0x20004001 { 0 } else { 0x4f4b }
            );
            let request = pending(&mut model, id, clear);
            let before = model.clone();
            for (request, token) in [
                (request, 2),
                (
                    Request {
                        address: clear ^ 2,
                        ..request
                    },
                    1,
                ),
                (
                    Request {
                        width: if request.width == Width::Byte {
                            Width::Word
                        } else {
                            Width::Byte
                        },
                        ..request
                    },
                    1,
                ),
            ] {
                assert_eq!(
                    port(&mut model, id.index(), true).poll(request, token),
                    Reply::Fault(BusError::InvalidContinuation)
                );
                assert_eq!(model, before);
            }
            let timer = model.startup.as_ref().unwrap().timers.clone();
            assert!(matches!(
                model.advance(id, false).unwrap(),
                Step::Waiting { .. }
            ));
            assert_eq!(model.startup.as_ref().unwrap().timers, timer);
            model.advance_initialization_clocks(4).unwrap();
            restore(&model, id, clear, &mut digest);
            retire(&mut model, id);
            retire(&mut model, id);
            retire(&mut model, id);
            model.advance_initialization_clocks(8).unwrap();
            retire(&mut model, id);
            retire(&mut model, id);
            assert_eq!(model.registers(id).r[2], 2);
            assert_eq!(model.initialization.as_ref().unwrap().elapsed_clocks(), 24);
            digest.update(model.encode_state().unwrap());
            if clear == 0x20004016 && id == Processor::Master {
                model.advance_initialization_clocks(524_288).unwrap();
                for _ in 0..3 {
                    retire(&mut model, id);
                }
                assert_eq!(model.registers(id).r[0], 14);
                let bytes = model.encode_state().unwrap();
                let mut copy = fresh(Policy::CompatibleActiveTimersQuiescentAdapter, clear);
                copy.decode_state(&bytes).unwrap();
                for _ in 0..2 {
                    retire(&mut model, id);
                    retire(&mut copy, id);
                    assert_eq!(copy, model);
                }
                assert_eq!(
                    port(&mut model, 0, false).begin(self::request(0xfffffe11, Width::Byte, None)),
                    Reply::Ready(0)
                );
                digest.update(model.encode_state().unwrap());
            }
            model.reset_synthetic();
            let before = model.clone();
            assert!(model.advance_initialization_clocks(8).is_err());
            assert_eq!(model, before);
            model.encode_state().unwrap();
        }
    }
    let mut strict = fresh(Policy::StrictActiveTimersQuiescentAdapter, 0x20004016);
    for _ in 0..3 {
        retire(&mut strict, Processor::Master);
    }
    assert!(strict.advance(Processor::Master, true).is_err());
    strict.encode_state().unwrap();
    let mut overflow = fresh(Policy::CompatibleActiveTimersQuiescentAdapter, 0x20004016);
    overflow.advance_initialization_clocks(u64::MAX).unwrap();
    let before = overflow.clone();
    assert!(overflow.advance_initialization_clocks(1).is_err());
    assert_eq!(overflow, before);
    overflow.encode_state().unwrap();
    let mut model = fresh(Policy::CompatibleActiveTimersQuiescentAdapter, 0x20004016);
    for request in [
        request(0x20004016, Width::Word, None),
        request(0x20004016, Width::Byte, Some(0)),
        request(0x20004016, Width::Long, Some(0)),
        request(0x20004001, Width::Byte, Some(8)),
        request(0x20004001, Width::Byte, Some(0x80)),
        request(0x20004017, Width::Word, Some(0)),
    ] {
        let before = model.clone();
        assert!(matches!(
            port(&mut model, 0, true).begin(request),
            Reply::Fault(_)
        ));
        assert_eq!(model, before);
    }
    assert_eq!(
        port(&mut model, 0, false).begin(request(0x20004001, Width::Byte, Some(0))),
        Reply::Pending {
            token: 1,
            wait_ticks: 0
        }
    );
    let receipt = digest
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join("");
    #[cfg(not(target_arch = "wasm32"))]
    println!("X32_436_STARTUP={receipt}");
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_test::console_log!("X32_436_STARTUP={receipt}");
}
