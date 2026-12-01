use super::*;
use zeff_emu_common::save_state::{StateReader, StateWriter};
use zeff_sh2::bus::SleepMode;

struct CapturedBus {
    binding: u64,
    opcode: u16,
}

impl Bus for CapturedBus {
    type Error = BusError;
    fn binding(&self) -> u64 {
        self.binding
    }
    fn begin(&mut self, request: Request) -> Reply<BusError> {
        if request.kind == AccessKind::Fetch {
            Reply::Ready(u32::from(self.opcode))
        } else {
            Reply::Pending {
                token: 1,
                wait_ticks: 0,
            }
        }
    }
    fn poll(&mut self, _: Request, _: u64) -> Reply<BusError> {
        unreachable!()
    }
    fn begin_tas(&mut self, _: u32) -> TasReply<BusError> {
        TasReply::Pending {
            token: 1,
            wait_ticks: 0,
        }
    }
    fn sleep_mode(&self) -> SleepMode {
        SleepMode::Normal
    }
}

fn cpu_blob(model: &InstructionModel, cpu: &[u8]) -> Vec<u8> {
    let bytes = model.encode_state().unwrap();
    let mut reader = StateReader::new(&bytes[44..]);
    reader.read_slice(zeff_sh2::MAX_STATE_BYTES).unwrap();
    let slave = reader.read_slice(zeff_sh2::MAX_STATE_BYTES).unwrap();
    let mut writer = StateWriter::new();
    writer.write_bytes(&bytes[..44]);
    writer.write_vec(cpu);
    writer.write_vec(slave);
    writer.write_bytes(&model.communication);
    writer.write_bytes(&model.sdram);
    writer.into_bytes()
}

fn reject(model: &InstructionModel, bytes: &[u8]) {
    let mut target = model.clone();
    assert!(target.decode_state(bytes).is_err());
    assert_eq!(&target, model);
}

pub(super) fn contract() {
    for (master, slave) in [(15, 16), (16, 15), (0x4001, 16), (16, 0x4001)] {
        assert!(
            InstructionModel::new(
                vec![0; master],
                vec![0; slave],
                vec![0; SDRAM_BYTES],
                [0; 16]
            )
            .is_err()
        );
    }
    for size in [SDRAM_BYTES - 1, SDRAM_BYTES + 1] {
        assert!(InstructionModel::new(vec![0; 16], vec![0; 16], vec![0; size], [0; 16]).is_err());
    }
    for size in [16, 0x4000] {
        assert!(
            InstructionModel::new(vec![0; size], vec![0; size], vec![0; SDRAM_BYTES], [0; 16])
                .is_ok()
        );
    }
    let a = InstructionModel::new(vec![0; 16], vec![0; 17], vec![0; SDRAM_BYTES], [0; 16]).unwrap();
    let b = InstructionModel::new(vec![0; 17], vec![0; 16], vec![0; SDRAM_BYTES], [0; 16]).unwrap();
    assert_ne!(a.identity, b.identity);
    let model = fresh();
    let mut bus = CapturedBus {
        binding: model.bindings[0],
        opcode: 0x2102,
    };
    let make_cpu = |address| {
        let mut cpu = Cpu::default();
        cpu.registers.pc = 0x100;
        cpu.registers.r[1] = address;
        cpu.registers.r[15] = 0x2603fff0;
        cpu
    };
    let mut pending = make_cpu(0x26000000);
    assert!(matches!(pending.step(&mut bus), Ok(Step::Waiting { .. })));
    let state = pending.encode_state().unwrap();
    let binding = state
        .windows(8)
        .rposition(|bytes| bytes == model.bindings[0].to_le_bytes())
        .unwrap();
    let mut changed = state.clone();
    changed[binding] ^= 1;
    reject(&model, &cpu_blob(&model, &changed));
    let mut changed = state.clone();
    changed[binding - 9] = 2;
    let mut valid = Cpu::default();
    valid.decode_state(&changed).unwrap();
    reject(&model, &cpu_blob(&model, &changed));
    for address in [0x26040000, 0xfffffe90] {
        let mut cpu = make_cpu(address);
        cpu.step(&mut bus).unwrap();
        reject(&model, &cpu_blob(&model, &cpu.encode_state().unwrap()));
    }
    bus.opcode = 0x411b;
    let mut tas = make_cpu(0x26000000);
    tas.step(&mut bus).unwrap();
    assert!(matches!(
        tas.pending_transfer(),
        Some(zeff_sh2::PendingTransfer::Tas { .. })
    ));
    reject(&model, &cpu_blob(&model, &tas.encode_state().unwrap()));
    bus.opcode = 0x001b;
    let mut sleeping = make_cpu(0);
    sleeping.step(&mut bus).unwrap();
    assert!(sleeping.sleeping());
    reject(&model, &cpu_blob(&model, &sleeping.encode_state().unwrap()));
    let mut irq = make_cpu(0);
    assert!(irq.begin_interrupt(&bus, zeff_sh2::Interrupt::Nmi).unwrap());
    assert_eq!(irq.accepted_interrupt(), Some(zeff_sh2::Interrupt::Nmi));
    reject(&model, &cpu_blob(&model, &irq.encode_state().unwrap()));
    let mut bad_lengths = model.encode_state().unwrap();
    bad_lengths[44..48].copy_from_slice(&u32::MAX.to_le_bytes());
    reject(&model, &bad_lengths);
    let mut stopped = fresh();
    stopped.cpus[0] = make_cpu(0xfffffe90);
    stopped.cpus[0].registers.pc = 0x104;
    assert!(matches!(
        stopped.advance(Processor::Master, true),
        Err(crate::x32::ServiceError::Cpu(Fault::Bus {
            source: BusError::UnmodeledAddress(0xfffffe90),
            ..
        }))
    ));
    assert!(matches!(
        stopped.advance(Processor::Master, true),
        Err(crate::x32::ServiceError::Cpu(Fault::Halted))
    ));
    let bytes = stopped.encode_state().unwrap();
    let mut restored = fresh();
    restored.decode_state(&bytes).unwrap();
    assert_eq!(restored, stopped);
}
