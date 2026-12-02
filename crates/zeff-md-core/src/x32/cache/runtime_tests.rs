use super::*;
use crate::{
    cartridge::SaveMemory,
    x32::{BusError, InstructionModel, Processor},
};
use sha2::{Digest, Sha256};
use zeff_emu_common::save_state::{StateReader, StateWriter};
use zeff_sh2::{
    Step,
    bus::{Bus, Reply},
};

#[derive(Clone, PartialEq, Eq)]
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
        let mut rom = vec![0x82; 0x300000];
        rom[0x100..0x110].copy_from_slice(b"SEGA 32X        ");
        rom[0x1b0..0x1bc].copy_from_slice(b"RA\xf8\x20\x00\x20\x00\x01\x00\x20\x03\xff");
        Self {
            cache: Cache::default(),
            pending: None,
            save: SaveMemory::new_x32_parallel(&rom).unwrap(),
            rom,
            ram: vec![0x37; memory::SDRAM_BYTES].into(),
            comm: [0; 16],
            rv: false,
        }
    }
    fn access(&mut self, req: Request, granted: bool, begin: bool) -> (Reply<BusError>, bool) {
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
        let reply = if begin {
            port.begin(req)
        } else {
            port.poll(req, 1)
        };
        (reply, port.granted)
    }
    fn run(&mut self, req: Request) -> u32 {
        let first = self.access(req, false, true).0;
        if let Reply::Ready(value) = first {
            return value;
        }
        assert!(matches!(first, Reply::Pending { token: 1, .. }));
        for _ in 0..4 {
            match self.access(req, true, false).0 {
                Reply::Ready(value) => return value,
                Reply::Pending { token: 1, .. } => {}
                other => panic!("runtime cache transfer {other:?}"),
            }
        }
        panic!("bounded cache refill");
    }
    fn roundtrip(&mut self, digest: &mut Sha256) {
        let geometry = self.save.x32_parallel_geometry();
        self.cache
            .validate_with_overlay(&[0; 256], &self.rom, self.pending, geometry)
            .unwrap();
        self.cache
            .validate_save_backing(&self.save, self.rv)
            .unwrap();
        let mut writer = StateWriter::new();
        self.cache.write_state(&mut writer);
        let bytes = writer.into_bytes();
        let copy = Cache::read_state(&mut StateReader::new(&bytes)).unwrap();
        assert_eq!(copy, self.cache);
        self.cache = copy;
        digest.update(bytes);
    }
}

fn metadata_and_pending(digest: &mut Sha256) {
    let mut h = Harness::new();
    let purge = request(CCR, Width::Byte, Some(0x11));
    assert_eq!(h.access(purge, true, true), (Reply::Ready(0), true));
    for set in 0..64 {
        assert_eq!(
            h.run(request(0x06000000 + set * 16, Width::Long, None)),
            0x37373737
        );
    }
    assert!(
        h.cache
            .sets
            .iter()
            .all(|set| set.lru != 0 && set.lines.iter().any(Option::is_some))
    );
    std::sync::Arc::make_mut(&mut h.ram)[..4].copy_from_slice(&0xaabbccdd_u32.to_be_bytes());
    assert_eq!(h.run(request(0x06000000, Width::Long, None)), 0x37373737);
    assert_eq!(h.access(purge, false, true), (Reply::Ready(0), false));
    assert!(h.cache.known && h.cache.ccr == 1);
    assert!(h.cache.sets.iter().all(|set| set == &Set::default()));
    assert_eq!(
        h.access(request(CCR, Width::Byte, None), true, true),
        (Reply::Ready(1), true)
    );
    h.roundtrip(digest);
    assert_eq!(h.run(request(0x06000000, Width::Long, None)), 0xaabbccdd);
    let before = h.cache.clone();
    h.cache.control(1).unwrap();
    assert_eq!(h.cache, before);
    for value in [0x17, 0x39, 0x20] {
        let before = h.clone();
        assert_eq!(
            h.access(request(CCR, Width::Byte, Some(value)), true, true),
            (Reply::Fault(BusError::CacheControlUnavailable), true)
        );
        assert!(h == before);
    }
    for req in [
        request(CCR, Width::Word, None),
        Request {
            kind: AccessKind::Fetch,
            ..request(CCR, Width::Byte, None)
        },
    ] {
        let before = h.clone();
        assert!(matches!(h.access(req, true, true), (Reply::Fault(_), true)));
        assert!(h == before);
    }
    h.cache.control(0).unwrap();
    assert_eq!(h.cache.sets, before.sets);
    h.cache.control(1).unwrap();
    h.cache.control(0x10).unwrap();
    assert_eq!(h.cache.ccr, 0);
    assert!(h.cache.sets.iter().all(|set| set == &Set::default()));
    h.cache.control(1).unwrap();

    let miss = request(0x06000400, Width::Long, None);
    assert!(matches!(
        h.access(miss, false, true).0,
        Reply::Pending { .. }
    ));
    assert!(matches!(
        h.access(miss, true, false).0,
        Reply::Pending { .. }
    ));
    assert_eq!(h.cache.fill.unwrap().count, 1);
    h.roundtrip(digest);
    let before = h.clone();
    assert_eq!(
        h.cache.preflight_control(0x11),
        Err(BusError::InvalidContinuation)
    );
    assert_eq!(h.cache.control(0x11), Err(BusError::InvalidContinuation));
    assert_eq!(
        h.access(purge, true, true),
        (Reply::Fault(BusError::InvalidContinuation), true)
    );
    assert_eq!(
        h.access(purge, true, false),
        (Reply::Fault(BusError::InvalidContinuation), true)
    );
    assert!(h == before);
    for _ in 0..2 {
        assert!(matches!(
            h.access(miss, true, false).0,
            Reply::Pending { .. }
        ));
    }
    assert_eq!(h.access(miss, true, false).0, Reply::Ready(0x37373737));
    h.rv = true;
    assert_eq!(h.access(purge, true, true), (Reply::Ready(0), true));
    let cart = request(0x02200001, Width::Byte, None);
    assert!(matches!(
        h.access(cart, true, true),
        (Reply::Pending { .. }, true)
    ));
    assert_eq!(h.cache.fill.unwrap().count, 0);
    h.roundtrip(digest);
    let before = h.clone();
    assert_eq!(
        h.access(purge, true, true),
        (Reply::Fault(BusError::InvalidContinuation), true)
    );
    assert!(h == before);
    h.rv = false;
    for _ in 0..3 {
        assert!(matches!(
            h.access(cart, true, false).0,
            Reply::Pending { .. }
        ));
    }
    assert_eq!(h.access(cart, true, false).0, Reply::Ready(0x82));
    h.roundtrip(digest);
    h.rv = true;
    let bypass = request(0x22200001, Width::Byte, None);
    assert!(matches!(
        h.access(bypass, true, true),
        (Reply::Pending { .. }, true)
    ));
    assert!(h.cache.fill.is_none() && h.cache.external == Some(bypass));
    let before = h.clone();
    assert_eq!(h.cache.control(0x11), Err(BusError::InvalidContinuation));
    assert_eq!(
        h.access(purge, true, true),
        (Reply::Fault(BusError::InvalidContinuation), true)
    );
    assert!(h == before);
    h.roundtrip(digest);
    h.rv = false;
    assert_eq!(h.access(bypass, true, false), (Reply::Ready(0x82), false));
    h.roundtrip(digest);
}

fn fixture() -> InstructionModel {
    let mut ram = vec![0; memory::SDRAM_BYTES];
    for (base, code) in [
        (
            0,
            &[
                0xd107_u16, 0xe011, 0x2100, 0xe02a, 0xe011, 0x2100, 0xe02b, 0xaffe, 0x0009,
            ][..],
        ),
        (
            0x100,
            &[0xd107_u16, 0xe011, 0x2100, 0xd107, 0x6012, 0xaffe, 0x0009][..],
        ),
    ] {
        for (index, opcode) in code.iter().enumerate() {
            ram[base + index * 2..base + index * 2 + 2].copy_from_slice(&opcode.to_be_bytes());
        }
        ram[base + 0x20..base + 0x24].copy_from_slice(&CCR.to_be_bytes());
    }
    ram[0x124..0x128].copy_from_slice(&0x06000400_u32.to_be_bytes());
    let boot = |pc: u32| {
        let mut bytes = vec![0; 256];
        bytes[..4].copy_from_slice(&pc.to_be_bytes());
        bytes[4..8].copy_from_slice(&0x0603f000_u32.to_be_bytes());
        bytes
    };
    let mut model =
        InstructionModel::new(boot(0x06000000), boot(0x06000100), ram, [0; 16]).unwrap();
    model.enable_cache().unwrap();
    model
}

fn guest_purge(digest: &mut Sha256) {
    let mut model = fixture();
    for _ in 0..64 {
        if model.registers(Processor::Master).pc == 0x0600000a && model.pending[0].is_none() {
            break;
        }
        model.advance(Processor::Master, true).unwrap();
    }
    assert_eq!(model.registers(Processor::Master).pc, 0x0600000a);
    assert!(model.cache.as_ref().unwrap()[0].hit(0x0600000a).is_some());
    for _ in 0..64 {
        if model.cache.as_ref().unwrap()[1]
            .fill
            .is_some_and(|fill| fill.request.address == 0x06000400 && fill.count == 1)
        {
            break;
        }
        model.advance(Processor::Slave, true).unwrap();
    }
    assert_eq!(model.cache.as_ref().unwrap()[1].fill.unwrap().count, 1);
    let peer = model.cpus[1].clone();
    let peer_cache = model.cache.as_ref().unwrap()[1].clone();
    let peer_pending = model.pending[1];
    let binding = model.bindings;
    assert!(matches!(
        model.advance(Processor::Master, false).unwrap(),
        Step::Instruction { opcode: 0x2100, .. }
    ));
    assert_eq!(model.registers(Processor::Master).pc, 0x0600000c);
    assert!(
        model.cache.as_ref().unwrap()[0]
            .sets
            .iter()
            .all(|set| set == &Set::default())
    );
    assert_eq!(model.cache.as_ref().unwrap()[0].ccr, 1);
    assert_eq!(model.cpus[1], peer);
    assert_eq!(model.cache.as_ref().unwrap()[1], peer_cache);
    assert_eq!(model.pending[1], peer_pending);
    assert_eq!(model.bindings, binding);
    let state = model.encode_state().unwrap();
    let mut restored = fixture();
    restored.decode_state(&state).unwrap();
    assert_eq!(restored, model);
    for grant in [false, true, false, true, true, true, false, true] {
        assert_eq!(
            model.advance(Processor::Master, grant),
            restored.advance(Processor::Master, grant)
        );
        assert_eq!(model, restored);
        model.encode_state().unwrap();
    }
    assert_eq!(model.registers(Processor::Master).r[0], 0x2b);
    digest.update(model.encode_state().unwrap());
}

pub(in crate::x32) fn contract(digest: &mut Sha256) {
    video_zero_guards();
    metadata_and_pending(digest);
    guest_purge(digest);
}

fn video_zero_guards() {
    for address in [0x040004c2, 0x040004c3, 0x040204c2, 0x040204c3] {
        let zero = request(address, Width::Byte, Some(0));
        let error = Err(BusError::CacheLineUnavailable(address));
        let mut cache = Cache::default();
        let before = cache.clone();
        assert_eq!(cache.preflight_video_write(zero), Ok(()));
        assert_eq!(cache, before);
        assert_eq!(
            cache.preflight_video_write(Request {
                write: None,
                ..zero
            }),
            error
        );
        assert_eq!(cache, before);
        cache.control(0x11).unwrap();
        let before = cache.clone();
        assert_eq!(cache.preflight_video_write(zero), Ok(()));
        assert_eq!(cache, before);
        cache.sets[index(address)].lines[0] = Some(Line {
            tag: tag(address),
            data: [0xab; 16],
        });
        let before = cache.clone();
        assert_eq!(
            cache.preflight_video_write(zero),
            if address & 0x20000 == 0 {
                Ok(())
            } else {
                error
            }
        );
        assert_eq!(cache, before);
        cache.control(0x11).unwrap();
        cache.external = Some(request(0x26000000, Width::Long, None));
        let before = cache.clone();
        assert_eq!(cache.preflight_video_write(zero), error);
        assert_eq!(cache, before);
        cache.external = None;
        cache.fill = Some(Fill {
            request: request(0x06000000, Width::Long, None),
            way: 0,
            count: 0,
            data: [0; 16],
        });
        let before = cache.clone();
        assert_eq!(cache.preflight_video_write(zero), error);
        assert_eq!(cache, before);
    }
}
