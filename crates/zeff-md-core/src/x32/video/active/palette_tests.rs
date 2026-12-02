use super::tests::{fresh, restored};
use super::*;
use sha2::Sha256;

fn request(address: u32, width: Width, write: Option<u32>) -> Request {
    Request {
        address,
        width,
        write,
        kind: AccessKind::Data,
    }
}

pub(in crate::x32) fn contract(digest: &mut Sha256) {
    for offset in [0, 0x1fc] {
        let mut v = fresh(false);
        v.set_fm(true).unwrap();
        let bank_hashes = v.snapshot().framebuffer_hashes;
        let write = request(0x20004200 + offset, Width::Long, Some(0x1234abcd));
        assert_eq!(v.active_beat(0, write), Ok(None));
        v.pending[0] = true;
        let index = (offset / 2) as usize;
        assert_eq!(&v.palette[index..index + 2], &[0x1234, 0]);
        let mut v = restored(&v, digest);
        v.validate_active_pending(0, Some(write)).unwrap();
        assert_eq!(v.active_beat(0, write), Ok(Some(0)));
        v.pending[0] = false;
        assert_eq!(&v.palette[index..index + 2], &[0x1234, 0xabcd]);
        let read = request(write.address, Width::Long, None);
        assert_eq!(v.active_beat(1, read), Ok(None));
        v.pending[1] = true;
        v.palette[index] = 0x9999;
        let mut v = restored(&v, digest);
        v.validate_active_pending(1, Some(read)).unwrap();
        assert_eq!(v.active_beat(1, read), Ok(Some(0x1234abcd)));
        v.pending[1] = false;
        assert_eq!(v.snapshot().framebuffer_hashes, bank_hashes);
        restored(&v, digest);
    }
    let mut v = fresh(false);
    v.set_fm(true).unwrap();
    for invalid in [
        request(0x20004200, Width::Byte, Some(1)),
        request(0x20004201, Width::Word, Some(1)),
        request(0x20004202, Width::Long, Some(1)),
        request(0x200043fe, Width::Long, Some(1)),
        request(0x20004400, Width::Long, Some(1)),
        Request {
            kind: AccessKind::Fetch,
            ..request(0x20004200, Width::Long, None)
        },
    ] {
        let before = v.clone();
        assert_eq!(v.active_beat(0, invalid), Err(BusError::VideoUnavailable));
        assert_eq!(v, before);
    }
    assert_eq!(
        v.preflight(Side::Main, request(0xa15200, Width::Long, Some(1))),
        Err(BusError::VideoUnavailable)
    );
    v.set_fm(false).unwrap();
    let ignored = request(0x20004200, Width::Long, Some(0x12345678));
    assert_eq!(v.active_beat(0, ignored), Ok(None));
    assert_eq!(v.active_beat(0, ignored), Ok(Some(0)));
    assert_eq!(&v.palette[..2], &[0, 0]);
    let before = v.clone();
    assert_eq!(
        v.active_beat(0, request(ignored.address, Width::Long, None)),
        Err(BusError::VideoUnavailable)
    );
    assert_eq!(v, before);

    let mut v = fresh(false);
    v.access(Side::Main, request(0xa15180, Width::Word, Some(1)))
        .unwrap();
    v.advance_master(810, true);
    v.set_fm(true).unwrap();
    let write = request(0x20004200, Width::Long, Some(0x12345678));
    assert_eq!(v.active_beat(0, write), Ok(None));
    v.pending[0] = true;
    v.advance_master(900, true);
    let before = v.clone();
    assert_eq!(v.active_beat(0, write), Err(BusError::VideoBusy));
    assert_eq!(v, before);
    let mut v = restored(&v, digest);
    v.validate_active_pending(0, Some(write)).unwrap();
    let mut malformed = v.clone();
    malformed.active.as_mut().unwrap().partial[0]
        .as_mut()
        .unwrap()
        .bank = 1;
    assert!(malformed.validate_active_pending(0, Some(write)).is_err());
    assert_eq!(v.set_fm(false), Err(BusError::VideoBusy));
    assert_eq!(
        v.access(Side::Sh2, request(0x20004108, Width::Word, Some(1))),
        Err(BusError::VideoBusy)
    );
    let other = request(0x20004204, Width::Long, Some(1));
    assert_eq!(v.active_beat(0, other), Err(BusError::InvalidContinuation));
    v.advance_master(3420 + 24, true);
    assert_eq!(v.active_beat(0, write), Ok(Some(0)));
    v.pending[0] = false;
    assert_eq!(&v.palette[..2], &[0x1234, 0x5678]);
    restored(&v, digest);

    let mut v = fresh(false);
    v.set_fm(true).unwrap();
    v.access(Side::Sh2, request(0x20004104, Width::Word, Some(255)))
        .unwrap();
    v.access(Side::Sh2, request(0x20004108, Width::Word, Some(0xa55a)))
        .unwrap();
    let before = v.clone();
    assert_eq!(v.active_beat(0, write), Err(BusError::VideoBusy));
    assert_eq!(v, before);
    let mut v = restored(&v, digest);
    v.advance(774);
    assert_eq!(v.active_beat(0, write), Err(BusError::VideoBusy));
    v.advance(1);
    assert_eq!(v.active_beat(0, write), Ok(None));
    assert_eq!(v.active_beat(0, write), Ok(Some(0)));
    assert_eq!(&v.palette[..2], &[0x1234, 0x5678]);
    restored(&v, digest);
}
