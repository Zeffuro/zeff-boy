use super::*;
use crate::x32::{InstructionModel, Processor, SDRAM_BYTES};
use sha2::{Digest, Sha256};
use zeff_sh2::{
    Step,
    bus::{Bus, Reply},
};
mod guest;

fn request(address: u32, write: Option<u32>) -> Request {
    Request {
        address,
        write,
        width: if address < 0xffffff00 {
            Width::Byte
        } else {
            Width::Long
        },
        kind: AccessKind::Data,
    }
}
fn access(
    model: &mut InstructionModel,
    id: usize,
    grant: bool,
    request: Request,
) -> Reply<BusError> {
    let mut port = super::super::port::Port {
        inner: crate::x32::cache::Port {
            sdram_write_through: false,
            rom_rv: false,
            boot: &model.boot[id],
            cartridge: &[],
            save: None,
            binding: model.bindings[id],
            sdram: &mut model.sdram,
            communication: &mut model.communication,
            pending: &mut model.pending[id],
            cache: &mut model.cache.as_mut().unwrap()[id],
            granted: grant,
        },
        controller: model.initialization.as_mut().unwrap(),
        processor: id,
    };
    let reply = port.begin(request);
    assert_eq!(port.inner.granted, grant);
    reply
}
fn factory() -> InstructionModel {
    let mut boot = vec![0; 0x400];
    for (at, value) in [
        (0, 0x100_u32),
        (4, 0x2603fff0),
        (8, 0x100),
        (12, 0x2603fff0),
        (0x300, 0xffffffb0),
    ] {
        boot[at..at + 4].copy_from_slice(&value.to_be_bytes());
    }
    for (i, op) in [0xd17f_u16, 0x6012, 0xe001, 0x2102, 0xaffe, 9]
        .into_iter()
        .enumerate()
    {
        boot[0x100 + i * 2..0x102 + i * 2].copy_from_slice(&op.to_be_bytes());
    }
    let mut m = InstructionModel::new(boot.clone(), boot, vec![0; SDRAM_BYTES], [0; 16]).unwrap();
    m.enable_cache().unwrap();
    m.enable_initialization().unwrap();
    m
}
fn retire(m: &mut InstructionModel) -> Step {
    (0..16)
        .find_map(|_| {
            let step = m.advance(Processor::Master, true).unwrap();
            (!matches!(step, Step::Waiting { .. })).then_some(step)
        })
        .unwrap()
}
fn future(m: &InstructionModel, digest: &mut Sha256) {
    let bytes = m.encode_state().unwrap();
    let mut copy = factory();
    copy.decode_state(&bytes).unwrap();
    assert_eq!(&copy, m);
    let mut source = m.clone();
    for ticks in [0, 1, 8, 128] {
        source.advance_initialization_clocks(ticks).unwrap();
        copy.advance_initialization_clocks(ticks).unwrap();
        assert_eq!(
            source.advance(Processor::Master, true),
            copy.advance(Processor::Master, true)
        );
        assert_eq!(source, copy);
        digest.update(source.encode_state().unwrap());
    }
}
fn reject(m: &mut InstructionModel, bytes: &[u8]) {
    let before = m.clone();
    assert!(m.decode_state(bytes).is_err());
    assert_eq!(*m, before);
}
pub(in crate::x32::initialization) fn contract() {
    let mut digest = Sha256::new();
    let mut m = factory();
    let legacy = m.encode_state().unwrap();
    for id in 0..2 {
        for grant in [false, true] {
            for a in [0xffffff8c, 0xffffff9c, 0xffffffb0, 0xfffffe71, 0xfffffe72] {
                assert_eq!(access(&mut m, id, grant, request(a, None)), Reply::Ready(0));
            }
            for a in [
                0xffffff80, 0xffffff84, 0xffffff88, 0xffffffa0, 0xffffff90, 0xffffff94, 0xffffff98,
                0xffffffa8,
            ] {
                let before = m.clone();
                assert_eq!(
                    access(&mut m, id, grant, request(a, None)),
                    Reply::Fault(BusError::DmacUninitialized(a))
                );
                assert_eq!(m, before);
            }
        }
    }
    assert_eq!(m.encode_state().unwrap(), legacy);
    assert!(matches!(retire(&mut m), Step::Reset(_)));
    for _ in 0..4 {
        assert!(matches!(retire(&mut m), Step::Instruction { .. }));
    }
    assert_eq!(m.registers(Processor::Master).pc, 0x108);
    assert_eq!(
        access(&mut m, 0, false, request(0xffffffb0, None)),
        Reply::Ready(1)
    );
    assert_eq!(
        access(&mut m, 1, true, request(0xffffffb0, None)),
        Reply::Ready(0)
    );
    let before = m.clone();
    assert_eq!(
        access(&mut m, 0, true, request(0xffffff8c, Some(1))),
        Reply::Fault(BusError::DmacTransferUnavailable)
    );
    assert_eq!(m, before);
    assert_eq!(
        access(&mut m, 0, false, request(0xffffffb0, Some(0))),
        Reply::Ready(0)
    );
    assert_eq!(
        access(&mut m, 0, false, request(0xffffff8c, Some(0x44e1))),
        Reply::Ready(0)
    );
    m.advance_initialization_clocks(10000).unwrap();
    assert_eq!(
        access(&mut m, 0, false, request(0xffffff8c, None)),
        Reply::Ready(0x44e1)
    );
    let before = m.clone();
    assert_eq!(
        access(&mut m, 0, true, request(0xffffffb0, Some(1))),
        Reply::Fault(BusError::DmacTransferUnavailable)
    );
    assert_eq!(m, before);
    assert!(matches!(
        access(&mut m, 0, false, request(0xfffffe71, Some(1))),
        Reply::Fault(_)
    ));
    assert_eq!(
        access(&mut m, 0, false, request(0xffffff8c, Some(0x44e0))),
        Reply::Ready(0)
    );
    for id in 0..2 {
        for (a, v) in [
            (0xffffff80, 0x12345678),
            (0xffffff84, 0x87654321),
            (0xffffff88, 0xffffff),
            (0xffffffa0, 0x80),
            (0xffffff90, 0),
            (0xffffff94, 4),
            (0xffffff98, 0),
            (0xffffffa8, 0xff),
            (0xfffffe71, 1),
            (0xfffffe72, 2),
        ] {
            assert_eq!(
                access(&mut m, id, false, request(a, Some(v))),
                Reply::Ready(0)
            );
            assert_eq!(access(&mut m, id, true, request(a, None)), Reply::Ready(v));
        }
    }
    for (a, v) in [
        (0xffffffb0, 2),
        (0xffffffb0, 4),
        (0xffffffb0, 16),
        (0xffffff8c, 2),
        (0xffffff8c, 0x3000),
        (0xffffff8c, 0xc000),
        (0xffffff88, 0x1000000),
        (0xffffffa0, 0x100),
        (0xfffffe71, 3),
    ] {
        let before = m.clone();
        assert!(matches!(
            access(&mut m, 0, true, request(a, Some(v))),
            Reply::Fault(_)
        ));
        assert_eq!(m, before);
    }
    for bad in [
        Request {
            width: Width::Word,
            ..request(0xffffff8c, None)
        },
        Request {
            width: Width::Byte,
            ..request(0xffffffb0, None)
        },
        Request {
            width: Width::Long,
            ..request(0xfffffe71, None)
        },
        Request {
            kind: AccessKind::Fetch,
            ..request(0xffffffb0, None)
        },
        request(0xffffffa4, None),
        request(0xffffffac, None),
        request(0xffffff81, None),
    ] {
        let before = m.clone();
        assert!(matches!(access(&mut m, 0, true, bad), Reply::Fault(_)));
        assert_eq!(m, before);
    }
    m.pending[0] = Some(request(0xffffffb0, None));
    let pending = m.clone();
    assert_eq!(
        access(&mut m, 0, false, request(0xffffffb0, Some(8))),
        Reply::Fault(BusError::InvalidContinuation)
    );
    assert_eq!(m, pending);
    m.pending[0] = None;
    future(&m, &mut digest);
    let mut simple = factory();
    assert_eq!(
        access(&mut simple, 0, false, request(0xffffffb0, Some(1))),
        Reply::Ready(0)
    );
    let bytes = simple.encode_state().unwrap();
    let at = legacy.len();
    assert_eq!(&bytes[..at], legacy);
    assert_eq!(&bytes[at..at + 8], b"X32DMA01");
    for end in at + 1..bytes.len() {
        reject(&mut simple, &bytes[..end]);
    }
    for (offset, v) in [(8, 2), (9, 1), (9, 2), (11, 3), (12, 16)] {
        let mut bad = bytes.clone();
        bad[at + offset] = v;
        reject(&mut simple, &bad);
    }
    let mut duplicate = bytes.clone();
    duplicate.extend_from_slice(&bytes[at..]);
    reject(&mut simple, &duplicate);
    let mut redundant = legacy.clone();
    redundant.extend_from_slice(b"X32DMA01");
    redundant.extend_from_slice(&[0; 18]);
    reject(&mut simple, &redundant);
    simple.decode_state(&legacy).unwrap();
    assert_eq!(simple, factory());
    assert_eq!(
        access(
            &mut simple,
            0,
            false,
            Request {
                address: 0xfffffe00,
                width: Width::Byte,
                write: Some(0x80),
                kind: AccessKind::Data
            }
        ),
        Reply::Ready(0)
    );
    assert_eq!(
        access(&mut simple, 0, false, request(0xffffffb0, Some(1))),
        Reply::Ready(0)
    );
    let mixed = simple.encode_state().unwrap();
    let sci = mixed.windows(8).position(|t| t == b"X32SCI01").unwrap();
    let dma = mixed.windows(8).position(|t| t == b"X32DMA01").unwrap();
    let mut swapped = mixed[..sci].to_vec();
    swapped.extend_from_slice(&mixed[dma..]);
    swapped.extend_from_slice(&mixed[sci..dma]);
    reject(&mut simple, &swapped);
    future(&simple, &mut digest);
    let mut bare = factory();
    bare.initialization = None;
    let mut unowned = bare.encode_state().unwrap();
    unowned.extend_from_slice(&bytes[at..]);
    reject(&mut bare, &unowned);
    m.restart_owners();
    assert_eq!(
        m.initialization.as_ref().unwrap().dmac,
        [Dmac::default(), Dmac::default()]
    );
    let receipt = digest
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    #[cfg(not(target_arch = "wasm32"))]
    println!("X32_455_DMAC_IDLE={receipt}");
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_test::console_log!("X32_455_DMAC_IDLE={receipt}");
    guest::contract();
    stop_and_rearm();
    shared_grants();
}

fn stop_and_rearm() {
    const SOURCE: u32 = SDRAM + 0x100;
    const DESTINATION: u32 = SDRAM + 0x200;
    const SAR: u32 = 0xffffff80;
    const DAR: u32 = 0xffffff84;
    const TCR: u32 = 0xffffff88;
    const CHCR: u32 = 0xffffff8c;
    const DMAOR: u32 = 0xffffffb0;
    const CONTROL: u32 = 0x5a01;
    let mut ram: Arc<[u8]> = vec![0; SDRAM_BYTES].into();
    Arc::make_mut(&mut ram)[0x100..0x108].copy_from_slice(b"DMA test");
    let mut dma = Dmac::default();
    for (address, value) in [
        (SAR, SOURCE),
        (DAR, DESTINATION),
        (TCR, 2),
        (DMAOR, 1),
        (0xffffff90, SOURCE),
        (0xffffff94, DESTINATION + 4),
        (0xffffff98, 1),
    ] {
        assert_eq!(
            dma.access(request(address, Some(value)), true, false),
            Ok(0)
        );
    }
    let inactive = dma.clone();
    assert_eq!(
        dma.access(request(CHCR, Some(CONTROL)), false, false),
        Err(BusError::DmacTransferUnavailable)
    );
    assert_eq!(dma, inactive);

    for (address, value, original) in [
        (SAR, SOURCE + 1, SOURCE),
        (DAR, 0x06000200, DESTINATION),
        (TCR, 0, 2),
        (SAR, SDRAM_END - 4, SOURCE),
    ] {
        assert_eq!(
            dma.access(request(address, Some(value)), true, false),
            Ok(0)
        );
        let before = dma.clone();
        assert_eq!(
            dma.access(request(CHCR, Some(CONTROL)), true, false),
            Err(BusError::DmacTransferUnavailable)
        );
        assert_eq!(dma, before);
        assert_eq!(
            dma.access(request(address, Some(original)), true, false),
            Ok(0)
        );
    }
    assert_eq!(dma.access(request(CHCR, Some(CONTROL)), true, false), Ok(0));
    let active = dma.clone();
    for (address, value) in [(0xffffff9c, CONTROL), (TCR, 1), (CHCR, 0x5a05)] {
        assert_eq!(
            dma.access(request(address, Some(value)), true, false),
            Err(BusError::DmacTransferUnavailable)
        );
        assert_eq!(dma, active);
    }
    assert!(!dma.service(true, &mut ram, None));
    assert_eq!(&ram[0x200..0x208], b"DMA \0\0\0\0");
    assert_eq!(dma.access(request(TCR, None), true, false), Ok(1));
    assert_eq!(dma.access(request(DMAOR, Some(0)), true, false), Ok(0));
    assert!(dma.service(true, &mut ram, None));
    assert_eq!(dma.access(request(CHCR, None), true, false), Ok(CONTROL));
    assert_eq!(&ram[0x200..0x208], b"DMA \0\0\0\0");
    assert_eq!(dma.access(request(DMAOR, Some(1)), true, false), Ok(0));
    assert!(!dma.service(true, &mut ram, None));
    assert_eq!(&ram[0x200..0x208], b"DMA test");
    assert_eq!(dma.access(request(CHCR, Some(CONTROL)), true, false), Ok(0));
    assert_eq!(
        dma.access(request(CHCR, None), true, false),
        Ok(CONTROL | 2)
    );
    let observed = dma.clone();
    assert_eq!(
        dma.access(request(CHCR, Some(CONTROL)), true, false),
        Err(BusError::DmacTransferUnavailable)
    );
    assert_eq!(dma, observed);
    assert_eq!(
        dma.access(request(CHCR, Some(CONTROL & !1)), true, false),
        Ok(0)
    );
    assert_eq!(
        dma.access(request(CHCR, None), true, false),
        Ok(CONTROL & !1)
    );
}

fn shared_grants() {
    let mut controller = Controller {
        mode: true,
        ..Controller::default()
    };
    for processor in 0..2 {
        controller.local[processor].configured = 0x7f;
        for (address, value) in [
            (0xffffff80, SDRAM + 0x100),
            (0xffffff84, SDRAM + 0x200),
            (0xffffff88, 1),
            (0xffffffb0, 1),
        ] {
            assert_eq!(
                controller.dmac_access(processor, request(address, Some(value))),
                Ok(0)
            );
        }
    }
    let enable = request(0xffffff8c, Some(0x5a01));
    assert_eq!(controller.dmac_access(0, enable), Ok(0));
    let armed = controller.clone();
    assert_eq!(
        controller.dmac_access(1, enable),
        Err(BusError::DmacTransferUnavailable)
    );
    assert_eq!(controller, armed);

    let mut invalid = armed;
    assert_eq!(invalid.dmac[1].access(enable, true, false), Ok(0));
    assert!(invalid.validate_dmac().is_err());
    let mut ram: Arc<[u8]> = vec![0; SDRAM_BYTES].into();
    controller.refresh = true;
    let granted = controller.service(true);
    assert!(!controller.service_dmac(0, granted, &mut ram));
    assert_eq!(
        controller.dmac[0].access(request(0xffffff88, None), true, false),
        Ok(1)
    );
    let granted = controller.service(true);
    assert!(!controller.service_dmac(0, granted, &mut ram));
    assert_eq!(controller.dmac_access(1, enable), Ok(0));
    controller.validate_dmac().unwrap();
}
