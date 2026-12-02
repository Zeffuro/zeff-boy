use super::*;
use zeff_emu_common::save_state::{StateReader, StateWriter};

fn request(slot: usize, write: Option<u32>) -> Request {
    Request {
        address: 0xffffffe0 + slot as u32 * 4,
        width: Width::Long,
        kind: AccessKind::Data,
        write,
    }
}
fn write(c: &mut Controller, id: usize, slot: usize, value: u16) {
    assert_eq!(
        c.register(id, request(slot, Some(0xa55a0000 | u32::from(value)))),
        Ok(0)
    );
}
fn configure(c: &mut Controller, id: usize) {
    for (slot, value) in [1, 0xa8, 0x55, 0xab8, 8, 0, 0x59].into_iter().enumerate() {
        write(c, id, slot, value);
    }
}
fn encoded(c: &Controller) -> Vec<u8> {
    let mut w = StateWriter::new();
    c.write_state(&mut w);
    w.into_bytes()
}
fn rejected(c: Controller) {
    let bytes = encoded(&c);
    let restored = Controller::read_state(&mut StateReader::new(&bytes)).unwrap();
    assert!(restored.validate([None; 2]).is_err());
}

pub(in crate::x32) fn contract() {
    let mut c = Controller::default();
    assert_eq!(c.register(0, request(0, None)), Ok(0x3f0));
    let mut word = request(0, None);
    word.width = Width::Word;
    word.address += 2;
    assert_eq!(c.register(1, word), Ok(0x83f0));
    assert_eq!(
        c.gate(0, 0x02000000),
        Err(BusError::ControllerUninitialized)
    );
    assert_eq!(c.local[0].configured, 0);
    let before = c.clone();
    assert_eq!(c.register(0, request(0, Some(0xdeadffff))), Ok(0));
    assert_eq!(c, before);
    for (slot, value) in [
        (0, 0x401),
        (1, 0xfc),
        (2, 0),
        (3, 0xabc),
        (4, 0x18),
        (5, 0x100),
    ] {
        assert!(
            c.register(0, request(slot, Some(0xa55a0000 | value)))
                .is_err()
        );
        assert_eq!(c, before);
    }
    assert_eq!(
        c.register(0, request(4, Some(0xa55a0048))),
        Err(BusError::RefreshInterruptUnavailable)
    );
    word.write = Some(0xa55a0001);
    assert_eq!(
        c.register(0, word),
        Err(BusError::ControllerWidthUnavailable)
    );
    assert_eq!(c, before);
    configure(&mut c, 1);
    assert_eq!(c.register(1, request(0, None)), Ok(0x8001));
    assert_eq!(c.register(1, request(3, None)), Ok(0xab0));
    assert_eq!(c.gate(1, 0x22000000), Ok(()));
    assert_eq!(c.gate(1, 0x26000000), Err(BusError::SdramUninitialized));
    let mode = Request {
        address: MODE,
        width: Width::Word,
        kind: AccessKind::Data,
        write: Some(0xffff),
    };
    assert_eq!(c.mode_request(1, mode), Err(BusError::SdramMasterRequired));
    assert_eq!(
        c.mode_request(0, mode),
        Err(BusError::ControllerUninitialized)
    );
    configure(&mut c, 0);
    assert_eq!(c.mode_request(0, mode), Ok(()));
    for wrong in [
        Request {
            address: MODE + 0x20,
            ..mode
        },
        Request {
            width: Width::Long,
            ..mode
        },
        Request {
            write: None,
            ..mode
        },
    ] {
        assert_eq!(
            c.mode_request(0, wrong),
            Err(BusError::SdramModeUnavailable)
        );
    }
    write(&mut c, 0, 6, 3);
    c.advance(3).unwrap();
    assert_eq!((c.local[0].counter, c.local[0].phase), (0, 3));
    c.advance(1).unwrap();
    assert_eq!(c.local[0].counter, 1);
    c.advance(8).unwrap();
    assert_eq!(c.local[0].counter, 0);
    assert!(c.local[0].cmf && c.refresh);
    write(&mut c, 0, 4, 8);
    assert!(c.local[0].cmf);
    let bytes = encoded(&c);
    let mut copy = Controller::read_state(&mut StateReader::new(&bytes)).unwrap();
    copy.validate([None; 2]).unwrap();
    assert_eq!(copy, c);
    for ticks in [0, 1, 7, 4, 0x1000] {
        c.advance(ticks).unwrap();
        copy.advance(ticks).unwrap();
        assert_eq!(c.service(true), copy.service(true));
        assert_eq!(c, copy);
    }
    c.advance(12).unwrap();
    assert!(c.refresh);
    assert_eq!(c.register(0, request(4, None)), Ok(0x88));
    let before = c.clone();
    assert_eq!(c.register(0, request(4, Some(8))), Ok(0));
    assert_eq!(c, before);
    write(&mut c, 0, 4, 8);
    assert!(!c.local[0].cmf && !c.local[0].observed && c.refresh);
    c.advance(12).unwrap();
    assert!(c.refresh);
    assert!(!c.service(false));
    assert!(c.refresh);
    assert!(!c.service(true));
    assert!(!c.refresh && c.local[0].cmf);
    let phase = c.local[0].phase;
    write(&mut c, 0, 5, 2);
    write(&mut c, 0, 6, 3);
    assert_eq!(c.local[0].phase, phase);
    write(&mut c, 0, 4, 0);
    assert_eq!(c.local[0].phase, 0);
    write(&mut c, 0, 4, 8);
    write(&mut c, 0, 5, 0xff);
    write(&mut c, 0, 6, 0);
    c.advance(4).unwrap();
    assert_eq!(c.local[0].counter, 0);
    c.advance(1023).unwrap();
    assert_eq!(c.local[0].counter, 255);
    c.advance(1).unwrap();
    assert_eq!(c.local[0].counter, 0);
    let mut slave = Controller::default();
    configure(&mut slave, 1);
    write(&mut slave, 1, 6, 1);
    slave.advance(100).unwrap();
    assert!(slave.local[1].cmf && !slave.refresh);
    let mut bad = Controller::default();
    bad.local[0].phase = 4;
    rejected(bad);
    let mut bad = Controller::default();
    bad.local[0].configured = 0x80;
    rejected(bad);
    let mut bad = Controller::default();
    bad.local[0].observed = true;
    rejected(bad);
    let bad = Controller {
        mode: true,
        ..Default::default()
    };
    rejected(bad);
    let mut bad = Controller::default();
    bad.pending_mode[1] = true;
    rejected(bad);
    let mut bad = Controller::default();
    bad.local[0].compare = 1;
    rejected(bad);
    let mut bad = Controller {
        clocks: 4,
        ..Default::default()
    };
    bad.local[0].configured = 8;
    bad.refresh = true;
    rejected(bad);
    let before = c.clone();
    c.clocks = u64::MAX;
    let overflow = c.clone();
    assert!(c.advance(1).is_err());
    assert_eq!(c, overflow);
    c = before;
    let bytes = encoded(&c);
    for end in [0, 1, 8, bytes.len() - 1] {
        assert!(Controller::read_state(&mut StateReader::new(&bytes[..end])).is_err());
    }
    super::division::contract();
    disabled_break_contract();
    super::disabled_ubc::contract();
    super::disabled_ubc::barb_contract();
    super::sci::contract();
    super::dmac::contract();
    super::intc::contract();
    super::watchdog::contract();
}

fn disabled_break_contract() {
    use crate::x32::{InstructionModel, Processor, SDRAM_BYTES};
    use zeff_sh2::Step;
    use zeff_sh2::bus::{Bus, Reply};
    let mut boot = vec![0; 0x400];
    for (at, value) in [
        (0, 0x100_u32),
        (4, 0x2603fff0),
        (8, 0x100),
        (12, 0x2603fff0),
        (0x300, 0xffffff48),
    ] {
        boot[at..at + 4].copy_from_slice(&value.to_be_bytes());
    }
    for (i, op) in [
        0xd97f_u16, 0xe000, 0x1900, 0x1908, 0x6193, 0x71f8, 0xe0ff, 0x6011, 0xaffe, 9,
    ]
    .into_iter()
    .enumerate()
    {
        boot[0x100 + i * 2..0x102 + i * 2].copy_from_slice(&op.to_be_bytes());
    }
    let mut factory =
        InstructionModel::new(boot.clone(), boot, vec![0; SDRAM_BYTES], [0; 16]).unwrap();
    factory.enable_cache().unwrap();
    factory.enable_initialization().unwrap();
    for role in [Processor::Master, Processor::Slave] {
        let mut model = factory.clone();
        let index = role.index();
        for _ in 0..3 {
            let step = (0..16)
                .find_map(|_| {
                    let step = model.advance(role, true).unwrap();
                    (!matches!(step, Step::Waiting { .. })).then_some(step)
                })
                .unwrap();
            assert!(matches!(step, Step::Reset(_) | Step::Instruction { .. }));
        }
        assert_eq!(model.registers(role).pc, 0x104);
        let state = model.encode_state().unwrap();
        let mut copy = factory.clone();
        copy.decode_state(&state).unwrap();
        let controller = model.initialization.clone();
        for _ in 0..6 {
            (0..16)
                .find(|_| {
                    let step = model.advance(role, true).unwrap();
                    assert_eq!(Ok(step), copy.advance(role, true));
                    assert_eq!(model, copy);
                    assert_eq!(model.initialization, controller);
                    !matches!(step, Step::Waiting { .. })
                })
                .unwrap();
        }
        assert_eq!(model.registers(role).r[9], 0xffffff48);
        assert_eq!(model.registers(role).r[1], 0xffffff40);
        assert_eq!(model.registers(role).r[0], 0);
        assert_eq!(model.registers(role).pc, 0x110);
        for address in [
            0xffffff40, 0xffffff42, 0xffffff44, 0xffffff46, 0xffffff48, 0xffffff60, 0xffffff62,
            0xffffff64, 0xffffff66, 0xffffff68, 0xffffff70, 0xffffff72, 0xffffff74, 0xffffff76,
            0xffffff78,
        ] {
            for width in [Width::Word, Width::Long] {
                if width == Width::Long && address & 3 != 0 {
                    continue;
                }
                for (grant, write) in [
                    (false, Some(0)),
                    (true, Some(0)),
                    (false, None),
                    (true, None),
                ] {
                    let before = model.clone();
                    let mut port = super::Port {
                        inner: crate::x32::cache::Port {
                            sdram_write_through: false,
                            rom_rv: false,
                            boot: &model.boot[index],
                            cartridge: &[],
                            save: None,
                            binding: model.bindings[index],
                            sdram: &mut model.sdram,
                            communication: &mut model.communication,
                            pending: &mut model.pending[index],
                            cache: &mut model.cache.as_mut().unwrap()[index],
                            granted: grant,
                        },
                        controller: model.initialization.as_mut().unwrap(),
                        processor: index,
                    };
                    let access = Request {
                        address,
                        width,
                        kind: AccessKind::Data,
                        write,
                    };
                    assert_eq!(port.begin(access), Reply::Ready(0));
                    *port.inner.pending = Some(access);
                    assert_eq!(
                        port.begin(access),
                        Reply::Fault(BusError::InvalidContinuation)
                    );
                    assert_eq!(
                        port.poll(access, 2),
                        Reply::Fault(BusError::InvalidContinuation)
                    );
                    assert_eq!(*port.inner.pending, Some(access));
                    *port.inner.pending = None;
                    assert_eq!(port.inner.granted, grant);
                    assert_eq!(model, before);
                }
            }
        }
        for (address, width, kind, write) in [
            (0xffffff64, Width::Word, AccessKind::Data, Some(1)),
            (0xffffff42, Width::Byte, AccessKind::Data, Some(0)),
            (0xffffff42, Width::Long, AccessKind::Data, Some(0)),
            (0xffffff4a, Width::Word, AccessKind::Data, Some(0)),
            (0xffffff48, Width::Long, AccessKind::Data, Some(1)),
            (0xffffff68, Width::Word, AccessKind::Data, Some(1)),
            (0xffffff78, Width::Word, AccessKind::Data, Some(1)),
            (0xffffff48, Width::Byte, AccessKind::Data, Some(0)),
            (0xffffff68, Width::Word, AccessKind::Stack, Some(0)),
            (0xffffff40, Width::Byte, AccessKind::Data, None),
            (0xffffff42, Width::Long, AccessKind::Data, None),
            (0xffffff4a, Width::Word, AccessKind::Data, None),
            (0xffffff4c, Width::Long, AccessKind::Data, None),
            (0xffffff40, Width::Word, AccessKind::Fetch, None),
            (0xffffff40, Width::Word, AccessKind::Stack, None),
            (0xffffff4c, Width::Long, AccessKind::Data, Some(0)),
        ] {
            let before = model.clone();
            let mut port = super::Port {
                inner: crate::x32::cache::Port {
                    sdram_write_through: false,
                    rom_rv: false,
                    boot: &model.boot[index],
                    cartridge: &[],
                    save: None,
                    binding: model.bindings[index],
                    sdram: &mut model.sdram,
                    communication: &mut model.communication,
                    pending: &mut model.pending[index],
                    cache: &mut model.cache.as_mut().unwrap()[index],
                    granted: true,
                },
                controller: model.initialization.as_mut().unwrap(),
                processor: index,
            };
            assert!(matches!(
                port.begin(Request {
                    address,
                    width,
                    kind,
                    write
                }),
                Reply::Fault(_)
            ));
            assert_eq!(model, before);
        }
    }
}
