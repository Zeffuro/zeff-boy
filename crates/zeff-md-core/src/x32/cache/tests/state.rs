use super::*;
use crate::x32::{InstructionModel, Processor};
use zeff_emu_common::save_state::{StateReader, StateWriter};

fn encoded(cache: &Cache) -> Vec<u8> {
    let mut w = StateWriter::new();
    cache.write_state(&mut w);
    w.into_bytes()
}

fn paired(h: &Harness, request: Request) {
    h.cache.validate(&h.boot, &h.rom, h.pending).unwrap();
    let bytes = encoded(&h.cache);
    let mut r = StateReader::new(&bytes);
    let cache = Cache::read_state(&mut r).unwrap();
    assert!(r.is_exhausted());
    cache.validate(&h.boot, &h.rom, h.pending).unwrap();
    assert_eq!(cache, h.cache);
    let mut actual = h.clone();
    actual.cache = cache;
    let mut expected = h.clone();
    assert_eq!(actual.run(request), expected.run(request));
    assert_eq!(actual.cache, expected.cache);
    assert_eq!(actual.pending, expected.pending);
    assert_eq!(actual.ram, expected.ram);
    for end in [0, 1, 2, 10, bytes.len() - 1] {
        assert!(Cache::read_state(&mut StateReader::new(&bytes[..end])).is_err());
    }
}

fn reject(h: &Harness, cache: Cache) {
    let bytes = encoded(&cache);
    let mut r = StateReader::new(&bytes);
    let restored = Cache::read_state(&mut r).unwrap();
    assert!(restored.validate(&h.boot, &h.rom, h.pending).is_err());
}

pub(super) fn contract() {
    let mut h = Harness::new();
    h.control(0x11);
    let request = request(0x06000008, Width::Long, None);
    assert!(matches!(h.access(request, false), Reply::Pending { .. }));
    paired(&h, request);
    assert!(matches!(h.access(request, true), Reply::Pending { .. }));
    std::sync::Arc::make_mut(&mut h.ram)[12..16].fill(0xee);
    paired(&h, request);
    let mut bad = h.cache.clone();
    bad.fill.as_mut().unwrap().count = 4;
    reject(&h, bad);
    let mut bad = h.cache.clone();
    bad.fill.as_mut().unwrap().way = 0;
    reject(&h, bad);
    let mut bad = h.cache.clone();
    bad.fill.as_mut().unwrap().data[8] = 1;
    reject(&h, bad);
    let mut bad = h.cache.clone();
    bad.external.as_mut().unwrap().address ^= 4;
    reject(&h, bad);
    let mut bad = h.cache.clone();
    bad.external = None;
    reject(&h, bad);
    let mut bad = h.cache.clone();
    bad.ccr |= 0x20;
    reject(&h, bad);
    let mut bad = h.cache.clone();
    bad.known = false;
    reject(&h, bad);
    for _ in 0..2 {
        assert!(matches!(h.access(request, true), Reply::Pending { .. }));
        paired(&h, request);
    }
    assert_eq!(h.access(request, true), Reply::Ready(0x08090a0b));
    assert_eq!(
        &h.cache.sets[0].lines[3].unwrap().data[12..],
        &[12, 13, 14, 15]
    );
    h.cache.validate(&h.boot, &h.rom, None).unwrap();
    let mut bad = h.cache.clone();
    bad.sets[0].lru = 8;
    reject(&h, bad);
    let mut bad = h.cache.clone();
    bad.sets[0].lines[0] = bad.sets[0].lines[3];
    reject(&h, bad);
    let mut bad = h.cache.clone();
    bad.sets[0].lines[0] = Some(Line {
        tag: 0x02000000,
        data: [0; 16],
    });
    reject(&h, bad);
    let mut bad = h.cache.clone();
    bad.external = Some(request);
    reject(&h, bad);
    let mut model = InstructionModel::new(
        vec![0; 16],
        vec![0; 16],
        vec![0; memory::SDRAM_BYTES],
        [0; 16],
    )
    .unwrap();
    let legacy = model.encode_state().unwrap();
    model.enable_cache().unwrap();
    let before = model.clone();
    assert!(model.enable_cache().is_err());
    assert_eq!(model, before);
    assert!(model.decode_state(&legacy).is_err());
    assert_eq!(model, before);
    let cached = model.encode_state().unwrap();
    let mut absent = InstructionModel::new(
        vec![0; 16],
        vec![0; 16],
        vec![0; memory::SDRAM_BYTES],
        [0; 16],
    )
    .unwrap();
    let old = absent.clone();
    assert!(absent.decode_state(&cached).is_err());
    assert_eq!(absent, old);
    absent.advance(Processor::Master, false).unwrap();
    let busy = absent.clone();
    assert!(absent.enable_cache().is_err());
    assert_eq!(absent, busy);
    assert!(model.bind_cartridge(vec![0; 16].into()).is_err());
    assert_eq!(model, before);
}
