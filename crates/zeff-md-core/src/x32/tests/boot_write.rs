use super::*;

fn memory_contract() {
    let boot = image(0x200, false);
    let cartridge = [0x82; 32];
    let mut ram: Arc<[u8]> = vec![0x37; SDRAM_BYTES].into();
    let mut communication = [0x5a; COMM_BYTES];
    let mut pending = None;
    let mut port = Port {
        boot: &boot,
        cartridge: &cartridge,
        binding: 123,
        sdram: &mut ram,
        communication: &mut communication,
        pending: &mut pending,
        granted: false,
    };
    for base in [0, 0x20000000] {
        for width in [Width::Byte, Width::Word, Width::Long] {
            for offset in [
                0x13c,
                boot.len() as u32 - width.bytes(),
                0x81c,
                0x4000 - width.bytes(),
            ] {
                let address = base + offset;
                let held = request(address, width, Some(width.mask()));
                assert!(memory::boot_write_ignored(boot.len(), held));
                port.granted = false;
                assert_eq!(
                    port.begin(held),
                    Reply::Pending {
                        token: 1,
                        wait_ticks: 0
                    }
                );
                assert_eq!(*port.pending, Some(held));
                assert_eq!(
                    port.poll(held, 2),
                    Reply::Fault(BusError::InvalidContinuation)
                );
                assert_eq!(
                    port.poll(request(address, width, None), 1),
                    Reply::Fault(BusError::InvalidContinuation)
                );
                assert!(matches!(port.poll(held, 1), Reply::Pending { .. }));
                port.granted = true;
                assert_eq!(port.poll(held, 1), Reply::Ready(0));
                assert!(!port.granted && port.pending.is_none());
                port.granted = true;
                if offset as usize + width.bytes() as usize <= boot.len() {
                    let value = memory::read(&boot, offset as usize, width);
                    assert_eq!(
                        port.begin(request(address, width, None)),
                        Reply::Ready(value)
                    );
                } else {
                    for kind in [AccessKind::Data, AccessKind::Fetch] {
                        assert_eq!(
                            port.begin(Request {
                                kind,
                                ..request(address, width, None)
                            }),
                            Reply::Fault(BusError::UnmodeledAddress(address))
                        );
                    }
                }
            }
        }
    }
    for kind in [
        AccessKind::Fetch,
        AccessKind::Stack,
        AccessKind::Vector,
        AccessKind::ResetVector,
    ] {
        let rejected = Request {
            kind,
            ..request(0x13c, Width::Word, Some(0))
        };
        assert!(!memory::boot_write_ignored(boot.len(), rejected));
        port.granted = true;
        assert_eq!(
            port.begin(rejected),
            Reply::Fault(BusError::ReadOnly(0x13c))
        );
        assert!(port.granted && port.pending.is_none());
    }
    for (address, width, error) in [
        (0x13d, Width::Word, BusError::Misaligned(0x13d)),
        (0x13e, Width::Long, BusError::Misaligned(0x13e)),
        (0x4000, Width::Byte, BusError::UnmodeledAddress(0x4000)),
        (
            0x20004000,
            Width::Word,
            BusError::UnmodeledAddress(0x20004000),
        ),
        (0x02000000, Width::Long, BusError::ReadOnly(0x02000000)),
    ] {
        let rejected = request(address, width, Some(0));
        assert!(!memory::boot_write_ignored(boot.len(), rejected));
        port.granted = true;
        assert_eq!(port.begin(rejected), Reply::Fault(error));
        assert!(port.granted && port.pending.is_none());
    }
    assert_eq!(port.boot, boot);
    assert_eq!(port.cartridge, cartridge);
    assert!(port.sdram.iter().all(|value| *value == 0x37));
    assert_eq!(*port.communication, [0x5a; COMM_BYTES]);
}

fn fresh() -> InstructionModel {
    let mut boot = image(0x400, false);
    boot[16..20].copy_from_slice(&0x13c_u32.to_be_bytes());
    for (index, opcode) in [
        0xe300_u16, 0xe200, 0x6133, 0x7102, 0x6713, 0xa005, 0x6111, 0x5134, 0x302c, 0x0125, 0x7201,
        0x6171, 0x611f, 0x3213, 0x8ff7, 0x6023,
    ]
    .into_iter()
    .enumerate()
    {
        boot[0x100 + index * 2..0x102 + index * 2].copy_from_slice(&opcode.to_be_bytes());
    }
    InstructionModel::new(
        boot.clone(),
        boot,
        vec![0x37; SDRAM_BYTES],
        [0x5a; COMM_BYTES],
    )
    .unwrap()
}

fn instruction_contract() {
    for processor in [Processor::Master, Processor::Slave] {
        let mut model = fresh();
        let old = model.encode_state().unwrap();
        let boot = model.boot.clone();
        assert_eq!(&old[8..12], &1_u32.to_le_bytes());
        assert_eq!(
            retire(&mut model, processor),
            Step::Reset(ResetKind::PowerOn)
        );
        for _ in 0..16 {
            if model.registers(processor).pc == 0x112 {
                break;
            }
            assert!(matches!(
                retire(&mut model, processor),
                Step::Instruction { .. }
            ));
        }
        assert_eq!(model.registers(processor).pc, 0x112);
        assert_eq!(model.registers(processor).r[1], 0x13c);
        assert_eq!(model.registers(processor).r[2], 0);
        assert!(matches!(
            model.advance(processor, true).unwrap(),
            Step::Waiting {
                request: Request {
                    address: 0x13c,
                    width: Width::Word,
                    kind: AccessKind::Data,
                    write: Some(0),
                },
                ..
            }
        ));
        let bytes = model.encode_state().unwrap();
        let mut restored = fresh();
        restored.decode_state(&bytes).unwrap();
        assert_eq!(restored, model);
        assert!(matches!(
            model.advance(processor, false),
            Ok(Step::Waiting { .. })
        ));
        assert_eq!(model.encode_state().unwrap(), bytes);
        assert_eq!(
            model.advance(processor, true),
            restored.advance(processor, true)
        );
        assert_eq!(model, restored);
        assert_eq!(model.registers(processor).pc, 0x114);
        assert_eq!(model.boot, boot);
        assert!(model.sdram.iter().all(|value| *value == 0x37));
        assert_eq!(model.communication, [0x5a; COMM_BYTES]);
        let mut old_restored = fresh();
        old_restored.decode_state(&old).unwrap();
        assert_eq!(old_restored, fresh());
    }
}

fn long_factory(cached: bool) -> InstructionModel {
    let mut boot = image(0x200, false);
    for (index, opcode) in [0xd003_u16, 0xe200, 0xe800, 0x0286, 0xaffe, 0x0009]
        .into_iter()
        .enumerate()
    {
        boot[0x100 + index * 2..0x102 + index * 2].copy_from_slice(&opcode.to_be_bytes());
    }
    boot[0x110..0x114].copy_from_slice(&0x81c_u32.to_be_bytes());
    let mut model = InstructionModel::new(
        boot.clone(),
        boot,
        vec![0x37; SDRAM_BYTES],
        [0x5a; COMM_BYTES],
    )
    .unwrap();
    if cached {
        model.enable_cache().unwrap();
    }
    model
}

fn long_contract() {
    for cached in [false, true] {
        for processor in [Processor::Master, Processor::Slave] {
            let mut model = long_factory(cached);
            let boot = model.boot.clone();
            assert_eq!(
                retire(&mut model, processor),
                Step::Reset(ResetKind::PowerOn)
            );
            for _ in 0..3 {
                assert!(matches!(
                    retire(&mut model, processor),
                    Step::Instruction { .. }
                ));
            }
            assert_eq!(model.registers(processor).pc, 0x106);
            assert!(matches!(
                model.advance(processor, true).unwrap(),
                Step::Waiting {
                    request: Request {
                        address: 0x81c,
                        width: Width::Long,
                        kind: AccessKind::Data,
                        write: Some(0)
                    },
                    ..
                }
            ));
            let state = model.encode_state().unwrap();
            let mut restored = long_factory(cached);
            restored.decode_state(&state).unwrap();
            assert_eq!(restored, model);
            assert!(matches!(
                model.advance(processor, false),
                Ok(Step::Waiting { .. })
            ));
            assert_eq!(model.encode_state().unwrap(), state);
            assert_eq!(
                model.advance(processor, true),
                restored.advance(processor, true)
            );
            assert_eq!(model, restored);
            assert_eq!(model.registers(processor).pc, 0x108);
            assert_eq!(model.boot, boot);
            assert!(model.sdram.iter().all(|value| *value == 0x37));
            assert_eq!(model.communication, [0x5a; COMM_BYTES]);
        }
    }
}

pub(super) fn contract() {
    memory_contract();
    instruction_contract();
    long_contract();
}
