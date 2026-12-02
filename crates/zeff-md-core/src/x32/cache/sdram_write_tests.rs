use super::*;
use crate::x32::{BusError, InstructionModel, Processor};
use sha2::{Digest, Sha256};
use zeff_emu_common::save_state::{StateReader, StateWriter};
use zeff_sh2::bus::{Bus, Reply};

#[derive(Clone, Debug, PartialEq, Eq)]
struct Harness {
    cache: Cache,
    pending: Option<Request>,
    ram: std::sync::Arc<[u8]>,
    comm: [u8; 16],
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
        let mut ram = vec![0x37; memory::SDRAM_BYTES];
        ram[0x1004..0x1008].copy_from_slice(&0x11223344_u32.to_be_bytes());
        let mut cache = Cache::default();
        cache.control(0x11).unwrap();
        Self {
            cache,
            pending: None,
            ram: ram.into(),
            comm: [0; 16],
        }
    }
    fn access(&mut self, request: Request, grant: bool, enabled: bool) -> (Reply<BusError>, bool) {
        let polling = self.pending.is_some();
        let mut port = Port {
            sdram_write_through: enabled,
            rom_rv: false,
            boot: &[0; 512],
            cartridge: &[0x82; 64],
            save: None,
            binding: 1,
            sdram: &mut self.ram,
            communication: &mut self.comm,
            pending: &mut self.pending,
            cache: &mut self.cache,
            granted: grant,
        };
        let result = if polling {
            port.poll(request, 1)
        } else {
            port.begin(request)
        };
        (result, port.granted)
    }
    fn run(&mut self, request: Request) -> u32 {
        for _ in 0..5 {
            match self.access(request, true, true).0 {
                Reply::Ready(value) => return value,
                Reply::Pending { token: 1, .. } => {}
                other => panic!("bounded SDRAM transfer {other:?}"),
            }
        }
        panic!("SDRAM refill bound");
    }
}

fn port_contract(digest: &mut Sha256) {
    for (width, old, new, bytes) in [
        (Width::Byte, 0x11, 0xdd, &[0xdd][..]),
        (Width::Word, 0x1122, 0xccdd, &[0xcc, 0xdd][..]),
        (
            Width::Long,
            0x11223344,
            0xaabbccdd,
            &[0xaa, 0xbb, 0xcc, 0xdd][..],
        ),
    ] {
        let mut h = Harness::new();
        h.run(request(0x06001004, Width::Long, None));
        h.run(request(0x06001404, Width::Long, None));
        let way = h.cache.hit(0x06001004).unwrap();
        let before = h.clone();
        let store = request(0x26001004, width, Some(0xaabbccdd));
        assert_eq!(
            h.access(store, false, true),
            (
                Reply::Pending {
                    token: 1,
                    wait_ticks: 0
                },
                false
            )
        );
        assert_eq!(h.cache.sets, before.cache.sets);
        assert_eq!(h.ram, before.ram);
        assert!(h.cache.validate(&[0; 512], &[0x82; 64], h.pending).is_err());
        h.cache
            .validate_with_policy(&[0; 512], &[0x82; 64], h.pending, None, true)
            .unwrap();
        let mut writer = StateWriter::new();
        h.cache.write_state(&mut writer);
        let state = writer.into_bytes();
        assert_eq!(
            Cache::read_state(&mut StateReader::new(&state)).unwrap(),
            h.cache
        );
        digest.update(state);
        let held = h.clone();
        assert_eq!(
            h.access(store, false, true),
            (
                Reply::Pending {
                    token: 1,
                    wait_ticks: 0
                },
                false
            )
        );
        assert_eq!(h, held);
        assert_eq!(h.access(store, true, true), (Reply::Ready(0), false));
        let mut expected = before.cache;
        expected.sets[index(store.address)].lru =
            touch(expected.sets[index(store.address)].lru, way);
        assert_ne!(
            expected.sets[index(store.address)].lru,
            held.cache.sets[index(store.address)].lru
        );
        assert_eq!(h.cache, expected);
        assert_eq!(&h.ram[0x1004..0x1004 + bytes.len()], bytes);
        assert_eq!(h.run(request(0x06001004, width, None)), old);
        assert_eq!(h.run(request(0x26001004, width, None)), new);
        h.run(request(CCR, Width::Byte, Some(0x11)));
        assert_eq!(h.run(request(0x06001004, width, None)), new);
    }
    let mut h = Harness::new();
    h.run(request(0x06001004, Width::Long, None));
    let store = request(0x26001004, Width::Long, Some(7));
    let before = h.clone();
    assert_eq!(
        h.access(store, true, false),
        (
            Reply::Fault(BusError::CacheThroughWriteHitUnavailable),
            true
        )
    );
    assert_eq!(h, before);
    for kind in [
        AccessKind::Stack,
        AccessKind::Fetch,
        AccessKind::Vector,
        AccessKind::ResetVector,
    ] {
        assert_eq!(
            h.access(Request { kind, ..store }, true, true),
            (
                Reply::Fault(BusError::CacheThroughWriteHitUnavailable),
                true
            )
        );
        assert_eq!(h, before);
    }
    for invalid in [
        request(0x26001005, Width::Word, Some(1)),
        request(0x26040000, Width::Byte, Some(1)),
        request(0x20004100, Width::Word, Some(0)),
        request(0x22000000, Width::Long, Some(0)),
    ] {
        assert!(matches!(
            h.access(invalid, true, true),
            (Reply::Fault(_), true)
        ));
        assert_eq!(h, before);
    }
}

fn fixture(enabled: bool) -> InstructionModel {
    let mut boot = vec![0; 512];
    boot[..4].copy_from_slice(&0x100_u32.to_be_bytes());
    boot[4..8].copy_from_slice(&0x2603fff0_u32.to_be_bytes());
    for (i, opcode) in [
        0xd10f_u16, 0xe011, 0x2100, 0xd20f, 0x6322, 0xd40f, 0xe055, 0x2402, 0x6522, 0x6642, 0xe011,
        0x2100, 0x6722, 0xaffe, 0x0009,
    ]
    .into_iter()
    .enumerate()
    {
        boot[0x100 + i * 2..0x102 + i * 2].copy_from_slice(&opcode.to_be_bytes());
    }
    for (offset, value) in [(0x140, CCR), (0x144, 0x06001000), (0x148, 0x26001000)] {
        boot[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
    }
    let mut ram = vec![0x37; memory::SDRAM_BYTES];
    ram[0x1000..0x1004].copy_from_slice(&0x11223344_u32.to_be_bytes());
    let mut m = InstructionModel::new(boot.clone(), boot, ram, [0; 16]).unwrap();
    m.enable_cache().unwrap();
    if enabled {
        m.enable_sdram_write_through().unwrap();
    }
    m
}
fn until(m: &mut InstructionModel, role: Processor, pc: u32) {
    for _ in 0..128 {
        if m.registers(role).pc == pc && m.pending[role.index()].is_none() {
            return;
        }
        m.advance(role, true).unwrap();
    }
    panic!("bounded guest PC {pc:08x}");
}
fn guest_contract(digest: &mut Sha256) {
    for role in [Processor::Master, Processor::Slave] {
        let mut m = fixture(true);
        let before = m.clone();
        assert!(m.enable_sdram_write_through().is_err());
        assert_eq!(m, before);
        until(&mut m, Processor::Master, 0x10a);
        until(&mut m, Processor::Slave, 0x10a);
        let i = role.index();
        let peer = 1 - i;
        let peer_cpu = m.cpus[peer].clone();
        let peer_cache = m.cache.as_ref().unwrap()[peer].clone();
        until(&mut m, role, 0x10e);
        let lines = m.cache.as_ref().unwrap()[i].sets.clone();
        let ram = m.sdram.clone();
        m.advance(role, false).unwrap();
        assert_eq!(
            m.pending[i],
            Some(request(0x26001000, Width::Long, Some(0x55)))
        );
        assert_eq!(m.cache.as_ref().unwrap()[i].sets, lines);
        assert_eq!(m.sdram, ram);
        let held = m.clone();
        m.advance(role, false).unwrap();
        assert_eq!(m, held);
        let bytes = m.encode_state().unwrap();
        let mut restored = fixture(true);
        restored.decode_state(&bytes).unwrap();
        assert_eq!(restored, m);
        let mut wrong = fixture(false);
        let before = wrong.clone();
        assert!(wrong.decode_state(&bytes).is_err());
        assert_eq!(wrong, before);
        for grant in [false, true, false, true, true, false, true, true] {
            assert_eq!(m.advance(role, grant), restored.advance(role, grant));
            assert_eq!(m, restored);
            m.encode_state().unwrap();
        }
        until(&mut m, role, 0x11a);
        until(&mut restored, role, 0x11a);
        assert_eq!(m, restored);
        let regs = m.registers(role);
        assert_eq!(
            [regs.r[3], regs.r[5], regs.r[6], regs.r[7]],
            [0x11223344, 0x11223344, 0x55, 0x55]
        );
        assert_eq!(&m.sdram[0x1000..0x1004], &[0, 0, 0, 0x55]);
        assert_eq!(m.cpus[peer], peer_cpu);
        assert_eq!(m.cache.as_ref().unwrap()[peer], peer_cache);
        digest.update(m.encode_state().unwrap());
        m.reset_synthetic();
        assert!(m.sdram_write_through);
        let mut fresh = fixture(true);
        fresh.decode_state(&m.encode_state().unwrap()).unwrap();
        assert_eq!(m, fresh);
    }
    let mut m = fixture(false);
    m.advance(Processor::Master, false).unwrap();
    let before = m.clone();
    assert!(m.enable_sdram_write_through().is_err());
    assert_eq!(m, before);
}
pub(in crate::x32) fn contract(digest: &mut Sha256) {
    port_contract(digest);
    guest_contract(digest);
}
