use super::*;
use zeff_emu_common::save_state::{StateReader, StateWriter};

pub(super) fn contract() {
    for (enabled, hit) in [(false, false), (true, false), (true, true)] {
        for base in [0, 0x20000000] {
            for (width, offset) in [Width::Byte, Width::Word, Width::Long]
                .into_iter()
                .flat_map(|width| {
                    [0x10, 0x81c, 0x4000 - width.bytes()].map(|offset| (width, offset))
                })
            {
                let mut h = Harness::new();
                if enabled {
                    assert_eq!(h.control(0x11), Reply::Ready(0));
                }
                if hit {
                    assert_eq!(h.run(request(0x10, Width::Long, None)).0, 0x91919191);
                }
                let before = h.clone();
                let store = request(base + offset, width, Some(width.mask()));
                assert!(matches!(
                    h.access(store, false),
                    Reply::Pending { token: 1, .. }
                ));
                assert_eq!(h.cache.sets, before.cache.sets);
                assert!(h.cache.fill.is_none());
                assert_eq!(h.cache.external, Some(store));
                h.cache.validate(&h.boot, &h.rom, h.pending).unwrap();
                let mut writer = StateWriter::new();
                h.cache.write_state(&mut writer);
                let bytes = writer.into_bytes();
                let mut reader = StateReader::new(&bytes);
                let mut restored = h.clone();
                restored.cache = Cache::read_state(&mut reader).unwrap();
                assert!(reader.is_exhausted());
                restored.cache.validate(&h.boot, &h.rom, h.pending).unwrap();
                let held = h.cache.clone();
                assert_eq!(
                    h.access(request(base + offset, width, None), true),
                    Reply::Fault(BusError::InvalidContinuation)
                );
                assert_eq!(h.cache, held);
                assert_eq!(h.pending, Some(store));
                assert!(matches!(h.access(store, false), Reply::Pending { .. }));
                assert_eq!(h.cache, held);
                assert_eq!(h.access(store, true), Reply::Ready(0));
                assert_eq!(restored.access(store, true), Reply::Ready(0));
                assert_eq!(h.cache, restored.cache);
                assert_eq!(h.cache, before.cache);
                assert_eq!(h.boot, before.boot);
                assert_eq!(h.rom, before.rom);
                assert_eq!(h.ram, before.ram);
                assert_eq!(h.comm, before.comm);
                assert!(h.pending.is_none() && restored.pending.is_none());
                h.cache.validate(&h.boot, &h.rom, None).unwrap();
                if offset < h.boot.len() as u32 {
                    assert_eq!(
                        h.run(request(base + offset, width, None)).0,
                        0x91919191 & width.mask()
                    );
                } else {
                    assert_eq!(
                        h.access(request(base + offset, width, None), true),
                        Reply::Fault(BusError::UnmodeledAddress(base + offset))
                    );
                    assert_eq!(h.cache, before.cache);
                }
            }
        }
    }
    let mut h = Harness::new();
    h.control(0x11);
    h.run(request(0x10, Width::Long, None));
    for kind in [
        AccessKind::Fetch,
        AccessKind::Stack,
        AccessKind::Vector,
        AccessKind::ResetVector,
    ] {
        let before = h.cache.clone();
        assert_eq!(
            h.access(
                Request {
                    kind,
                    ..request(0x10, Width::Word, Some(0))
                },
                true
            ),
            Reply::Fault(BusError::ReadOnly(0x10))
        );
        assert_eq!(h.cache, before);
        assert!(h.pending.is_none());
    }
    for (address, width, error) in [
        (0x11, Width::Word, BusError::Misaligned(0x11)),
        (0x4000, Width::Byte, BusError::UnmodeledAddress(0x4000)),
        (0x02000000, Width::Long, BusError::ReadOnly(0x02000000)),
    ] {
        let before = h.cache.clone();
        assert_eq!(
            h.access(request(address, width, Some(0)), true),
            Reply::Fault(error)
        );
        assert_eq!(h.cache, before);
        assert!(h.pending.is_none());
    }
}
