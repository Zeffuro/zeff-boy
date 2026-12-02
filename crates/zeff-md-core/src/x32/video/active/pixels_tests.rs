use super::*;
use sha2::{Digest, Sha256};

fn record(digest: &mut Sha256, pixels: &[u16; 320]) {
    for pixel in pixels {
        digest.update(pixel.to_le_bytes());
    }
}

pub(in crate::x32) fn contract(digest: &mut Sha256) {
    let mut bank = vec![0; 0x10000];
    let mut palette = vec![0; 256];
    palette[0] = 0x03e0;
    palette[1] = 0x001f;
    palette[128] = 0x801f;
    palette[255] = 0x7c00;
    bank[7] = 0x400;
    bank[8] = 0x400;
    bank[0x400..0x4a0].fill(0x0100);
    bank[0x400] = 0x80ff;
    bank[0x401] = 0x0001;
    let packed = decode(&bank, &palette, 7, 1, false).unwrap();
    assert_eq!(&packed[..4], &[0x801f, 0x7c00, 0x03e0, 0x001f]);
    assert_eq!(packed[318..], [0x001f, 0x03e0]);
    assert_eq!(decode(&bank, &palette, 8, 1, false).unwrap(), packed);
    record(digest, &packed);

    bank[9] = 0x500;
    let direct: [u16; 320] = std::array::from_fn(|x| match x {
        0 => 0,
        1 => 0x8000,
        2 => 0x001f,
        3 => 0x03e0,
        4 => 0x7c00,
        5 => 0xffff,
        _ => (x * 131) as u16,
    });
    bank[0x500..0x640].copy_from_slice(&direct);
    assert_eq!(decode(&bank, &palette, 9, 2, false).unwrap(), direct);
    record(digest, &direct);

    bank[10] = 0x700;
    bank[0x700..0x703].copy_from_slice(&[0x0000, 0xff01, 0xff80]);
    let rle = decode(&bank, &palette, 10, 3, false).unwrap();
    assert_eq!(
        rle,
        std::array::from_fn(|x| match x {
            0 => 0x03e0,
            1..=256 => 0x001f,
            _ => 0x801f,
        })
    );
    record(digest, &rle);

    palette[0x12] = 0x1234;
    palette[0x34] = 0x4567;
    palette[0x56] = 0x89ab;
    bank[11] = 0x900;
    bank[0x900..0x9a0].fill(0x1234);
    bank[0x9a0] = 0x5678;
    let shifted = decode(&bank, &palette, 11, 1, true).unwrap();
    assert_eq!(shifted[0], 0x4567);
    assert_eq!(shifted[1], 0x1234);
    assert_eq!(shifted[318], 0x4567);
    assert_eq!(shifted[319], 0x89ab);
    let unshifted = decode(&bank, &palette, 11, 1, false).unwrap();
    assert_eq!(unshifted[0], 0x1234);
    assert_eq!(unshifted[319], 0x4567);
    record(digest, &shifted);

    bank[255] = 0xff60;
    bank[0xff60..].fill(0x0100);
    assert!(decode(&bank, &palette, 255, 1, false).is_ok());
    assert_eq!(
        decode(&bank, &palette, 255, 1, true),
        Err(PixelError::Overflow(0x10000))
    );
    bank[255] = 0xfec0;
    assert!(decode(&bank, &palette, 255, 2, false).is_ok());
    bank[255] += 1;
    assert_eq!(
        decode(&bank, &palette, 255, 2, false),
        Err(PixelError::Overflow(0x10000))
    );
    bank[255] = 0xfffe;
    bank[0xfffe..].copy_from_slice(&[0xff01, 0xff80]);
    let last = decode(&bank, &palette, 255, 3, false).unwrap();
    assert!(last[..256].iter().all(|pixel| *pixel == 0x001f));
    assert!(last[256..].iter().all(|pixel| *pixel == 0x801f));
    bank[255] = 0xffff;
    assert_eq!(
        decode(&bank, &palette, 255, 3, false),
        Err(PixelError::Overflow(0x10000))
    );
    record(digest, &last);
    assert_eq!(decode(&bank, &palette, 255, 0, true).unwrap(), [0; 320]);
    for mode in [2, 3] {
        assert_eq!(
            decode(&bank, &palette, 0, mode, true),
            Err(PixelError::Shift(mode))
        );
    }
    assert_eq!(
        decode(&bank, &palette, 256, 1, false),
        Err(PixelError::Row(256))
    );
    assert_eq!(
        decode(&bank, &palette, 0, 4, false),
        Err(PixelError::Mode(4))
    );
    assert_eq!(
        decode(&bank[..0xffff], &palette, 0, 0, false),
        Err(PixelError::BankLength(0xffff))
    );
    assert_eq!(
        decode(&bank, &palette[..255], 0, 0, false),
        Err(PixelError::PaletteLength(255))
    );

    let md = [255, 72, 36, 255];
    let expansion = [255, 132, 8, 255];
    for (priority, through, opaque, expected) in [
        (false, false, true, md),
        (false, true, true, expansion),
        (true, false, true, expansion),
        (true, true, true, md),
        (false, false, false, expansion),
        (false, true, false, expansion),
        (true, false, false, expansion),
        (true, true, false, expansion),
    ] {
        let color = 0x061f | if through { 0x8000 } else { 0 };
        for mode in [1, 2, 3] {
            let actual = rgba(0x024e, opaque, color, mode, priority);
            assert_eq!(actual, expected);
            digest.update(actual);
        }
        assert_eq!(rgba(0x024e, opaque, color, 0, priority), md);
    }
    assert_eq!(rgba(0, true, 0x001f, 1, false), [0, 0, 0, 255]);
    assert_eq!(rgba(0, false, 0x001f, 1, false), [255, 0, 0, 255]);
    assert_eq!(rgba(0x0eee, true, 0, 2, true), [0, 0, 0, 255]);
    assert_eq!(rgba(0, false, packed[2], 1, false), [0, 255, 0, 255]);
    for (level, expected) in [(0, 0), (2, 36), (7, 127), (14, 255)] {
        let color = level | (level << 4) | (level << 8);
        let pixel = rgba(color, false, 0xffff, 0, true);
        assert_eq!(pixel, [expected, expected, expected, 255]);
        digest.update(pixel);
    }
}
