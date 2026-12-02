use super::*;
use crate::x32::{ActiveVideoConfig, BlankVideoConfig, BlankVideoPolicy};
use sha2::{Digest, Sha256};

fn request(address: u32, width: Width) -> Request {
    Request {
        address,
        width,
        kind: AccessKind::Data,
        write: None,
    }
}

fn fresh_video() -> Video {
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
    for bank in [1_u8, 0] {
        video
            .access(
                Side::Main,
                Request {
                    write: Some(u32::from(1 - bank)),
                    ..request(0xa1518b, Width::Byte)
                },
            )
            .unwrap();
        for word in 0..8 {
            video
                .access(
                    Side::Main,
                    Request {
                        write: Some(0x8100 + u32::from(bank) * 0x1000 + word),
                        ..request(0x840000 + word * 2, Width::Word)
                    },
                )
                .unwrap();
        }
    }
    video
        .access(
            Side::Main,
            Request {
                write: Some(0),
                ..request(0xa1518b, Width::Byte)
            },
        )
        .unwrap();
    video.set_fm(true).unwrap();
    video
}

fn roundtrip(caches: &mut [Cache; 2], video: &Video, digest: &mut Sha256) {
    for (i, cache) in caches.iter().enumerate() {
        cache.validate(&[0; 256], &[0; 256], None).unwrap();
        cache
            .validate_framebuffer_owner(Some(video), i, cache.framebuffer.map(|read| read.request))
            .unwrap();
    }
    let mut writer = StateWriter::new();
    for cache in caches.iter() {
        cache.write_state(&mut writer);
    }
    write_framebuffer_state(caches, &mut writer);
    let bytes = writer.into_bytes();
    let mut reader = StateReader::new(&bytes);
    let mut restored = [
        Cache::read_state(&mut reader).unwrap(),
        Cache::read_state(&mut reader).unwrap(),
    ];
    if !reader.is_exhausted() {
        read_framebuffer_state(&mut restored, &mut reader).unwrap();
    }
    assert!(reader.is_exhausted());
    assert_eq!(*caches, restored);
    *caches = restored;
    digest.update(bytes);
}

fn service(
    caches: &mut [Cache; 2],
    video: &mut Video,
    role: usize,
    req: Request,
    grant: bool,
) -> (Reply<BusError>, bool) {
    let mut granted = grant;
    let result = caches[role].read_framebuffer(video, req, &mut granted, video.pending[role]);
    match result {
        Reply::Ready(_) => video.pending[role] = false,
        Reply::Pending { .. } => video.pending[role] = true,
        Reply::Fault(_) => {}
    }
    (result, granted)
}

fn expected(offset: usize, width: Width) -> u32 {
    let data: Vec<u8> = (0..8_u16)
        .flat_map(|word| (0x9100 + word).to_be_bytes())
        .collect();
    memory::read(&data, offset, width)
}

pub(in crate::x32) fn contract(digest: &mut Sha256) {
    for role in 0..2 {
        for control in [0x10, 0x15, 0x11] {
            for width in [Width::Byte, Width::Word, Width::Long] {
                for offset in (0..16_u32).step_by(width.bytes() as usize) {
                    let req = request(0x04000000 + offset, width);
                    let mut caches = [Cache::default(), Cache::default()];
                    caches[role].control(control).unwrap();
                    let peer = caches[1 - role].clone();
                    let mut video = fresh_video();
                    assert!(matches!(
                        service(&mut caches, &mut video, role, req, false).0,
                        Reply::Pending {
                            token: 1,
                            wait_ticks: 0
                        }
                    ));
                    assert_eq!(caches[role].framebuffer.unwrap().bank, None);
                    let before = caches[role].clone();
                    assert_eq!(
                        caches[role].control(0x11),
                        Err(BusError::InvalidContinuation)
                    );
                    assert_eq!(caches[role], before);
                    let total = if control == 0x11 {
                        8
                    } else if width == Width::Long {
                        2
                    } else {
                        1
                    };
                    for beat in 0..total {
                        roundtrip(&mut caches, &video, digest);
                        let before = caches.clone();
                        let old_video = video.clone();
                        assert!(matches!(
                            service(&mut caches, &mut video, role, req, false).0,
                            Reply::Pending {
                                token: 1,
                                wait_ticks: 0
                            }
                        ));
                        assert_eq!(caches, before);
                        assert_eq!(video, old_video);
                        let read = caches[role].framebuffer.unwrap();
                        let word = read.word(read.count);
                        let (reply, grant) = service(&mut caches, &mut video, role, req, true);
                        assert!(!grant);
                        if beat + 1 == total {
                            assert_eq!(reply, Reply::Ready(expected(offset as usize, width)));
                        } else {
                            assert!(matches!(
                                reply,
                                Reply::Pending {
                                    token: 1,
                                    wait_ticks: 0
                                }
                            ));
                            let read = caches[role].framebuffer.unwrap();
                            assert_eq!(read.bank, Some(1));
                            assert_eq!(
                                &read.data[word * 2..word * 2 + 2],
                                &(0x9100 + word as u16).to_be_bytes()
                            );
                        }
                    }
                    assert_eq!(caches[1 - role], peer);
                    assert_eq!(caches[role].hit(req.address).is_some(), control == 0x11);
                    roundtrip(&mut caches, &video, digest);
                    if control == 0x11 {
                        video.set_fm(false).unwrap();
                        let before = caches.clone();
                        assert_eq!(
                            service(&mut caches, &mut video, role, req, true),
                            (Reply::Ready(expected(offset as usize, width)), true)
                        );
                        assert_eq!(caches, before);
                        assert_eq!(
                            caches[role].preflight_video_write(Request {
                                write: Some(0),
                                ..req
                            }),
                            Ok(())
                        );
                        let through = Request {
                            address: req.address + 0x20000000,
                            write: Some(0),
                            ..req
                        };
                        assert_eq!(caches[role].preflight_video_write(through), Ok(()));
                    }
                }
            }
        }
    }
    bank_and_negatives(digest);
    let mut caches = [Cache::default(), Cache::default()];
    for cache in &mut caches {
        cache.control(0x11).unwrap();
    }
    let mut video = fresh_video();
    let requests = [
        request(0x04000000, Width::Byte),
        request(0x0400000c, Width::Long),
    ];
    for (role, req) in requests.into_iter().enumerate() {
        service(&mut caches, &mut video, role, req, role == 0);
    }
    assert_eq!(caches[0].framebuffer.unwrap().count, 1);
    assert_eq!(caches[1].framebuffer.unwrap().count, 0);
    roundtrip(&mut caches, &video, digest);
    for role in 0..2 {
        while caches[role].framebuffer.is_some() {
            service(&mut caches, &mut video, role, requests[role], true);
        }
    }
    roundtrip(&mut caches, &video, digest);
}

fn bank_and_negatives(digest: &mut Sha256) {
    let req = request(0x0400000c, Width::Long);
    let mut caches = [Cache::default(), Cache::default()];
    caches[0].control(0x11).unwrap();
    let mut video = fresh_video();
    service(&mut caches, &mut video, 0, req, false);
    video
        .access(
            Side::Sh2,
            Request {
                write: Some(1),
                ..request(0x2000410b, Width::Byte)
            },
        )
        .unwrap();
    assert!(matches!(
        service(&mut caches, &mut video, 0, req, true).0,
        Reply::Pending { .. }
    ));
    assert_eq!(caches[0].framebuffer.unwrap().bank, Some(0));
    video
        .access(
            Side::Sh2,
            Request {
                write: Some(0),
                ..request(0x2000410b, Width::Byte)
            },
        )
        .unwrap();
    for _ in 1..8 {
        service(&mut caches, &mut video, 0, req, true);
    }
    assert_eq!(
        service(&mut caches, &mut video, 0, req, false),
        (Reply::Ready(0x81068107), false)
    );
    assert_eq!(
        video
            .read(Side::Sh2, request(0x2400000c, Width::Word))
            .unwrap(),
        0x9106
    );
    let before = caches.clone();
    for bad in [
        request(0x04020000, Width::Byte),
        request(0x04000001, Width::Word),
        Request {
            kind: AccessKind::Fetch,
            ..req
        },
    ] {
        assert_eq!(
            service(&mut caches, &mut video, 0, bad, true),
            (Reply::Fault(BusError::VideoUnavailable), true)
        );
        assert_eq!(caches, before);
    }
    let miss = request(0x04000020, Width::Word);
    video
        .access(
            Side::Sh2,
            Request {
                write: Some(0),
                ..request(0x20004104, Width::Word)
            },
        )
        .unwrap();
    video
        .access(
            Side::Sh2,
            Request {
                write: Some(0),
                ..request(0x20004106, Width::Word)
            },
        )
        .unwrap();
    video
        .access(
            Side::Sh2,
            Request {
                write: Some(0x1234),
                ..request(0x20004108, Width::Word)
            },
        )
        .unwrap();
    assert_eq!(
        service(&mut caches, &mut video, 0, miss, true),
        (Reply::Fault(BusError::VideoBusy), true)
    );
    assert_eq!(caches, before);
    assert_eq!(
        service(&mut caches, &mut video, 0, req, true),
        (Reply::Ready(0x81068107), true)
    );
    let mut writer = StateWriter::new();
    write_framebuffer_state(&caches, &mut writer);
    assert!(writer.into_bytes().is_empty());
    caches[0]
        .validate_framebuffer_owner(None, 0, None)
        .unwrap_err();
    digest.update(caches[0].sets[index(req.address)].lines[3].unwrap().data);
    let mut idle = Cache::default();
    let mut denied = fresh_video();
    denied.set_fm(false).unwrap();
    let before = idle.clone();
    assert_eq!(
        idle.read_framebuffer(&denied, req, &mut true, false),
        Reply::Fault(BusError::VideoUnavailable)
    );
    assert_eq!(idle, before);
    denied.set_fm(true).unwrap();
    for pending in [false, true] {
        let mut cache = Cache::default();
        let external = request(0x26000000, Width::Long);
        if pending {
            cache.fill = Some(Fill {
                request: request(0x06000000, Width::Long),
                way: 3,
                count: 0,
                data: [0; 16],
            });
        } else {
            cache.external = Some(external);
        }
        let before = cache.clone();
        assert_eq!(
            cache.read_framebuffer(&denied, req, &mut true, false),
            Reply::Fault(BusError::CacheLineUnavailable(req.address))
        );
        assert_eq!(cache, before);
    }
}

pub(in crate::x32) fn write_contract(digest: &mut Sha256) {
    for control in [0, 1, 5] {
        for alias in [0x04000000, 0x24000000] {
            let mut cache = Cache::default();
            cache.control(0x10 | control).unwrap();
            let addr = 0x04000000;
            cache.sets[index(addr)].lines[3] = Some(Line {
                tag: tag(addr),
                data: [0xab; 16],
            });
            cache.sets[index(addr)].lru = touch(touch(0, 3), 0);
            let before = cache.clone();
            let operation = Request {
                write: Some(0x0012),
                ..request(alias + 2, Width::Word)
            };
            assert_eq!(cache.preflight_video_write(operation), Ok(()));
            assert_eq!(cache, before);
            cache.complete_video_write(operation);
            let set = &cache.sets[index(addr)];
            let line = set.lines[3].unwrap();
            if control == 0 {
                assert_eq!(cache, before);
            } else {
                assert_ne!(set.lru, before.sets[index(addr)].lru);
                assert_eq!(set.lru, touch(before.sets[index(addr)].lru, 3));
                assert_eq!(
                    &line.data[2..4],
                    if alias < 0x20000000 {
                        &[0, 0x12]
                    } else {
                        &[0xab; 2]
                    }
                );
                assert_eq!(&line.data[..2], &[0xab; 2]);
                assert_eq!(&line.data[4..], &[0xab; 12]);
            }
            digest.update(line.data);
            digest.update([set.lru]);
            let miss = Request {
                address: alias + 0x400,
                ..operation
            };
            let before = cache.clone();
            cache.complete_video_write(miss);
            assert_eq!(cache, before);
            let overwrite = Request {
                address: alias + 0x20000,
                ..operation
            };
            cache.complete_video_write(overwrite);
            assert_eq!(cache, before);
            cache.sets[index(addr)].lines[3] = Some(Line {
                tag: tag(overwrite.address),
                data: [0xab; 16],
            });
            if control != 0 {
                assert_eq!(
                    cache.preflight_video_write(overwrite),
                    Err(BusError::CacheLineUnavailable(overwrite.address))
                );
            }
        }
    }
}

pub(in crate::x32) fn age_write_line(cache: &mut Cache, address: u32) {
    let way = cache.hit(address).unwrap();
    let set = &mut cache.sets[index(address)];
    let after = touch(set.lru, (way + 1) & 3);
    assert_ne!(touch(after, way), after);
    set.lru = after;
}
