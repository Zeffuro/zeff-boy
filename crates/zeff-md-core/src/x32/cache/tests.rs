use super::*;
use crate::x32::BusError;
use zeff_sh2::bus::{Bus, Reply};
mod boot_write;
mod cow;
mod ram;
mod state;
mod two_way;

#[derive(Clone)]
struct Harness {
    cache: Cache,
    pending: Option<Request>,
    ram: std::sync::Arc<[u8]>,
    boot: Vec<u8>,
    rom: Vec<u8>,
    comm: [u8; 16],
}

impl Harness {
    fn new() -> Self {
        Self {
            cache: Cache::default(),
            pending: None,
            ram: (0..memory::SDRAM_BYTES).map(|i| i as u8).collect(),
            boot: vec![0x91; 64],
            rom: vec![0x82; 64],
            comm: [0; 16],
        }
    }
    fn access(&mut self, request: Request, granted: bool) -> Reply<BusError> {
        let polling = self.pending.is_some();
        let mut port = Port {
            sdram_write_through: false,
            rom_rv: false,
            boot: &self.boot,
            save: None,
            cartridge: &self.rom,
            binding: 1,
            sdram: &mut self.ram,
            communication: &mut self.comm,
            pending: &mut self.pending,
            cache: &mut self.cache,
            granted,
        };
        if polling {
            port.poll(request, 1)
        } else {
            port.begin(request)
        }
    }
    fn control(&mut self, value: u8) -> Reply<BusError> {
        self.access(request(CCR, Width::Byte, Some(u32::from(value))), false)
    }
    fn run(&mut self, request: Request) -> (u32, Vec<u32>) {
        let first = self.access(request, false);
        let mut addresses = Vec::new();
        if let Reply::Ready(value) = first {
            return (value, addresses);
        }
        assert!(matches!(
            first,
            Reply::Pending {
                token: 1,
                wait_ticks: 0
            }
        ));
        for _ in 0..5 {
            addresses.push(self.cache.external.unwrap().address);
            match self.access(request, true) {
                Reply::Ready(value) => return (value, addresses),
                Reply::Pending {
                    token: 1,
                    wait_ticks: 0,
                } => {}
                other => panic!("cache service {other:?}"),
            }
        }
        panic!("bounded fill");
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

fn controls() {
    let mut h = Harness::new();
    assert_eq!(
        h.access(request(CCR, Width::Byte, None), false),
        Reply::Ready(0)
    );
    let before = h.cache.clone();
    assert_eq!(h.control(1), Reply::Fault(BusError::CacheNeedsPurge));
    assert_eq!(h.cache, before);
    for value in [0x28, 0x20] {
        assert_eq!(
            h.control(value),
            Reply::Fault(BusError::CacheControlUnavailable)
        );
        assert_eq!(h.cache, before);
    }
    assert!(matches!(
        h.access(request(CCR, Width::Word, None), true),
        Reply::Fault(_)
    ));
    assert_eq!(h.control(0x11), Reply::Ready(0));
    assert_eq!(
        h.access(request(CCR, Width::Byte, None), false),
        Reply::Ready(1)
    );
    let before = h.cache.clone();
    assert_eq!(
        h.control(0x17),
        Reply::Fault(BusError::CacheControlUnavailable)
    );
    assert_eq!(h.cache, before);
    assert_eq!(h.control(0), Reply::Ready(0));
    assert_eq!(h.control(0xd0), Reply::Ready(0));
    assert_eq!(
        h.access(request(CCR, Width::Byte, None), false),
        Reply::Ready(0xc0)
    );
    assert!(
        h.cache
            .sets
            .iter()
            .all(|set| set.lru == 0 && set.lines.iter().all(Option::is_none))
    );
}

fn fills_and_writes() {
    let mut h = Harness::new();
    h.control(0x11);
    let address = 0x06000000;
    let (value, order) = h.run(request(address, Width::Long, None));
    assert_eq!(value, 0x00010203);
    assert_eq!(order, [address + 4, address + 8, address + 12, address]);
    assert_eq!(h.run(request(address + 1, Width::Byte, None)), (1, vec![]));
    assert_eq!(
        h.run(request(address + 2, Width::Word, None)),
        (0x0203, vec![])
    );
    let before = h.cache.clone();
    std::sync::Arc::make_mut(&mut h.ram)[..4].copy_from_slice(&0xaabbccdd_u32.to_be_bytes());
    assert_eq!(
        h.run(request(0x26000000, Width::Long, None)),
        (0xaabbccdd, vec![0x26000000])
    );
    assert_eq!(h.cache, before);
    assert_eq!(h.run(request(address, Width::Long, None)).0, 0x00010203);
    let before = h.cache.clone();
    let ram = h.ram.clone();
    assert_eq!(
        h.access(request(0x26000000, Width::Long, Some(0)), false),
        Reply::Fault(BusError::CacheThroughWriteHitUnavailable)
    );
    assert_eq!(h.cache, before);
    assert_eq!(h.ram, ram);
    let write = request(address, Width::Long, Some(0x12345678));
    assert!(matches!(h.access(write, false), Reply::Pending { .. }));
    assert_eq!(h.cache.sets, before.sets);
    assert_eq!(h.ram, ram);
    assert_eq!(h.access(write, true), Reply::Ready(0));
    assert_eq!(&h.ram[..4], &[0x12, 0x34, 0x56, 0x78]);
    assert_eq!(
        h.run(request(address, Width::Long, None)),
        (0x12345678, vec![])
    );
    let before = h.cache.clone();
    assert_eq!(
        h.run(request(address + 0x400, Width::Long, Some(0xabcdef98))),
        (0, vec![address + 0x400])
    );
    assert_eq!(h.cache, before);
    h.control(0);
    h.control(0x10);
    h.control(1);
    let (_, order) = h.run(request(address + 8, Width::Long, None));
    assert_eq!(order, [address + 12, address, address + 4, address + 8]);
    for (resource, expected) in [(0, 0x91919191), (0x02000000, 0x82828282)] {
        assert_eq!(h.run(request(resource, Width::Long, None)).0, expected);
        let before = h.cache.clone();
        assert_eq!(
            h.access(request(resource, Width::Long, Some(0)), true),
            if resource == 0 {
                Reply::Ready(0)
            } else {
                Reply::Fault(BusError::ReadOnly(resource))
            }
        );
        assert_eq!(h.cache, before);
    }
}

fn replacement() {
    let mut h = Harness::new();
    h.control(0x11);
    for (i, way) in [3, 2, 1, 0].into_iter().enumerate() {
        let address = 0x06000000 + i as u32 * 0x400;
        h.run(request(address, Width::Long, None));
        assert_eq!(h.cache.sets[0].lines[way].unwrap().tag, tag(address));
    }
    assert_eq!(h.cache.sets[0].lru, 0);
    h.run(request(0x06001000, Width::Long, None));
    assert_eq!(h.cache.sets[0].lines[3].unwrap().tag, tag(0x06001000));
    for (flags, inhibited, allocated) in [
        (3, AccessKind::Fetch, AccessKind::Data),
        (5, AccessKind::Data, AccessKind::Fetch),
    ] {
        assert_eq!(h.control(h.cache.ccr & !1), Reply::Ready(0));
        assert_eq!(h.control(0x11), Reply::Ready(0));
        h.run(request(0x06001000, Width::Long, None));
        assert_eq!(h.control(0), Reply::Ready(0));
        assert_eq!(h.control(flags), Reply::Ready(0));
        let before = h.cache.clone();
        let mut miss = request(0x06002000, Width::Long, None);
        miss.kind = inhibited;
        assert_eq!(h.run(miss).1, [0x06002000]);
        assert_eq!(h.cache, before);
        miss.address = 0x06001000;
        assert!(h.run(miss).1.is_empty());
        miss.address = 0x06003000;
        miss.kind = allocated;
        assert_eq!(h.run(miss).1.len(), 4);
    }
    assert_eq!(h.control(h.cache.ccr & !1), Reply::Ready(0));
    assert_eq!(h.control(7), Reply::Ready(0));
    assert_eq!(
        h.run(request(0x06003000, Width::Long, Some(0x12345678))).1,
        [0x06003000]
    );
    assert_eq!(
        h.run(request(0x06003000, Width::Long, None)),
        (0x12345678, vec![])
    );
    h.control(6);
    h.control(0x11);
    assert!(
        h.cache
            .sets
            .iter()
            .all(|set| set.lines.iter().all(Option::is_none) && set.lru == 0)
    );
    h.rom.truncate(7);
    assert_eq!(
        h.access(request(0x02000000, Width::Byte, None), false),
        Reply::Fault(BusError::CacheLineUnavailable(0x02000000))
    );
    assert!(h.pending.is_none() && h.cache.fill.is_none());
    h.control(0);
    h.control(4);
    h.control(5);
    assert_eq!(
        h.run(request(0x02000000, Width::Byte, None)),
        (0x82, vec![0x02000000])
    );
    assert!(matches!(
        h.access(request(0x4020, Width::Word, None), true),
        Reply::Fault(BusError::CacheLineUnavailable(_))
    ));
}

pub(in crate::x32) fn contract() {
    two_way::contract();
    ram::contract();
    cow::contract();
    controls();
    fills_and_writes();
    replacement();
    state::contract();
    boot_write::contract();
}
