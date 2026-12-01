use super::*;
use zeff_emu_common::save_state::{StateReader, StateWriter};

fn config() -> BlankVideoConfig {
    BlankVideoConfig {
        policy: BlankVideoPolicy::FunctionalSevenPlusThreeWordsNextAddress,
        unused_main_upper: 0x55,
        unused_bitmap_upper: 0x33,
        unused_frame_lower: 0xa4,
    }
}

fn request(address: u32, width: Width, write: Option<u32>) -> Request {
    Request {
        address,
        width,
        kind: AccessKind::Data,
        write,
    }
}

fn word(video: &mut Video, offset: u32, value: u32) {
    video
        .access(
            Side::Main,
            request(0xa15180 + offset, Width::Word, Some(value)),
        )
        .unwrap();
}

fn fs(video: &mut Video, value: u32) {
    video
        .access(Side::Main, request(0xa1518b, Width::Byte, Some(value)))
        .unwrap();
}

fn bytes(video: &Video) -> Vec<u8> {
    let mut writer = StateWriter::new();
    video.write_state(&mut writer);
    writer.into_bytes()
}

fn restore(encoded: &[u8]) -> anyhow::Result<Video> {
    Video::read_state(&mut StateReader::new(encoded), config(), false)
}

fn framebuffer(video: &mut Video, index: u16, value: u32) {
    video
        .access(
            Side::Main,
            request(0x840000 + 2 * u32::from(index), Width::Word, Some(value)),
        )
        .unwrap();
}

fn fills(digest: &mut Sha256) {
    let mut video = Video::new(config(), false).unwrap();
    assert_eq!(
        video
            .read(Side::Main, request(0xa15180, Width::Byte, None))
            .unwrap(),
        0xb3
    );
    let pal = Video::new(config(), true).unwrap();
    assert_eq!(
        pal.read(Side::Main, request(0xa15180, Width::Byte, None))
            .unwrap(),
        0x33
    );
    for bank in [0, 1] {
        fs(&mut video, 1 - bank);
        for index in [0x20fd, 0x20fe, 0x20ff, 0x2000, 0x2001, 0x2100] {
            framebuffer(&mut video, index, 0x5000 + bank);
        }
    }
    fs(&mut video, 0);
    word(&mut video, 4, 2);
    word(&mut video, 6, 0x20fe);
    word(&mut video, 8, 0x1234);
    assert_eq!(video.snapshot().busy_remaining, 16);
    let before = video.clone();
    for _ in 0..3 {
        assert_eq!(
            video
                .read(Side::Main, request(0xa1518b, Width::Byte, None))
                .unwrap(),
            0xa6
        );
    }
    assert_eq!(video, before);
    video.advance(15);
    assert_eq!(video.banks[1][0x20fe], 0x5001);
    assert_eq!(video.snapshot().busy_remaining, 1);
    assert!(matches!(
        video.read(Side::Main, request(0x840000, Width::Word, None)),
        Err(BusError::VideoBusy)
    ));
    assert!(matches!(video.set_fm(true), Err(BusError::VideoBusy)));
    let busy = video.clone();
    video
        .access(Side::Sh2, request(0x20004200, Width::Word, Some(0xffff)))
        .unwrap();
    assert_eq!(video, busy);
    for (address, width, value) in [
        (0xa15184, Width::Word, 1),
        (0xa1518b, Width::Byte, 1),
        (0xa15200, Width::Word, 0),
        (0x840000, Width::Word, 0),
    ] {
        assert!(matches!(
            video.access(Side::Main, request(address, width, Some(value))),
            Err(BusError::VideoBusy)
        ));
        assert_eq!(video, busy);
    }
    video.advance(1);
    assert!(!video.busy());
    assert_eq!((video.start, video.length, video.data), (0x2001, 2, 0x1234));
    for index in [0x20fe, 0x20ff, 0x2000] {
        assert_eq!(video.banks[1][index], 0x1234);
        assert_eq!(video.banks[0][index], 0x5000);
    }
    for index in [0x20fd, 0x2001, 0x2100] {
        assert_eq!(video.banks[1][index], 0x5001);
    }
    fs(&mut video, 0xff);
    assert_eq!((video.fs, video.snapshot().draw_bank), (1, 0));
    word(&mut video, 4, 0);
    word(&mut video, 6, 0x20fe);
    word(&mut video, 8, 0xabcd);
    video.advance(9);
    assert_eq!(video.banks[0][0x20fe], 0x5000);
    video.advance(1);
    assert_eq!(video.banks[0][0x20fe], 0xabcd);
    assert_eq!(video.start, 0x20ff);
    word(&mut video, 4, 255);
    word(&mut video, 6, 0xfffe);
    word(&mut video, 8, 0x6bcd);
    let mut partitioned = video.clone();
    video.advance(775);
    for clocks in [1, 9, 300, 464, 1] {
        partitioned.advance(clocks);
    }
    assert_eq!(partitioned, video);
    assert_eq!(video.start, 0xfffe);
    assert!(
        video.banks[0][0xff00..]
            .iter()
            .all(|value| *value == 0x6bcd)
    );
    assert_eq!(video.banks[0][0xfeff], 0);
    digest.update(bytes(&video));
}

fn owners_and_state(digest: &mut Sha256) {
    let mut video = Video::new(config(), false).unwrap();
    video
        .access(Side::Main, request(0xa153fe, Width::Word, Some(0xfedc)))
        .unwrap();
    assert_eq!(
        video
            .read(Side::Main, request(0xa153fe, Width::Word, None))
            .unwrap(),
        0xfedc
    );
    let before = video.clone();
    video
        .access(Side::Sh2, request(0x20004100, Width::Word, Some(0xffff)))
        .unwrap();
    video
        .access(Side::Sh2, request(0x200043fe, Width::Word, Some(0x1234)))
        .unwrap();
    assert_eq!(video, before);
    assert!(
        video
            .read(Side::Sh2, request(0x200043fe, Width::Word, None))
            .is_err()
    );
    video.pending[0] = true;
    assert!(matches!(video.set_fm(true), Err(BusError::VideoBusy)));
    video.set_fm(false).unwrap();
    video.pending[0] = false;
    video.set_fm(true).unwrap();
    assert_eq!(
        video
            .read(Side::Sh2, request(0x200043fe, Width::Word, None))
            .unwrap(),
        0xfedc
    );
    video
        .access(Side::Sh2, request(0x24000004, Width::Word, Some(0x42)))
        .unwrap();
    assert_eq!(video.banks[1][2], 0x42);
    video.set_fm(false).unwrap();
    assert_eq!(
        video
            .read(Side::Main, request(0x840004, Width::Word, None))
            .unwrap(),
        0x42
    );
    framebuffer(&mut video, 2, 0);
    assert_eq!(video.banks[1][2], 0);
    for (address, width, value) in [
        (0xa15180, Width::Word, 1),
        (0xa15180, Width::Word, 0x100),
        (0xa15180, Width::Word, 0x40),
        (0xa15182, Width::Word, 2),
        (0xa15184, Width::Word, 256),
        (0xa15186, Width::Byte, 0),
        (0xa15188, Width::Byte, 0),
        (0xa1518a, Width::Word, 0x101),
        (0xa15200, Width::Byte, 0),
        (0x840000, Width::Byte, 0),
        (0x860000, Width::Word, 0),
        (0xa15200, Width::Long, 0),
    ] {
        let before = video.clone();
        assert!(
            video
                .access(Side::Main, request(address, width, Some(value)))
                .is_err()
        );
        assert_eq!(video, before);
    }
    for (address, width) in [
        (0xa15180, Width::Word),
        (0xa15181, Width::Byte),
        (0xa15182, Width::Word),
        (0xa15184, Width::Word),
        (0xa15186, Width::Word),
        (0xa15188, Width::Word),
        (0xa1518a, Width::Byte),
        (0xa1518a, Width::Word),
    ] {
        assert!(
            video
                .read(Side::Main, request(address, width, None))
                .is_err()
        );
    }
    let mut fetch = request(0x840000, Width::Word, None);
    fetch.kind = AccessKind::Fetch;
    assert!(video.read(Side::Main, fetch).is_err());
    let wrong_width = request(0x20004200, Width::Byte, Some(0));
    assert!(video.access(Side::Sh2, wrong_width).is_err());
    word(&mut video, 0, 0x8080);
    assert_eq!(video.bitmap, 0x80);
    word(&mut video, 2, 1);
    word(&mut video, 4, 3);
    word(&mut video, 6, 0x1234);
    word(&mut video, 8, 0x99aa);
    video.advance(2);
    video.pending = [true, false];
    let encoded = bytes(&video);
    let mut copy = restore(&encoded).unwrap();
    assert_eq!(copy, video);
    video.advance(17);
    copy.advance(17);
    assert_eq!(video, copy);
    video.validate_elapsed(0).unwrap();
    assert!(video.validate_elapsed(video.elapsed + 1).is_err());
    assert_eq!(copy.banks[1][0x1234..0x1238], [0x99aa; 4]);
    let original = restore(&encoded).unwrap();
    for corrupt in 0..9 {
        let mut bad = original.clone();
        match corrupt {
            0 => bad.fs = 2,
            1 => bad.bitmap = 1,
            2 => bad.shift = 2,
            3 => bad.fill.as_mut().unwrap().bank = 0,
            4 => bad.fill.as_mut().unwrap().count = 0,
            5 => bad.fill.as_mut().unwrap().count = 257,
            6 => bad.fill.as_mut().unwrap().remaining = 20,
            7 => bad.fill.as_mut().unwrap().origin = 3,
            _ => bad.fill.as_mut().unwrap().start ^= 1,
        }
        assert!(restore(&bytes(&bad)).is_err());
    }
    let mut invalid_bool = encoded.clone();
    invalid_bool[24] = 2;
    assert!(restore(&invalid_bool).is_err());
    for end in [0, 26, 27, 40, encoded.len() - 1] {
        assert!(restore(&encoded[..end]).is_err());
    }
    let mut wrong_config = config();
    wrong_config.unused_frame_lower ^= 4;
    assert!(Video::read_state(&mut StateReader::new(&encoded), wrong_config, false).is_err());
    assert!(Video::read_state(&mut StateReader::new(&encoded), config(), true).is_err());
    let mut overflow = Video::new(config(), false).unwrap();
    overflow.elapsed = u64::MAX;
    assert!(overflow.preflight_clocks(1).is_err());
    assert!(
        overflow
            .access(Side::Main, request(0xa15188, Width::Word, Some(0)))
            .is_err()
    );
    digest.update(encoded);
}

pub(in crate::x32) fn contract(digest: &mut Sha256) {
    for field in 0..3 {
        let mut invalid = config();
        match field {
            0 => invalid.unused_main_upper = 0x80,
            1 => invalid.unused_bitmap_upper = 0x80,
            _ => invalid.unused_frame_lower = 1,
        }
        assert!(Video::new(invalid, false).is_err());
    }
    fills(digest);
    owners_and_state(digest);
}
