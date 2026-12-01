use super::*;
use sha2::{Digest, Sha256};
use zeff_emu_common::save_state::{StateReader, StateWriter};

fn restored(h: &Harness, digest: &mut Sha256) -> Harness {
    h.cache.validate(&h.boot, &h.rom, h.pending).unwrap();
    let mut writer = StateWriter::new();
    h.cache.write_state(&mut writer);
    let bytes = writer.into_bytes();
    digest.update(&bytes);
    let mut reader = StateReader::new(&bytes);
    let mut copy = h.clone();
    copy.cache = Cache::read_state(&mut reader).unwrap();
    assert!(reader.is_exhausted());
    copy.cache
        .validate(&copy.boot, &copy.rom, copy.pending)
        .unwrap();
    assert_eq!(h.cache, copy.cache);
    copy
}

fn frame_copy(
    cache: &Cache,
    video: &crate::x32::video::Video,
    req: Request,
    digest: &mut Sha256,
) -> Cache {
    cache
        .validate_framebuffer_owner(Some(video), 0, Some(req))
        .unwrap();
    let mut writer = StateWriter::new();
    cache.write_state(&mut writer);
    let tail = writer.into_bytes();
    let mut writer = StateWriter::new();
    writer.write_bytes(&tail);
    framebuffer::write_framebuffer_state(&[cache.clone(), Cache::default()], &mut writer);
    let bytes = writer.into_bytes();
    digest.update(&bytes);
    let decode = |bytes: &[u8]| {
        let mut reader = StateReader::new(bytes);
        let mut caches = [Cache::read_state(&mut reader).unwrap(), Cache::default()];
        framebuffer::read_framebuffer_state(&mut caches, &mut reader).unwrap();
        assert!(reader.is_exhausted());
        caches[0].clone()
    };
    let copy = decode(&bytes);
    assert_eq!(cache, &copy);
    copy.validate_framebuffer_owner(Some(video), 0, Some(req))
        .unwrap();
    for way in [0, 1] {
        let mut bad = bytes.clone();
        bad[tail.len() + 15] = way;
        assert!(
            decode(&bad)
                .validate_framebuffer_owner(Some(video), 0, Some(req))
                .is_err()
        );
    }
    copy
}

fn framebuffer(digest: &mut Sha256) {
    use crate::x32::{ActiveVideoConfig, BlankVideoConfig, BlankVideoPolicy, video::Video};
    let mut video = Video::new(
        BlankVideoConfig {
            policy: BlankVideoPolicy::FunctionalPeerIndependentSevenPlusThreeWordsNextAddress,
            unused_main_upper: 0,
            unused_bitmap_upper: 0,
            unused_frame_lower: 0,
        },
        false,
    )
    .unwrap();
    video
        .enable_active(ActiveVideoConfig {
            unused_bitmap_lower: 0,
            unused_frame_upper: 0,
            undefined_irq_clear_word: 0,
        })
        .unwrap();
    video.set_fm(true).unwrap();
    let mut h = Harness::new();
    h.control(0x19);
    for (i, way) in [3, 2, 3].into_iter().enumerate() {
        let req = request(0x04000000 + i as u32 * 0x400, Width::Word, None);
        let mut granted = false;
        assert!(matches!(
            h.cache.read_framebuffer(&video, req, &mut granted, false),
            Reply::Pending { .. }
        ));
        video.pending[0] = true;
        let mut copy = frame_copy(&h.cache, &video, req, digest);
        for count in 0..8 {
            granted = true;
            let result = h.cache.read_framebuffer(&video, req, &mut granted, true);
            let mut other_grant = true;
            assert_eq!(
                result,
                copy.read_framebuffer(&video, req, &mut other_grant, true)
            );
            assert_eq!(h.cache, copy);
            assert!(!other_grant);
            assert!(!granted);
            if count == 7 {
                assert_eq!(result, Reply::Ready(0));
            } else {
                assert!(matches!(result, Reply::Pending { .. }));
            }
        }
        video.pending[0] = false;
        assert_eq!(h.cache.sets[0].lines[way].unwrap().tag, tag(req.address));
        assert!(h.cache.sets[0].lines[..2].iter().all(Option::is_none));
        restored(&h, digest);
    }
}

pub(super) fn contract() {
    let mut digest = Sha256::new();
    framebuffer(&mut digest);
    let mut active = Harness::new();
    assert_eq!(active.control(0x11), Reply::Ready(0));
    active.run(request(0x06000000, Width::Long, None));
    assert_eq!(active.control(0x19), Reply::Ready(0));
    assert_eq!(active.cache.ccr, 9);
    assert!(
        active
            .cache
            .sets
            .iter()
            .all(|s| s.lru == 0 && s.lines.iter().all(Option::is_none))
    );
    restored(&active, &mut digest);
    assert_eq!(
        active.control(1),
        Reply::Fault(BusError::CacheControlUnavailable)
    );
    assert_eq!(active.control(0x11), Reply::Ready(0));
    assert_eq!(active.cache.ccr, 1);
    restored(&active, &mut digest);
    let mut h = Harness::new();
    assert_eq!(h.control(8), Reply::Ready(0));
    assert_eq!(h.control(9), Reply::Fault(BusError::CacheNeedsPurge));
    assert_eq!(h.control(0x19), Reply::Ready(0));
    assert_eq!(h.cache.ccr, 9);
    for (i, way) in [3, 2, 3, 2].into_iter().enumerate() {
        let address = 0x06000000 + i as u32 * 0x400;
        assert_eq!(h.run(request(address, Width::Long, None)).1.len(), 4);
        assert_eq!(h.cache.sets[0].lines[way].unwrap().tag, tag(address));
        assert!(h.cache.sets[0].lines[..2].iter().all(Option::is_none));
        h = restored(&h, &mut digest);
    }
    let before = h.cache.clone();
    assert_eq!(
        h.control(0x17),
        Reply::Fault(BusError::CacheControlUnavailable)
    );
    assert_eq!(h.cache, before);
    assert_eq!(
        h.access(request(0xc0000000, Width::Long, None), false),
        Reply::Fault(BusError::UnmodeledAddress(0xc0000000))
    );
    assert_eq!(h.cache, before);

    assert_eq!(h.control(8), Reply::Ready(0));
    assert_eq!(h.control(0x11), Reply::Ready(0));
    for i in 0..4 {
        h.run(request(0x06000000 + i * 0x400, Width::Long, None));
    }
    let lines = h.cache.sets[0].lines;
    assert_eq!(h.control(0), Reply::Ready(0));
    assert_eq!(h.control(8), Reply::Ready(0));
    assert_eq!(h.cache.sets[0].lines, lines);
    assert_eq!(h.control(9), Reply::Ready(0));
    for i in 0..4 {
        assert!(
            h.run(request(0x06000000 + i * 0x400, Width::Long, None))
                .1
                .is_empty()
        );
    }
    let low = [h.cache.sets[0].lines[0], h.cache.sets[0].lines[1]];
    let miss = request(0x06002004, Width::Long, None);
    assert!(matches!(h.access(miss, false), Reply::Pending { .. }));
    for way in [0, 1] {
        let mut bad = h.cache.clone();
        bad.fill.as_mut().unwrap().way = way;
        assert!(bad.validate(&h.boot, &h.rom, h.pending).is_err());
    }
    let mut copy = restored(&h, &mut digest);
    for _ in 0..4 {
        assert_eq!(h.access(miss, true), copy.access(miss, true));
        assert_eq!(h.cache, copy.cache);
        h = restored(&h, &mut digest);
    }
    assert!(h.pending.is_none());
    assert_eq!([h.cache.sets[0].lines[0], h.cache.sets[0].lines[1]], low);
    assert_eq!(h.control(8), Reply::Ready(0));
    assert_eq!(h.control(0x19), Reply::Ready(0));
    assert!(
        h.cache
            .sets
            .iter()
            .all(|s| s.lru == 0 && s.lines.iter().all(Option::is_none))
    );
    restored(&h, &mut digest);
    let receipt = digest
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    #[cfg(not(target_arch = "wasm32"))]
    println!("X32_455_TWO_WAY={receipt}");
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_test::console_log!("X32_455_TWO_WAY={receipt}");
}
