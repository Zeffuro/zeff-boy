use super::*;
use sha2::{Digest, Sha256};
use zeff_emu_common::save_state::{StateReader, StateWriter};

fn request(address: u32, width: Width, write: Option<u32>) -> Request {
    Request {
        address,
        width,
        write,
        kind: AccessKind::Data,
    }
}
pub(super) fn fresh(pal: bool) -> Video {
    let mut v = Video::new(
        BlankVideoConfig {
            policy: BlankVideoPolicy::FunctionalPeerIndependentSevenPlusThreeWordsNextAddress,
            unused_main_upper: 0,
            unused_bitmap_upper: 0,
            unused_frame_lower: 0,
        },
        pal,
    )
    .unwrap();
    v.enable_active(Config {
        unused_bitmap_lower: 0x24,
        unused_frame_upper: 0x15,
        undefined_irq_clear_word: 0xa55a,
    })
    .unwrap();
    v
}
pub(super) fn restored(v: &Video, digest: &mut Sha256) -> Video {
    let mut w = StateWriter::new();
    v.write_state(&mut w);
    v.active.as_ref().unwrap().write_state(&mut w);
    let bytes = w.into_bytes();
    digest.update(&bytes);
    let mut r = StateReader::new(&bytes);
    let mut copy =
        Video::read_state_with_active(&mut r, v.config(), v.pal(), v.active_config()).unwrap();
    copy.active = Some(Box::new(
        Active::read_state(&mut r, v.active_config().unwrap(), v.pal()).unwrap(),
    ));
    assert!(r.is_exhausted());
    assert_eq!(copy, *v);
    copy
}
pub(in crate::x32) fn contract(digest: &mut Sha256) {
    blank_reset_backdrop();
    shift_readback();
    bitmap_fill_contract();
    frame_byte_contract();
    pixels::contract(digest);
    timing_tests::contract(digest);
    for (pal, height) in [(false, 224_u16), (true, 240)] {
        for mode in 1_u16..=3 {
            let mut v = fresh(pal);
            v.palette[0] = 0x1f;
            v.palette[1] = 0x3e0;
            Arc::make_mut(&mut v.banks[1])[..256].fill(0x1000);
            match mode {
                1 => Arc::make_mut(&mut v.banks[1])[0x1000..0x10a0].fill(0x0001),
                2 => Arc::make_mut(&mut v.banks[1])[0x1000..0x1140].fill(0x7c00),
                3 => {
                    Arc::make_mut(&mut v.banks[1])[0x1000] = 0xff00;
                    Arc::make_mut(&mut v.banks[1])[0x1001] = 0x3f01;
                }
                _ => unreachable!(),
            }
            let bitmap = u32::from(mode) | if pal { 0x40 } else { 0 };
            v.access(Side::Main, request(0xa15180, Width::Word, Some(bitmap)))
                .unwrap();
            v.advance_master(1000, true);
            v.access(Side::Main, request(0xa1518b, Width::Byte, Some(1)))
                .unwrap();
            assert_eq!(v.fs, 0);
            assert!(!v.active.as_ref().unwrap().available);
            let edge = u64::from(height) * timing::LINE + timing::VEDGE;
            v.advance_master(edge - 1, true);
            assert_eq!(v.fs, 0);
            v.advance_master(edge, true);
            assert_eq!(v.fs, 1);
            let period = u64::from(timing::lines(pal)) * timing::LINE;
            for row in 0..height {
                v.advance_master(period + u64::from(row) * timing::LINE + timing::LATCH, true);
                v.composite_row(
                    row,
                    1,
                    usize::from(height),
                    true,
                    (&[0; 320], &[false; 320]),
                );
            }
            let (rgba, actual_height, available, ready, count) = v.active_frame().unwrap();
            assert_eq!(
                (actual_height, available, ready, count),
                (usize::from(height), true, true, 1)
            );
            assert_eq!(
                &rgba[..4],
                if mode == 2 {
                    &[0, 0, 255, 255]
                } else {
                    &[255, 0, 0, 255]
                }
            );
            restored(&v, digest);
            v.clear_active_ready();
            assert!(!v.active_frame().unwrap().3);
        }
    }
    let read = request(0x20004018, Width::Word, None);
    let probe = fresh(false);
    assert_eq!(probe.clear_read_value(read), Some(0xa55a));
    for invalid in [
        Request {
            width: Width::Byte,
            ..read
        },
        Request {
            width: Width::Long,
            ..read
        },
        Request {
            kind: AccessKind::Fetch,
            ..read
        },
        Request {
            address: 0x4018,
            ..read
        },
        Request {
            write: Some(0),
            ..read
        },
    ] {
        assert_eq!(probe.clear_read_value(invalid), None);
    }
    let mut legacy = probe;
    legacy.active = None;
    assert_eq!(legacy.clear_read_value(read), None);
    let mut v = fresh(false);
    v.access(Side::Main, request(0xa15181, Width::Byte, Some(1)))
        .unwrap();
    assert!(v.palette_ready_at(0));
    v.advance_master(668, true);
    assert!(!v.palette_ready_at(1000));
    let before = v.clone();
    assert!(
        v.access(Side::Main, request(0xa15182, Width::Word, Some(2)))
            .is_err()
    );
    assert_eq!(v, before);
    v.advance_master(1000, true);
    assert!(
        v.active_read(Side::Main, request(0xa15200, Width::Word, None))
            .is_err()
    );
    assert_eq!(
        v.active_read(Side::Main, request(0xa1518a, Width::Byte, None))
            .unwrap()
            & 0xe0,
        0
    );
    v.advance_master(3420 + 24, true);
    assert!(v.palette_ready_at(v.master_clock().unwrap()));
    v.set_fm(true).unwrap();
    let long = request(0x24000000, Width::Long, Some(0x12345678));
    assert_eq!(v.active_beat(0, long), Ok(None));
    v.pending[0] = true;
    assert_eq!(&v.banks[1][..2], &[0x1234, 0]);
    let mut copy = restored(&v, digest);
    copy.validate_active_pending(0, Some(long)).unwrap();
    assert_eq!(copy.active_beat(0, long), Ok(Some(0)));
    copy.pending[0] = false;
    assert_eq!(&copy.banks[1][..2], &[0x1234, 0x5678]);
    copy.active_beat(1, request(0x24020000, Width::Long, Some(0x00ab00cd)))
        .unwrap();
    copy.active_beat(1, request(0x24020000, Width::Long, Some(0x00ab00cd)))
        .unwrap();
    assert_eq!(&copy.banks[1][..2], &[0x12ab, 0x56cd]);
    let mut bad = copy.clone();
    bad.active.as_mut().unwrap().latches[0]
        .as_mut()
        .unwrap()
        .bank = 2;
    assert!(bad.validate().is_err());
    let mut fill = fresh(false);
    fill.access(Side::Main, request(0xa15184, Width::Word, Some(255)))
        .unwrap();
    fill.access(Side::Main, request(0xa15188, Width::Word, Some(0x1234)))
        .unwrap();
    let palette = request(0xa15202, Width::Word, Some(0x3e0));
    assert!(fill.preflight(Side::Main, palette).is_ok());
    let before = fill.clone();
    assert_eq!(fill.access(Side::Main, palette), Err(BusError::VideoBusy));
    assert_eq!(fill, before);
    let mut fill = restored(&fill, digest);
    fill.advance(774);
    let mut fill = restored(&fill, digest);
    let before = fill.clone();
    assert_eq!(fill.access(Side::Main, palette), Err(BusError::VideoBusy));
    assert_eq!(fill, before);
    fill.advance(1);
    fill.access(Side::Main, palette).unwrap();
    assert_eq!(fill.palette[1], 0x3e0);
    restored(&fill, digest);
    let mut missing = fresh(false);
    missing.advance_master(262 * timing::LINE + 2 * timing::LINE, true);
    missing.composite_row(1, 1, 224, true, (&[0; 320], &[false; 320]));
    assert_eq!(missing.active_error(), Some(PresentationError::Skipped));
    let mut failed = fresh(false);
    failed.advance_master(262 * timing::LINE + 2 * timing::LINE, true);
    failed.invalidate_active_frame();
    failed.composite_row(1, 1, 224, true, (&[0; 320], &[false; 320]));
    assert_eq!(failed.active_error(), Some(PresentationError::BaseVideo));
    assert!(!failed.active_frame().unwrap().2);
    restored(&failed, digest);
}

fn blank_reset_backdrop() {
    let mut v = fresh(false);
    v.advance_master(timing::LATCH, false);
    let mut active = v.clone();
    active.composite_row(0, 0, 224, true, (&[0; 256], &[false; 320]));
    assert_eq!(active.active_error(), Some(PresentationError::Geometry));
    v.composite_row(0, 0, 224, false, (&[0x000e; 256], &[false; 320]));
    for row in 1..224 {
        v.advance_master(u64::from(row) * timing::LINE + timing::LATCH, false);
        v.composite_row(row, 0, 224, false, (&[0; 320], &[false; 320]));
    }
    let (frame, _, available, _, _) = v.active_frame().unwrap();
    assert!(available);
    assert!(
        frame[..320 * 4]
            .as_chunks::<4>()
            .0
            .iter()
            .all(|p| *p == [255, 0, 0, 255])
    );
}

fn shift_readback() {
    let mut v = fresh(false);
    for (side, address) in [(Side::Main, 0xa15182), (Side::Sh2, 0x20004102)] {
        v.set_fm(side == Side::Sh2).unwrap();
        for value in [0, 1] {
            v.access(side, request(address, Width::Word, Some(value)))
                .unwrap();
            let before = v.clone();
            assert_eq!(
                v.access(side, request(address, Width::Word, None)),
                Ok(value)
            );
            assert_eq!(v.access(side, request(address, Width::Byte, None)), Ok(0));
            assert_eq!(
                v.access(side, request(address + 1, Width::Byte, None)),
                Ok(value)
            );
            assert_eq!(v, before);
        }
    }
    assert_eq!(
        v.access(Side::Main, request(0xa15182, Width::Word, None)),
        Err(BusError::VideoUnavailable)
    );
}

fn frame_byte_contract() {
    let mut digest = Sha256::new();
    for (side, normal, overwrite) in [
        (Side::Main, 0x840000, 0x860000),
        (Side::Sh2, 0x24000000, 0x24020000),
        (Side::Sh2, 0x04000000, 0x04020000),
    ] {
        for bank in [0, 1] {
            let mut v = fresh(false);
            v.fs = 1 - bank;
            v.active.as_mut().unwrap().requested_bank = v.fs;
            v.set_fm(side == Side::Sh2).unwrap();
            Arc::make_mut(&mut v.banks[usize::from(bank)])[0] = 0xabcd;
            for lane in [0, 1] {
                let before = v.clone();
                let zero = request(overwrite + lane, Width::Byte, Some(0));
                assert_eq!(v.preflight(side, zero), Ok(()));
                assert_eq!(v.access(side, zero), Ok(0));
                assert_eq!(v, before);
                restored(&v, &mut digest);
                let normal_zero = request(normal + lane, Width::Byte, Some(0));
                assert_eq!(v.preflight(side, normal_zero), Ok(()));
                assert_eq!(v.access(side, normal_zero), Ok(0));
                assert_eq!(v, before);
                for address in [normal, overwrite] {
                    Arc::make_mut(&mut v.banks[usize::from(bank)])[0] = 0xabcd;
                    v.access(side, request(address + lane, Width::Byte, Some(0x7e)))
                        .unwrap();
                    assert_eq!(
                        v.banks[usize::from(bank)][0],
                        if lane == 0 { 0x7ecd } else { 0xab7e }
                    );
                }
                Arc::make_mut(&mut v.banks[usize::from(bank)])[0] = 0xabcd;
            }
            v.access(side, request(normal, Width::Word, Some(0)))
                .unwrap();
            assert_eq!(v.banks[usize::from(bank)][0], 0);
            Arc::make_mut(&mut v.banks[usize::from(bank)])[0] = 0xabcd;
            v.access(side, request(overwrite, Width::Word, Some(0)))
                .unwrap();
            assert_eq!(v.banks[usize::from(bank)][0], 0xabcd);
            v.access(side, request(overwrite, Width::Word, Some(0x00ef)))
                .unwrap();
            assert_eq!(v.banks[usize::from(bank)][0], 0xabef);
            v.access(side, request(normal, Width::Word, Some(0x00ef)))
                .unwrap();
            assert_eq!(v.banks[usize::from(bank)][0], 0x00ef);
            let before = v.clone();
            for invalid in [
                request(overwrite, Width::Byte, Some(256)),
                request(overwrite + 0x20000, Width::Byte, Some(0)),
                request(overwrite + 1, Width::Word, Some(0)),
                request(overwrite, Width::Byte, None),
                Request {
                    kind: AccessKind::Fetch,
                    ..request(overwrite, Width::Byte, Some(0))
                },
            ] {
                assert_eq!(v.access(side, invalid), Err(BusError::VideoUnavailable));
                assert_eq!(v, before);
            }
            v.set_fm(side != Side::Sh2).unwrap();
            let before = v.clone();
            for address in [normal, overwrite] {
                assert_eq!(
                    v.access(side, request(address, Width::Byte, Some(0))),
                    Ok(0)
                );
                assert_eq!(v, before);
            }
            restored(&v, &mut digest);
        }
    }
    let mut v = fresh(false);
    v.access(Side::Main, request(0xa15188, Width::Word, Some(0x1234)))
        .unwrap();
    let before = v.clone();
    for address in [0x840000, 0x860000] {
        assert_eq!(
            v.access(Side::Main, request(address, Width::Byte, Some(0))),
            Err(BusError::VideoBusy)
        );
        assert_eq!(v, before);
    }
    restored(&v, &mut digest);
    let receipt = digest
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    #[cfg(not(target_arch = "wasm32"))]
    println!("X32_449_FRAME_BYTE={receipt}");
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_test::console_log!("X32_449_FRAME_BYTE={receipt}");
}

fn bitmap_fill_contract() {
    let mut digest = Sha256::new();
    for (side, base, framebuffer, palette) in [
        (Side::Main, 0xa15180, 0x840000, 0xa15200),
        (Side::Sh2, 0x20004100, 0x24000000, 0x20004200),
    ] {
        for bank in [0, 1] {
            for elapsed in [0, 18] {
                for (lane, width, value, bitmap) in [
                    (1, Width::Byte, 0, 0),
                    (0, Width::Word, 3, 3),
                    (0, Width::Byte, 0x80, 2),
                ] {
                    let mut v = fresh(false);
                    v.fs = 1 - bank;
                    v.active.as_mut().unwrap().requested_bank = v.fs;
                    v.set_fm(side == Side::Sh2).unwrap();
                    v.access(side, request(base, Width::Word, Some(2))).unwrap();
                    v.advance_master(1000, true);
                    v.access(side, request(base + 4, Width::Word, Some(3)))
                        .unwrap();
                    v.access(side, request(base + 6, Width::Word, Some(0x20fe)))
                        .unwrap();
                    let start_read = request(base + 6, Width::Word, None);
                    assert_eq!(v.read(side, start_read), Ok(0x20fe));
                    v.access(side, request(base + 8, Width::Word, Some(0xa55a)))
                        .unwrap();
                    v.advance(elapsed);
                    let before = v.clone();
                    for blocked in [
                        request(base + 2, Width::Word, Some(0)),
                        request(base + 4, Width::Word, Some(0)),
                        request(base + 6, Width::Word, Some(0)),
                        start_read,
                        request(base + 8, Width::Word, Some(0)),
                        request(base + 10, Width::Word, Some(u32::from(v.fs))),
                        request(base + 11, Width::Byte, Some(u32::from(1 - v.fs))),
                        request(framebuffer, Width::Word, Some(0)),
                        request(framebuffer, Width::Byte, Some(0)),
                        request(framebuffer, Width::Word, None),
                        request(palette, Width::Word, Some(0)),
                    ] {
                        assert_eq!(v.access(side, blocked), Err(BusError::VideoBusy));
                        assert_eq!(v, before);
                    }
                    assert_eq!(v.set_fm(side != Side::Sh2), Err(BusError::VideoBusy));
                    assert_eq!(v, before);
                    for invalid in [
                        request(base, Width::Word, Some(0x40)),
                        request(base + 1, Width::Byte, Some(0x20)),
                        request(base + 1, Width::Word, Some(0)),
                        request(base, Width::Long, Some(0)),
                        Request {
                            kind: AccessKind::Fetch,
                            ..request(base + 1, Width::Byte, Some(0))
                        },
                    ] {
                        assert_eq!(v.access(side, invalid), Err(BusError::VideoUnavailable));
                        assert_eq!(v, before);
                    }
                    let (other, other_base) = if side == Side::Main {
                        (Side::Sh2, 0x20004100)
                    } else {
                        (Side::Main, 0xa15180)
                    };
                    assert_eq!(
                        v.access(other, request(other_base + 1, Width::Byte, Some(0))),
                        Ok(0)
                    );
                    assert_eq!(v, before);
                    assert_eq!(
                        v.read(other, request(other_base + 1, Width::Byte, None)),
                        Err(BusError::VideoUnavailable)
                    );
                    assert_eq!(v, before);
                    let write = request(base + lane, width, Some(value));
                    assert_eq!(v.preflight(side, write), Ok(()));
                    assert_eq!(v, before);
                    assert_eq!(v.access(side, write), Ok(0));
                    let mut expected = before.clone();
                    expected.bitmap = bitmap;
                    assert_eq!(v, expected);
                    assert_eq!(v.fill, before.fill);
                    for index in 0..2 {
                        assert!(Arc::ptr_eq(&v.banks[index], &before.banks[index]));
                    }
                    assert_eq!(v.active.as_ref().unwrap().effective_bitmap, 2);
                    v.validate().unwrap();
                    let mut v = restored(&v, &mut digest);
                    v.advance_master(timing::LINE + timing::LATCH - 1, true);
                    assert_eq!(v.active.as_ref().unwrap().effective_bitmap, 2);
                    v.advance_master(timing::LINE + timing::LATCH, true);
                    assert_eq!(v.active.as_ref().unwrap().effective_bitmap, bitmap);
                    assert_eq!(v.fill, before.fill);
                    assert_eq!(v.fs, before.fs);
                    let mut copy = restored(&v, &mut digest);
                    let remaining = u64::from(v.fill.as_ref().unwrap().remaining);
                    v.advance(remaining);
                    copy.advance(remaining);
                    assert_eq!(v, copy);
                    assert!(!v.busy());
                    assert_eq!(v.read(side, start_read), Ok(0x2002));
                    for address in [0x20fe, 0x20ff, 0x2000, 0x2001] {
                        assert_eq!(v.banks[usize::from(bank)][address], 0xa55a);
                        assert_eq!(v.banks[usize::from(1 - bank)][address], 0);
                    }
                    restored(&v, &mut digest);
                }
            }
        }
    }
    let receipt = digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    #[cfg(not(target_arch = "wasm32"))]
    println!("X32_454_BITMAP_FILL={receipt}");
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_test::console_log!("X32_454_BITMAP_FILL={receipt}");
}
