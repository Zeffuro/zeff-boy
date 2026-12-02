use super::*;

fn expected(bytes: &[u8], offset: usize, width: Width) -> u32 {
    match width {
        Width::Byte => u32::from(bytes[offset]),
        Width::Word => u32::from(u16::from_be_bytes(
            bytes[offset..offset + 2].try_into().unwrap(),
        )),
        Width::Long => u32::from_be_bytes(bytes[offset..offset + 4].try_into().unwrap()),
    }
}

fn span_contract(length: usize) {
    let bytes: Vec<_> = (0..length)
        .map(|index| (index as u8).wrapping_mul(37).wrapping_add(0x91))
        .collect();
    let mut ram: Arc<[u8]> = vec![0xa5; SDRAM_BYTES].into();
    let mut comm = [0x5a; 16];
    let mut pending = None;
    let mut port = Port {
        boot: &[],
        cartridge: &bytes,
        binding: 1,
        sdram: &mut ram,
        communication: &mut comm,
        pending: &mut pending,
        granted: true,
    };
    for base in [0x02000000, 0x22000000] {
        for width in [Width::Byte, Width::Word, Width::Long] {
            let size = width.bytes() as usize;
            if size <= length {
                for offset in [0, (length - size) / size * size] {
                    port.granted = true;
                    assert_eq!(
                        port.begin(request(base + offset as u32, width, None)),
                        Reply::Ready(expected(&bytes, offset, width))
                    );
                    port.granted = true;
                    assert_eq!(
                        port.begin(request(base + offset as u32, width, Some(u32::MAX))),
                        Reply::Fault(BusError::ReadOnly(base + offset as u32))
                    );
                    assert!(port.granted && port.pending.is_none());
                }
            }
            let bad = length / size * size;
            port.granted = false;
            assert_eq!(
                port.begin(request(base + bad as u32, width, None)),
                Reply::Fault(BusError::UnmodeledAddress(base + bad as u32))
            );
            assert!(!port.granted && port.pending.is_none());
        }
    }
    for address in [
        0x02400000, 0x22400000, 0x03fffffc, 0x23fffffc, 0x42000000, 0xa2000000,
    ] {
        assert_eq!(
            port.begin(request(address, Width::Long, None)),
            Reply::Fault(BusError::UnmodeledAddress(address))
        );
        assert!(port.pending.is_none());
    }
    for (address, width) in [(0x22000001, Width::Word), (0x02000002, Width::Long)] {
        assert_eq!(
            port.begin(request(address, width, None)),
            Reply::Fault(BusError::Misaligned(address))
        );
    }
    assert!(port.sdram.iter().all(|value| *value == 0xa5));
    assert_eq!(*port.communication, [0x5a; 16]);
    if length >= 4 {
        let held = request(0x22000000, Width::Long, None);
        assert_eq!(
            port.begin(held),
            Reply::Pending {
                token: 1,
                wait_ticks: 0
            }
        );
        assert_eq!(
            port.poll(held, 1),
            Reply::Pending {
                token: 1,
                wait_ticks: 0
            }
        );
        port.granted = true;
        assert_eq!(
            port.poll(held, 1),
            Reply::Ready(expected(&bytes, 0, Width::Long))
        );
        assert!(port.pending.is_none());
        port.cartridge = &[];
        assert_eq!(
            port.begin(held),
            Reply::Fault(BusError::UnmodeledAddress(held.address))
        );
    }
}

pub(super) fn contract() {
    for length in [1, 3, 4, 7, 0x400000] {
        span_contract(length);
    }
    let image: Arc<[u8]> = vec![0x91, 0xa2, 0xb3, 0xc4, 0xd5, 0xe6, 0xf7].into();
    for length in [0, 0x400001] {
        let mut model = fresh();
        let before = model.clone();
        assert!(model.bind_cartridge(vec![0; length].into()).is_err());
        assert_eq!(model, before);
    }
    for complete in [false, true] {
        let mut model = fresh();
        if complete {
            retire(&mut model, Processor::Master);
        } else {
            model.advance(Processor::Master, false).unwrap();
        }
        let before = model.clone();
        assert!(model.bind_cartridge(Arc::clone(&image)).is_err());
        assert_eq!(model, before);
    }
    let mut model = fresh();
    let legacy = model.encode_state().unwrap();
    model.bind_cartridge(Arc::clone(&image)).unwrap();
    assert!(Arc::ptr_eq(model.cartridge.as_ref().unwrap(), &image));
    model.validate_cartridge(&image).unwrap();
    assert!(
        model
            .validate_cartridge(&Arc::from(image.to_vec()))
            .is_err()
    );
    let before = model.clone();
    assert!(model.bind_cartridge(Arc::clone(&image)).is_err());
    assert_eq!(model, before);
    assert!(model.decode_state(&legacy).is_err());
    assert_eq!(model, before);
    let bound = model.encode_state().unwrap();
    assert!(bound.len() < SDRAM_BYTES + 2048);
    let mut absent = fresh();
    let before = absent.clone();
    assert!(absent.decode_state(&bound).is_err());
    assert_eq!(absent, before);
    let mut changed = image.to_vec();
    changed[3] ^= 1;
    let mut foreign = fresh();
    foreign.bind_cartridge(changed.into()).unwrap();
    let before = foreign.clone();
    assert!(foreign.decode_state(&bound).is_err());
    assert_eq!(foreign, before);
    let mut restored = fresh();
    restored.bind_cartridge(Arc::clone(&image)).unwrap();
    restored.decode_state(&bound).unwrap();
    assert_eq!(restored, model);
}
