use super::*;
use crate::cartridge::SaveMemory;
use sha2::{Digest, Sha256};
use zeff_emu_common::save_state::{StateReader, StateWriter};
use zeff_sh2::bus::{Bus, Reply};

#[derive(Clone)]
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
        rom[0x1b0..0x1bc].copy_from_slice(b"RA\xf8\x20\x00\x20\x00\x01\x00\x20\x03\xff");
        Self {
            cache: Cache::default(),
            pending: None,
            save: SaveMemory::new_x32_parallel(&rom).unwrap(),
            rom,
            ram: vec![0; memory::SDRAM_BYTES].into(),
            comm: [0; 16],
            rv: false,
        }
    }
    fn access(&mut self, request: Request, granted: bool) -> (Reply<super::super::BusError>, bool) {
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
    fn valid(&self) {
        self.cache
            .validate_with_overlay(
                &[0; 256],
                &self.rom,
                self.pending,
                self.save.x32_parallel_geometry(),
            )
            .unwrap();
        self.cache
            .validate_save_backing(&self.save, self.rv)
            .unwrap();
    }
    fn roundtrip(&self, digest: &mut Sha256) {
        self.valid();
        let mut writer = StateWriter::new();
        self.cache.write_state(&mut writer);
        let bytes = writer.into_bytes();
        let copy = Cache::read_state(&mut StateReader::new(&bytes)).unwrap();
        assert_eq!(copy, self.cache);
        copy.validate_with_overlay(
            &[0; 256],
            &self.rom,
            self.pending,
            self.save.x32_parallel_geometry(),
        )
        .unwrap();
        digest.update(bytes);
    }
}

pub(in crate::x32) fn contract(digest: &mut Sha256) {
    let mut h = Harness::new();
    assert_eq!(
        h.access(request(CCR, Width::Byte, Some(0x11)), false).0,
        Reply::Ready(0)
    );
    let read = request(0x02200001, Width::Byte, None);
    assert!(matches!(
        h.access(read, false).0,
        Reply::Pending { token: 1, .. }
    ));
    for index in 0..4 {
        let reply = h.access(read, true).0;
        if index == 3 {
            assert_eq!(reply, Reply::Ready(0x21));
        } else {
            assert!(matches!(reply, Reply::Pending { .. }));
        }
    }
    h.rv = true;
    assert!(h.save.x32_parallel_control(1));
    assert!(h.save.x32_parallel_store(0x200001, 0x47));
    assert_eq!(h.access(read, true), (Reply::Ready(0x21), true));
    h.rv = false;
    assert_eq!(
        h.access(request(read.address, Width::Byte, Some(0x66)), true),
        (Reply::Ready(0), false)
    );
    h.rv = true;
    assert_eq!(h.access(read, true), (Reply::Ready(0x66), true));
    assert_eq!(h.save.x32_parallel_byte(0x200001), Some(0x66));
    let way = h.cache.hit(read.address).unwrap();
    h.valid();
    assert!(h.cache.validate(&[0; 256], &h.rom, None).is_err());
    h.cache.sets[index(read.address)].lines[way]
        .as_mut()
        .unwrap()
        .data[0] ^= 1;
    assert!(
        h.cache
            .validate_with_overlay(&[0; 256], &h.rom, None, h.save.x32_parallel_geometry())
            .is_err()
    );
    h.cache.sets[index(read.address)].lines[way]
        .as_mut()
        .unwrap()
        .data[0] ^= 1;
    h.roundtrip(digest);
    let miss = request(0x02200021, Width::Byte, None);
    h.save.x32_parallel_control(0);
    let cells = h.save.bytes.clone();
    assert!(matches!(
        h.access(miss, true),
        (Reply::Pending { token: 1, .. }, true)
    ));
    assert_eq!(h.cache.fill.unwrap().count, 0);
    assert!(h.cache.cart_pending());
    assert_eq!(h.save.bytes, cells);
    h.save.x32_parallel_control(1);
    let before = h.save.clone();
    h.roundtrip(digest);
    h.rv = false;
    assert_eq!(
        h.access(miss, true),
        (
            Reply::Fault(super::super::BusError::CartridgeSaveUnavailable(0x200024)),
            true
        )
    );
    assert!(h.pending.is_none() && h.cache.fill.is_none() && h.cache.external.is_none());
    assert_eq!(h.save, before);
    h.valid();

    for address in [0x02200001, 0x02201001] {
        let mut h = Harness::new();
        h.access(request(CCR, Width::Byte, Some(0x11)), false);
        let read = request(address, Width::Byte, None);
        h.access(read, false);
        assert!(matches!(h.access(read, true).0, Reply::Pending { .. }));
        assert_eq!(h.cache.fill.unwrap().count, 1);
        h.roundtrip(digest);
        h.rv = true;
        assert!(h.cache.validate_save_backing(&h.save, h.rv).is_err());
        h.rv = false;
        h.save.x32_parallel_control(1);
        assert!(h.cache.validate_save_backing(&h.save, h.rv).is_err());
        h.save.x32_parallel_control(0);
        let captured = (h.cache.fill.unwrap().next().address.wrapping_sub(4) & 15) as usize;
        h.cache.fill.as_mut().unwrap().data[captured + 1] ^= 1;
        assert!(
            h.cache
                .validate_with_overlay(&[0; 256], &h.rom, h.pending, h.save.x32_parallel_geometry())
                .is_err()
        );
    }

    let mut h = Harness::new();
    h.rv = true;
    let write = request(0x22200001, Width::Byte, Some(0x73));
    assert!(matches!(
        h.access(write, true),
        (Reply::Pending { token: 1, .. }, true)
    ));
    assert!(h.save.x32_parallel_control(3));
    h.roundtrip(digest);
    h.rv = false;
    assert_eq!(h.access(write, true), (Reply::Ready(0), false));
    assert_eq!(h.save.x32_parallel_byte(0x200001), Some(0xff));
    h.valid();
    let before = h.clone();
    assert!(matches!(
        h.access(request(0x22200000, Width::Word, Some(0)), true).0,
        Reply::Fault(_)
    ));
    assert_eq!(h.cache, before.cache);
    assert_eq!(h.save, before.save);
    assert_eq!(h.pending, before.pending);
    digest.update(h.save.bytes.as_ref());
}
