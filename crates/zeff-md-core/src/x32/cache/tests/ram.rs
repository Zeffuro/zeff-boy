use super::*;
use sha2::{Digest, Sha256};
use std::sync::Arc;
use zeff_emu_common::save_state::StateWriter;

mod owner;

const BASE: u32 = 0xc0000000;
fn snapshot(h: &Harness, digest: &mut Sha256) {
    h.cache.validate(&h.boot, &h.rom, h.pending).unwrap();
    let mut writer = StateWriter::new();
    h.cache.write_state(&mut writer);
    super::super::ram::write_ram_state(&[h.cache.clone(), Cache::default()], &mut writer);
    digest.update(writer.into_bytes());
}
fn direct(h: &mut Harness, offset: u32, width: Width, write: Option<u32>) -> Reply<BusError> {
    h.access(request(BASE + offset, width, write), false)
}
fn initialized() -> Harness {
    let mut h = Harness::new();
    assert_eq!(h.control(0x19), Reply::Ready(0));
    h
}
fn registers(digest: &mut Sha256) {
    let mut h = initialized();
    let initial = h.clone();
    assert_eq!(
        direct(&mut h, 0, Width::Long, None),
        Reply::Fault(BusError::UnmodeledAddress(BASE))
    );
    assert_eq!(h.cache, initial.cache);
    assert!(h.cache.ram.is_none());
    assert_eq!(direct(&mut h, 0, Width::Byte, Some(0x12)), Reply::Ready(0));
    let shared = h.clone();
    assert_eq!(
        direct(&mut h, 0, Width::Long, None),
        Reply::Fault(BusError::CacheRamUninitialized(BASE + 1))
    );
    assert!(Arc::ptr_eq(
        h.cache.ram.as_ref().unwrap(),
        shared.cache.ram.as_ref().unwrap()
    ));
    for req in [
        request(BASE + 1, Width::Word, Some(1)),
        request(BASE + 2, Width::Long, Some(1)),
        request(BASE + 0x800, Width::Byte, Some(1)),
        request(BASE + 0x1000, Width::Long, Some(1)),
        request(0xe0000000, Width::Long, Some(1)),
        Request {
            kind: AccessKind::Vector,
            ..request(BASE, Width::Long, Some(1))
        },
        Request {
            kind: AccessKind::ResetVector,
            ..request(BASE, Width::Long, None)
        },
        Request {
            kind: AccessKind::Fetch,
            ..request(BASE, Width::Byte, None)
        },
        Request {
            kind: AccessKind::Fetch,
            ..request(BASE, Width::Word, Some(1))
        },
    ] {
        let before = h.cache.clone();
        assert!(matches!(h.access(req, true), Reply::Fault(_)));
        assert_eq!(h.cache, before);
        assert!(Arc::ptr_eq(
            h.cache.ram.as_ref().unwrap(),
            shared.cache.ram.as_ref().unwrap()
        ));
    }
    assert_eq!(
        direct(&mut h, 2, Width::Word, Some(0xabcd)),
        Reply::Ready(0)
    );
    assert!(!Arc::ptr_eq(
        h.cache.ram.as_ref().unwrap(),
        shared.cache.ram.as_ref().unwrap()
    ));
    assert_eq!(direct(&mut h, 1, Width::Byte, Some(0x34)), Reply::Ready(0));
    assert_eq!(
        direct(&mut h, 0, Width::Long, None),
        Reply::Ready(0x1234abcd)
    );
    assert_eq!(
        h.access(
            Request {
                kind: AccessKind::Fetch,
                ..request(BASE, Width::Word, None)
            },
            false
        ),
        Reply::Ready(0x1234)
    );
    assert_eq!(
        h.access(
            Request {
                kind: AccessKind::Stack,
                ..request(BASE + 0x7fc, Width::Long, Some(0x55aa7788))
            },
            false
        ),
        Reply::Ready(0)
    );
    assert_eq!(direct(&mut h, 0x7ff, Width::Byte, None), Reply::Ready(0x88));
    assert_eq!(
        direct(&mut h, 0x7fe, Width::Word, Some(0x1234)),
        Reply::Ready(0)
    );
    assert_eq!(
        direct(&mut h, 0x7fc, Width::Long, None),
        Reply::Ready(0x55aa1234)
    );
    snapshot(&h, digest);
    let mut disabled = h.clone();
    disabled.run(request(0x06000000, Width::Long, None));
    let mut expected = disabled.cache.clone();
    expected.ccr = 0;
    assert_eq!(disabled.control(0), Reply::Ready(0));
    assert_eq!(disabled.cache, expected);
    assert_eq!(disabled.control(0x19), Reply::Ready(0));
    assert_eq!(
        direct(&mut disabled, 0, Width::Long, None),
        Reply::Ready(0x1234abcd)
    );
    let retained = h.cache.ram.clone().unwrap();
    assert_eq!(h.control(8), Reply::Ready(0));
    assert_eq!(h.control(0x18), Reply::Ready(0));
    assert_eq!(
        direct(&mut h, 0, Width::Long, None),
        Reply::Ready(0x1234abcd)
    );
    assert_eq!(h.control(0), Reply::Ready(0));
    let before = h.cache.clone();
    assert_eq!(
        direct(&mut h, 0, Width::Long, Some(0)),
        Reply::Fault(BusError::UnmodeledAddress(BASE))
    );
    assert_eq!(h.cache, before);
    assert_eq!(h.control(0x19), Reply::Ready(0));
    assert_eq!(
        direct(&mut h, 0, Width::Long, None),
        Reply::Ready(0x1234abcd)
    );
    assert!(Arc::ptr_eq(h.cache.ram.as_ref().unwrap(), &retained));
    snapshot(&h, digest);
}

fn coupling(digest: &mut Sha256) {
    let mut h = initialized();
    direct(&mut h, 0, Width::Byte, Some(0x77));
    h.control(0x11);
    for i in 0..4 {
        h.run(request(0x06000000 + i * 0x400, Width::Long, None));
    }
    h.cache.validate(&h.boot, &h.rom, None).unwrap();
    let mut retained = h.clone();
    retained.control(0);
    retained.control(8);
    let before = retained.cache.clone();
    assert!(matches!(
        direct(&mut retained, 0, Width::Long, None),
        Reply::Fault(_)
    ));
    assert_eq!(retained.cache, before);
    retained.control(0x18);
    assert_eq!(
        direct(&mut retained, 0, Width::Long, None),
        Reply::Ready(0x00010203)
    );
    let before = h.cache.clone();
    assert!(matches!(
        direct(&mut h, 0, Width::Long, None),
        Reply::Fault(_)
    ));
    assert_eq!(h.cache, before);
    h.run(request(0x06000c00, Width::Long, Some(0xaabbccdd)));
    h.cache.validate(&h.boot, &h.rom, None).unwrap();
    h.control(0x19);
    assert_eq!(
        direct(&mut h, 0, Width::Long, None),
        Reply::Ready(0xaabbccdd)
    );
    assert_eq!(
        direct(&mut h, 0x400, Width::Long, None),
        Reply::Ready(0x00010203)
    );
    snapshot(&h, digest);
    h.control(0x11);
    for i in 0..4 {
        h.run(request(0x06001000 + i * 0x400, Width::Long, None));
    }
    h.control(0x19);
    assert_eq!(
        direct(&mut h, 0, Width::Long, None),
        Reply::Ready(0x00010203)
    );
    snapshot(&h, digest);
    let mut unowned = Harness::new();
    unowned.control(0x11);
    for i in 0..4 {
        unowned.run(request(0x06000000 + i * 0x400, Width::Long, None));
    }
    unowned.control(0);
    unowned.control(8);
    let before = unowned.cache.clone();
    assert!(matches!(
        direct(&mut unowned, 0, Width::Long, Some(1)),
        Reply::Fault(_)
    ));
    assert_eq!(unowned.cache, before);
    assert!(unowned.cache.ram.is_none());
    unowned.control(0x18);
    assert_eq!(
        direct(&mut unowned, 0, Width::Long, Some(1)),
        Reply::Ready(0)
    );
}

fn frame_copy(
    cache: &Cache,
    video: &crate::x32::video::Video,
    req: Request,
    digest: &mut Sha256,
) -> Cache {
    use zeff_emu_common::save_state::StateReader;
    cache
        .validate_framebuffer_owner(Some(video), 0, Some(req))
        .unwrap();
    let mut writer = StateWriter::new();
    cache.write_state(&mut writer);
    let pair = [cache.clone(), Cache::default()];
    super::super::framebuffer::write_framebuffer_state(&pair, &mut writer);
    super::super::ram::write_ram_state(&pair, &mut writer);
    let bytes = writer.into_bytes();
    digest.update(&bytes);
    let mut reader = StateReader::new(&bytes);
    let mut pair = [Cache::read_state(&mut reader).unwrap(), Cache::default()];
    super::super::framebuffer::read_framebuffer_state(&mut pair, &mut reader).unwrap();
    super::super::ram::read_ram_state(&mut pair, &mut reader).unwrap();
    assert!(reader.is_exhausted());
    assert_eq!(&pair[0], cache);
    pair[0]
        .validate_framebuffer_owner(Some(video), 0, Some(req))
        .unwrap();
    pair[0].validate_ram().unwrap();
    pair[0].clone()
}

fn framebuffer(digest: &mut Sha256) {
    use crate::x32::{
        ActiveVideoConfig, BlankVideoConfig, BlankVideoPolicy,
        video::{Side, Video},
    };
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
    let mut h = initialized();
    direct(&mut h, 0, Width::Long, Some(0x11223344));
    h.control(0x11);
    for i in 0..4 {
        let req = request(0x04000000 + i * 0x400, Width::Long, None);
        let shared = h.cache.ram.clone().unwrap();
        let mut granted = false;
        video.pending[0] = true;
        let mut copy: Option<Cache> = None;
        assert!(matches!(
            h.cache.read_framebuffer(&video, req, &mut granted, false),
            Reply::Pending { .. }
        ));
        for count in 0..8 {
            granted = true;
            let result = h.cache.read_framebuffer(&video, req, &mut granted, true);
            if let Some(other) = &mut copy {
                let mut other_grant = true;
                assert_eq!(
                    result,
                    other.read_framebuffer(&video, req, &mut other_grant, true)
                );
                assert!(!other_grant);
                assert_eq!(&h.cache, other);
            }
            if i == 2 && count == 3 {
                copy = Some(frame_copy(&h.cache, &video, req, digest));
            }
            assert!(!granted);
            if count < 7 {
                assert!(matches!(result, Reply::Pending { .. }));
                assert!(Arc::ptr_eq(h.cache.ram.as_ref().unwrap(), &shared));
            } else {
                assert_eq!(result, Reply::Ready(0));
                assert_eq!(Arc::ptr_eq(h.cache.ram.as_ref().unwrap(), &shared), i < 2);
            }
        }
        video.pending[0] = false;
    }
    let req = request(0x04000c00, Width::Word, Some(0xdead));
    h.cache.preflight_video_write(req).unwrap();
    video.access(Side::Sh2, req).unwrap();
    h.cache.complete_video_write(req);
    let shared = h.cache.ram.clone().unwrap();
    let through = Request {
        address: 0x24000c00,
        write: Some(0xbeef),
        ..req
    };
    h.cache.preflight_video_write(through).unwrap();
    video.access(Side::Sh2, through).unwrap();
    h.cache.complete_video_write(through);
    assert!(Arc::ptr_eq(h.cache.ram.as_ref().unwrap(), &shared));
    h.cache.validate(&h.boot, &h.rom, None).unwrap();
    h.control(0x19);
    assert_eq!(direct(&mut h, 0, Width::Word, None), Reply::Ready(0xdead));
    assert_eq!(direct(&mut h, 0x400, Width::Long, None), Reply::Ready(0));
    snapshot(&h, digest);
}

pub(super) fn contract() {
    let mut digest = Sha256::new();
    registers(&mut digest);
    coupling(&mut digest);
    framebuffer(&mut digest);
    owner::contract(&mut digest);
    let receipt = digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    #[cfg(not(target_arch = "wasm32"))]
    println!("X32_455_CACHE_RAM={receipt}");
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_test::console_log!("X32_455_CACHE_RAM={receipt}");
}
