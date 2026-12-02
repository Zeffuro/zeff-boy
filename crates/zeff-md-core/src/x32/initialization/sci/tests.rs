use super::*;
use sha2::{Digest, Sha256};
use zeff_emu_common::save_state::StateWriter;

mod owner;

fn request(register: u32, write: Option<u32>) -> Request {
    Request {
        address: BASE + register,
        width: Width::Byte,
        kind: AccessKind::Data,
        write,
    }
}
fn write(c: &mut Controller, id: usize, register: u32, value: u8) {
    assert_eq!(
        c.sci_access(id, request(register, Some(u32::from(value)))),
        Ok(0)
    );
}
fn read(c: &mut Controller, id: usize, register: u32) -> u8 {
    c.sci_access(id, request(register, None)).unwrap() as u8
}
fn configured(receiver: bool, cks: u8, brr: u8) -> Controller {
    let mut c = Controller::default();
    for id in 0..2 {
        write(&mut c, id, 0, 0x80 | cks);
        write(&mut c, id, 1, brr);
    }
    write(&mut c, 0, 2, 0x20);
    if receiver {
        write(&mut c, 1, 2, 0x12);
    }
    c
}
fn launch(c: &mut Controller, byte: u8) {
    write(c, 0, 3, byte);
    assert_ne!(read(c, 0, 4) & TDRE, 0);
    write(c, 0, 4, 0);
}
fn snapshot(c: &Controller, digest: &mut Sha256) {
    c.validate([None; 2]).unwrap();
    let mut writer = StateWriter::new();
    c.write_state(&mut writer);
    c.write_sci_state(&mut writer);
    digest.update(writer.into_bytes());
}

fn registers(digest: &mut Sha256) {
    let mut c = Controller::default();
    for id in 0..2 {
        for (register, expected) in [0, 0xff, 0, 0xff, 0x84, 0].into_iter().enumerate() {
            assert_eq!(read(&mut c, id, register as u32), expected);
        }
    }
    for register in 0..6 {
        for width in [Width::Word, Width::Long] {
            for write in [None, Some(0xff)] {
                let before = c.clone();
                assert_eq!(
                    c.sci_access(
                        0,
                        Request {
                            width,
                            ..request(register, write)
                        }
                    ),
                    Err(BusError::SciWidthUnavailable)
                );
                assert_eq!(c, before);
            }
        }
        for kind in [AccessKind::Fetch, AccessKind::Stack] {
            let before = c.clone();
            assert_eq!(
                c.sci_access(
                    1,
                    Request {
                        kind,
                        ..request(register, None)
                    }
                ),
                Err(BusError::SciWidthUnavailable)
            );
            assert_eq!(c, before);
        }
    }
    let before = c.clone();
    assert_eq!(
        c.sci_access(0, request(5, Some(1))),
        Err(BusError::SciRegisterUnavailable(BASE + 5))
    );
    assert_eq!(c, before);
    write(&mut c, 0, 0, 0xff);
    write(&mut c, 0, 1, 0x5a);
    write(&mut c, 0, 3, 0x27);
    write(&mut c, 0, 4, 0xff);
    assert_eq!(
        (read(&mut c, 0, 4), c.sci[1].clone()),
        (0x85, before.sci[1].clone())
    );
    write(&mut c, 0, 4, 0);
    assert_eq!(read(&mut c, 0, 4), 0x84);
    for (id, value) in [
        (0, 0x80),
        (0, 0x40),
        (0, 0x24),
        (0, 0x30),
        (0, 0x22),
        (0, 0x12),
        (1, 0x20),
    ] {
        let before = c.clone();
        assert!(c.sci_access(id, request(2, Some(value))).is_err());
        assert_eq!(c, before);
    }
    snapshot(&c, digest);
    let mut c = configured(true, 0, 0);
    write(&mut c, 0, 4, 1);
    assert_eq!(c.sci[0].ssr, 0x85);
    write(&mut c, 0, 3, 0x96);
    write(&mut c, 0, 4, 0);
    c.advance(1000).unwrap();
    assert!(c.sci[0].tx.is_none());
    assert_eq!(c.sci[0].ssr, 0x84);
    assert_eq!(c.sci[1].ssr, 0x84);
    for register in [0, 1] {
        let before = c.clone();
        assert_eq!(
            c.sci_access(0, request(register, Some(0))),
            Err(BusError::SciSequenceUnavailable)
        );
        assert_eq!(c, before);
    }
    launch(&mut c, 0x96);
    assert_eq!(c.sci[0].ssr, 0x80);
    assert_eq!(read(&mut c, 1, 5), 0);
    c.advance(128).unwrap();
    assert_eq!(read(&mut c, 1, 5), 0x96);
    assert_eq!(c.sci[1].ssr, 0xc4);
    write(&mut c, 1, 4, 0);
    assert_eq!(c.sci[1].ssr, 0xc4);
    assert_eq!(read(&mut c, 1, 4), 0xc4);
    write(&mut c, 1, 4, 0);
    assert_eq!((read(&mut c, 1, 5), c.sci[1].ssr), (0x96, 0x84));
    launch(&mut c, 0x35);
    c.advance(128).unwrap();
    read(&mut c, 1, 4);
    launch(&mut c, 0xa7);
    c.advance(128).unwrap();
    assert_eq!((c.sci[1].rdr, c.sci[1].ssr), (0x35, 0xe4));
    write(&mut c, 1, 4, 0);
    assert_eq!((c.sci[1].rdr, c.sci[1].ssr), (0x35, 0xa4));
    snapshot(&c, digest);
    write(&mut c, 1, 2, 0);
    assert_eq!((c.sci[1].rdr, c.sci[1].ssr), (0x35, 0xa4));
    write(&mut c, 1, 2, 0x12);
    launch(&mut c, 0x62);
    c.advance(128).unwrap();
    assert_eq!((c.sci[1].rdr, c.sci[1].ssr), (0x35, 0xa4));
    read(&mut c, 1, 4);
    write(&mut c, 1, 4, 0);
    assert_eq!((c.sci[1].rdr, c.sci[1].ssr), (0x35, 0x84));
    write(&mut c, 1, 4, 0);
    assert_eq!(c.sci[1].ssr, 0x84);
    launch(&mut c, 0xf1);
    c.advance(128).unwrap();
    assert_eq!(c.sci[1].rdr, 0xf1);
    snapshot(&c, digest);
}

fn timing(digest: &mut Sha256) {
    for (cks, brr) in [(0, 0), (0, 0xff), (1, 1), (2, 3), (3, 0x4a)] {
        let mut c = configured(true, cks, brr);
        let half = u64::from(c.sci[0].half_period());
        launch(&mut c, 0x96);
        let origin = c.clone();
        c.advance(0).unwrap();
        assert_eq!(c, origin);
        c.advance(half - 1).unwrap();
        assert_eq!(c.sci[0].tx.as_ref().unwrap().edge, 0);
        c.advance(1).unwrap();
        assert_eq!((c.sci[0].tx.as_ref().unwrap().edge, c.sci[1].bits), (1, 0));
        for bit in 0..8 {
            c.advance(half).unwrap();
            if bit < 7 {
                assert_eq!(c.sci[1].receive, 0x96 & ((1 << (bit + 1)) - 1));
                assert_eq!(c.sci[1].bits, bit + 1);
                c.advance(half).unwrap();
            }
            if bit == 6 {
                assert_eq!(c.sci[0].ssr & TEND, TEND);
                assert_eq!(c.sci[1].ssr & RDRF, 0);
                snapshot(&c, digest);
            }
        }
        assert!(c.sci[0].tx.is_none());
        assert_eq!((c.sci[0].ssr, c.sci[1].rdr), (0x84, 0x96));
        let mut whole = origin.clone();
        whole.advance(half * 16).unwrap();
        assert_eq!(c, whole);
        snapshot(&c, digest);
    }
    for queue_at in [0, 119, 120, 127] {
        let mut c = configured(true, 0, 0);
        launch(&mut c, 0xa6);
        c.advance(queue_at).unwrap();
        launch(&mut c, 0x39);
        let origin = c.clone();
        c.advance(128 - queue_at).unwrap();
        assert_eq!(c.sci[1].rdr, 0xa6);
        assert_eq!(c.sci[0].ssr & TEND, 0);
        read(&mut c, 1, 4);
        write(&mut c, 1, 4, 0);
        c.advance(128).unwrap();
        assert_eq!(c.sci[1].rdr, 0x39);
        assert!(c.sci[0].tx.is_none());
        let mut whole = origin.clone();
        whole.advance(256 - queue_at).unwrap();
        let mut partitioned = origin;
        for ticks in [0, 1, 7, 40, 0, 80, 128 - queue_at] {
            partitioned.advance(ticks).unwrap();
        }
        assert_eq!(whole, partitioned);
        snapshot(&c, digest);
    }
    let mut disabled = configured(false, 0, 0);
    launch(&mut disabled, 0xff);
    disabled.advance(128).unwrap();
    assert_eq!(disabled.sci[1].ssr, 0x84);
    let mut c = configured(false, 0, 0);
    launch(&mut c, 0x96);
    c.advance(64).unwrap();
    write(&mut c, 1, 2, 0x12);
    c.advance(64).unwrap();
    assert_eq!(
        (c.sci[1].bits, c.sci[1].receive, c.sci[1].ssr),
        (4, 9, 0x84)
    );
    launch(&mut c, 0xa5);
    c.advance(64).unwrap();
    assert_eq!((c.sci[1].rdr, c.sci[1].bits), (0x59, 0));
    c.advance(16).unwrap();
    write(&mut c, 1, 2, 0);
    assert_eq!(
        (c.sci[1].bits, c.sci[1].receive, c.sci[1].rdr),
        (0, 0, 0x59)
    );
    read(&mut c, 0, 4);
    write(&mut c, 0, 2, 0);
    write(&mut c, 0, 2, 0x20);
    write(&mut c, 0, 4, 0);
    assert!(c.sci[0].tx.is_none());
    snapshot(&c, digest);
}

pub(in crate::x32::initialization) fn contract() {
    let mut digest = Sha256::new();
    registers(&mut digest);
    timing(&mut digest);
    owner::contract(&mut digest);
    let receipt = digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    #[cfg(not(target_arch = "wasm32"))]
    println!("X32_455_SCI={receipt}");
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_test::console_log!("X32_455_SCI={receipt}");
}
