use super::*;
use crate::{cartridge::SaveMemory, x32::BusError};
use sha2::{Digest, Sha256};
use zeff_emu_common::save_state::{StateReader, StateWriter};
use zeff_sh2::bus::{Bus, Reply};

struct Harness {
    cache: Cache,
    pending: Option<Request>,
    save: SaveMemory,
    rom: Vec<u8>,
    ram: std::sync::Arc<[u8]>,
    comm: [u8; 16],
    rv: bool,
}
fn request(address: u32, width: Width, write: Option<u32>) -> Request {
    Request {
        address,
        width,
        write,
        kind: AccessKind::Data,
    }
}
impl Harness {
    fn new() -> Self {
        let mut rom = vec![0x21; 0x300000];
        rom[0x100..0x110].copy_from_slice(b"SEGA 32X        ");
        rom[0x1b0..0x1bc].copy_from_slice(b"RA\xe8\x40\x00\x20\x00\x00\x00\x20\x00\x01");
        rom[0x200000..0x200010].copy_from_slice(&[
            0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc, 0xde, 0xf0, 1, 2, 3, 4, 5, 6, 7, 8,
        ]);
        Self {
            cache: Cache::default(),
            pending: None,
            save: SaveMemory::new_x32_serial(&rom).unwrap(),
            rom,
            ram: vec![0; memory::SDRAM_BYTES].into(),
            comm: [0; 16],
            rv: false,
        }
    }
    fn access(&mut self, request: Request, granted: bool) -> (Reply<BusError>, bool) {
        let polling = self.pending.is_some();
        let mut port = Port {
            sdram_write_through: false,
            rom_rv: false,
            boot: &[0; 256],
            cartridge: &self.rom,
            save: Some(cartridge_save::SaveView {
                rv: self.rv,
                save: &mut self.save,
            }),
            binding: 1,
            sdram: &mut self.ram,
            communication: &mut self.comm,
            pending: &mut self.pending,
            cache: &mut self.cache,
            granted,
        };
        let reply = if polling {
            port.poll(request, 1)
        } else {
            port.begin(request)
        };
        (reply, port.granted)
    }
    fn main_change(&mut self) {
        let clock = Some(cartridge_save::SerialClock {
            now: 0,
            master_hz: 53_693_175,
            unused_upper: 0xa4,
        });
        for (address, width, value) in [
            (0x200000, Width::Word, 0),
            (0x200001, Width::Byte, 1),
            (0x200000, Width::Byte, 1),
            (0x200001, Width::Byte, 0),
        ] {
            cartridge_save::write_at(
                &mut self.save,
                &self.rom,
                request(address, width, Some(value)),
                clock,
            )
            .unwrap();
        }
        assert_eq!(
            cartridge_save::read_at(
                &self.save,
                &self.rom,
                request(0x200001, Width::Byte, None),
                clock
            )
            .unwrap(),
            0xa4
        );
        self.save.bytes[0] = 0xed;
        self.save.bytes[1] = 0xcb;
    }
    fn valid(&self) {
        self.cache
            .validate_with_overlay(&[0; 256], &self.rom, self.pending, Some((0x200000, 256)))
            .unwrap();
        self.cache
            .validate_save_backing(&self.save, self.rv)
            .unwrap();
    }
    fn roundtrip(&mut self, digest: &mut Sha256) {
        self.valid();
        let mut writer = StateWriter::new();
        self.cache.write_state(&mut writer);
        self.save.write_state(&mut writer);
        let bytes = writer.into_bytes();
        let mut reader = StateReader::new(&bytes);
        let cache = Cache::read_state(&mut reader).unwrap();
        let mut save = SaveMemory::new_x32_serial(&self.rom).unwrap();
        save.read_state(&mut reader).unwrap();
        assert_eq!(cache, self.cache);
        assert_eq!(save, self.save);
        self.cache = cache;
        self.save = save;
        self.valid();
        digest.update(bytes);
    }
    fn rejects_restore(&self) {
        let mut writer = StateWriter::new();
        self.cache.write_state(&mut writer);
        let bytes = writer.into_bytes();
        let cache = Cache::read_state(&mut StateReader::new(&bytes)).unwrap();
        assert!(
            cache
                .validate_with_overlay(&[0; 256], &self.rom, self.pending, Some((0x200000, 256)))
                .is_err()
        );
    }
}

pub(in crate::x32) fn contract(digest: &mut Sha256) {
    let mut h = Harness::new();
    h.main_change();
    let before = h.save.clone();
    let cells = h.save.bytes.as_ptr();
    for alias in [0x02200000, 0x22200000] {
        for kind in [
            AccessKind::Data,
            AccessKind::Fetch,
            AccessKind::Stack,
            AccessKind::Vector,
            AccessKind::ResetVector,
        ] {
            for (offset, width, expected) in [
                (0, Width::Byte, 0x12),
                (1, Width::Byte, 0x34),
                (0, Width::Word, 0x1234),
                (0, Width::Long, 0x12345678),
            ] {
                let read = Request {
                    kind,
                    ..request(alias + offset, width, None)
                };
                assert_eq!(h.access(read, true), (Reply::Ready(expected), false));
            }
        }
        for (offset, width) in [
            (0, Width::Byte),
            (1, Width::Byte),
            (0, Width::Word),
            (0, Width::Long),
        ] {
            let cache = h.cache.clone();
            assert_eq!(
                h.access(request(alias + offset, width, Some(0)), true),
                (Reply::Fault(BusError::ReadOnly(0x200000 + offset)), true)
            );
            assert_eq!(h.cache, cache);
            assert!(h.pending.is_none());
        }
    }
    assert_eq!(h.save, before);
    assert_eq!(h.save.bytes.as_ptr(), cells);
    h.roundtrip(digest);

    let mut h = Harness::new();
    h.rv = true;
    let read = request(0x22200000, Width::Long, None);
    assert_eq!(
        h.access(read, true),
        (
            Reply::Pending {
                token: 1,
                wait_ticks: 0
            },
            true
        )
    );
    h.main_change();
    let before = h.save.clone();
    assert_eq!(h.cache.external, Some(read));
    assert_eq!(h.pending, Some(read));
    h.roundtrip(digest);
    h.rv = false;
    assert_eq!(h.access(read, true), (Reply::Ready(0x12345678), false));
    assert_eq!(h.save, before);
    h.valid();

    let mut h = Harness::new();
    h.access(request(CCR, Width::Byte, Some(0x11)), false);
    let read = request(0x02200000, Width::Word, None);
    assert!(matches!(h.access(read, false).0, Reply::Pending { .. }));
    assert_eq!(h.cache.fill.unwrap().count, 0);
    h.roundtrip(digest);
    assert!(matches!(h.access(read, true).0, Reply::Pending { .. }));
    assert_eq!(h.cache.fill.unwrap().count, 1);
    h.main_change();
    h.roundtrip(digest);
    h.rv = true;
    assert!(h.cache.validate_save_backing(&h.save, true).is_err());
    h.rv = false;
    h.cache.fill.as_mut().unwrap().data[5] ^= 1;
    h.rejects_restore();
    h.cache.fill.as_mut().unwrap().data[5] ^= 1;
    for _ in 0..2 {
        assert!(matches!(h.access(read, true).0, Reply::Pending { .. }));
    }
    assert_eq!(h.access(read, true).0, Reply::Ready(0x1234));
    h.rv = true;
    assert_eq!(h.access(read, true), (Reply::Ready(0x1234), true));
    h.roundtrip(digest);
    let way = h.cache.hit(read.address).unwrap();
    for offset in [0, 1] {
        h.cache.sets[index(read.address)].lines[way]
            .as_mut()
            .unwrap()
            .data[offset] ^= 1;
        h.rejects_restore();
        h.cache.sets[index(read.address)].lines[way]
            .as_mut()
            .unwrap()
            .data[offset] ^= 1;
    }
    let bypass = request(0x22200000, Width::Long, None);
    assert_eq!(
        h.access(bypass, true),
        (
            Reply::Pending {
                token: 1,
                wait_ticks: 0
            },
            true
        )
    );
    h.roundtrip(digest);
    h.rv = false;
    assert_eq!(h.access(bypass, true), (Reply::Ready(0x12345678), false));
    h.valid();
    digest.update(h.save.bytes.as_ref());
}
