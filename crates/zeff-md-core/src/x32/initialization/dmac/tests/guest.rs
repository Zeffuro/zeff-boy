use crate::x32::{
    BusError, InstructionModel, PostInstructionClockPolicy, Processor, PwmPolicy, SDRAM_BYTES,
    ServiceError, StartupPolicy,
};
use zeff_sh2::bus::{AccessKind, Request, Width};
use zeff_sh2::{Fault, Interrupt, Step};
mod dreq;

const CPU: Processor = Processor::Master;
const SDRAM: u32 = 0x2600_0000;
const SOURCE: u32 = SDRAM + 0x100;
const DESTINATION: u32 = SDRAM + 0x200;
const SOURCE_WORDS: [u32; 3] = [0x1234_abcd, 0x89fe_70c5, 0];
const GUARD: u32 = 0xfeed_face;
const SAR: u32 = 0xffff_ff80;
const DAR: u32 = 0xffff_ff84;
const TCR: u32 = 0xffff_ff88;
const CHCR: u32 = 0xffff_ff8c;
const VCR: u32 = 0xffff_ffa0;
const INVALID: u32 = 0xffff_ffa4;
const DMAOR: u32 = 0xffff_ffb0;
const CONTROL: u32 = 0x5a05;
const IRQ: Interrupt = Interrupt::Irq {
    level: 5,
    vector: 0x7f,
};

struct Boot {
    bytes: Vec<u8>,
    pc: usize,
    literal: usize,
}

impl Boot {
    fn insn(&mut self, opcode: u16) {
        self.bytes[self.pc..self.pc + 2].copy_from_slice(&opcode.to_be_bytes());
        self.pc += 2;
    }

    fn word(&mut self, offset: usize, value: u32) {
        self.bytes[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
    }

    fn load(&mut self, register: u16, value: u32) {
        let displacement = (self.literal - ((self.pc + 4) & !3)) / 4;
        self.insn(0xd000 | register << 8 | u16::from(u8::try_from(displacement).unwrap()));
        self.word(self.literal, value);
        self.literal += 4;
    }

    fn store(&mut self, address: u32, value: u32, opcode: u16) {
        self.load(1, address);
        self.load(0, value);
        self.insn(opcode);
    }
}

fn firmware(poll_address: u32) -> (Vec<u8>, u32) {
    firmware_transfer(poll_address, SOURCE, 2, CONTROL, 0, 8)
}

fn firmware_transfer(
    poll_address: u32,
    source: u32,
    count: u32,
    control: u32,
    refresh_control: u32,
    guard_offset: u32,
) -> (Vec<u8>, u32) {
    let mut boot = Boot {
        bytes: vec![0; 0x400],
        pc: 0x100,
        literal: 0x300,
    };
    for (offset, value) in [(0, 0x100), (4, SDRAM + 0x3fff0), (0x1fc, 0x200)] {
        boot.word(offset, value);
    }
    for (index, value) in [1, 0xa8, 0x55, 0xab8, refresh_control, 0, 0x59]
        .into_iter()
        .enumerate()
    {
        boot.store(0xffff_ffe0 + index as u32 * 4, 0xa55a_0000 | value, 0x2102);
    }
    boot.store(0xffff_8446, 0xffff, 0x2101);
    boot.store(SOURCE, SOURCE_WORDS[0], 0x2102);
    boot.store(SOURCE + 4, SOURCE_WORDS[1], 0x2102);
    boot.store(DESTINATION + guard_offset, GUARD, 0x2102);
    boot.store(0xffff_fee2, 0x0500, 0x2101);
    for (address, value) in [
        (VCR, 0x7f),
        (SAR, source),
        (DAR, DESTINATION),
        (TCR, count),
        (CHCR, control),
    ] {
        boot.store(address, value, 0x2102);
    }
    boot.load(1, DMAOR);
    boot.insn(0xe001);
    let enable_pc = boot.pc as u32;
    boot.insn(0x2102);

    boot.load(1, poll_address);
    for opcode in [0x6012, 0x2008, 0x8bfc, 0xe000, 0x400e, 9, 0xe956, 0xaffe, 9] {
        boot.insn(opcode);
    }
    assert!(boot.pc <= 0x1fc);
    boot.pc = 0x200;
    boot.load(1, CHCR);
    for opcode in [
        0xe004, 0x2102, 0x6612, 0xe000, 0x2102, 0x6712, 0xe83a, 0x002b, 9,
    ] {
        boot.insn(opcode);
    }

    (boot.bytes, enable_pc)
}

fn fixture() -> (InstructionModel, u32) {
    let (boot, enable_pc) = firmware(TCR);
    let mut model =
        InstructionModel::new(boot.clone(), boot, vec![0; SDRAM_BYTES], [0; 16]).unwrap();
    model.enable_cache().unwrap();
    model.enable_initialization().unwrap();
    (model, enable_pc)
}

fn words(model: &InstructionModel, address: u32) -> [u32; 3] {
    let offset = (address - SDRAM) as usize;
    std::array::from_fn(|index| {
        let start = offset + index * 4;
        u32::from_be_bytes(model.sdram[start..start + 4].try_into().unwrap())
    })
}

fn read_dma(model: &InstructionModel, address: u32) -> u32 {
    let mut view = model.clone();
    view.pending[0] = None;
    match super::access(&mut view, 0, false, super::request(address, None)) {
        zeff_sh2::bus::Reply::Ready(value) => value,
        reply => panic!("DMA register {address:08x}: {reply:?}"),
    }
}

fn restored(model: &InstructionModel) -> InstructionModel {
    let state = model.encode_state().unwrap();
    let (mut copy, _) = fixture();
    copy.decode_state(&state).unwrap();
    assert_eq!(copy, *model);
    assert_eq!(copy.encode_state().unwrap(), state);
    copy
}

fn retire(model: &mut InstructionModel) -> Step {
    for _ in 0..16 {
        let step = model.advance(CPU, true).unwrap();
        if !matches!(step, Step::Waiting { .. }) {
            return step;
        }
    }
    panic!("guest instruction did not retire");
}

fn tick(model: &mut InstructionModel, copy: &mut InstructionModel, granted: bool) -> Step {
    model.advance_initialization_clocks(1).unwrap();
    copy.advance_initialization_clocks(1).unwrap();
    let step = model.advance(CPU, granted).unwrap();
    assert_eq!(copy.advance(CPU, granted).unwrap(), step);
    assert_eq!(*copy, *model);
    step
}

pub(super) fn contract() {
    let (mut model, enable_pc) = fixture();
    for _ in 0..80 {
        if model.registers(CPU).pc == enable_pc {
            break;
        }
        retire(&mut model);
    }
    assert_eq!(model.registers(CPU).pc, enable_pc);
    for (address, expected) in [
        (SAR, SOURCE),
        (DAR, DESTINATION),
        (TCR, 2),
        (VCR, 0x7f),
        (CHCR, CONTROL),
        (DMAOR, 0),
    ] {
        assert_eq!(read_dma(&model, address), expected);
    }
    assert_eq!(words(&model, SOURCE), SOURCE_WORDS);
    assert_eq!(words(&model, DESTINATION), [0, 0, GUARD]);

    completed(model);
    rollback();
    dreq::contract();
}

fn completed(mut model: InstructionModel) {
    assert!(matches!(
        retire(&mut model),
        Step::Instruction { opcode: 0x2102, .. }
    ));
    assert_eq!(words(&model, DESTINATION), [0, 0, GUARD]);
    assert_eq!(read_dma(&model, TCR), 2);
    let mut copy = restored(&model);
    let state = model.encode_state().unwrap();
    let at = state
        .windows(8)
        .position(|bytes| bytes == b"X32DMA02")
        .unwrap();
    let mut forged = state.clone();
    forged[at + 8] |= 0x80;
    assert!(copy.decode_state(&forged).is_err());
    forged[at..at + 8].copy_from_slice(b"X32DMA01");
    forged[at + 8] &= 0x7f;
    assert!(copy.decode_state(&forged).is_err());
    assert_eq!(copy, model);

    copy.reset_synthetic();
    assert_eq!(words(&copy, DESTINATION), [0, 0, GUARD]);
    assert_eq!(read_dma(&copy, CHCR), 0);
    assert_eq!(read_dma(&copy, DMAOR), 0);
    assert!(
        !copy
            .encode_state()
            .unwrap()
            .windows(8)
            .any(|bytes| bytes == b"X32DMA02")
    );
    copy.decode_state(&state).unwrap();
    for _ in 0..4 {
        tick(&mut model, &mut copy, false);
        assert_eq!(words(&model, DESTINATION), [0, 0, GUARD]);
    }

    let mut saw_partial = false;
    let mut saw_irqlatch = false;
    let mut interrupts = 0;
    for _ in 0..128 {
        let step = tick(&mut model, &mut copy, true);
        if !saw_partial && words(&model, DESTINATION)[0] == SOURCE_WORDS[0] {
            assert_eq!(words(&model, DESTINATION), [SOURCE_WORDS[0], 0, GUARD]);
            assert_eq!(read_dma(&model, TCR), 1);
            assert_eq!(read_dma(&model, CHCR), CONTROL);
            assert_eq!(read_dma(&model, SAR), SOURCE + 4);
            assert_eq!(read_dma(&model, DAR), DESTINATION + 4);
            assert_eq!(model.cpus[0].accepted_interrupt(), None);
            copy = restored(&model);
            saw_partial = true;
        }
        if !saw_irqlatch && model.cpus[0].accepted_interrupt() == Some(IRQ) {
            assert_eq!(
                words(&model, DESTINATION),
                [SOURCE_WORDS[0], SOURCE_WORDS[1], GUARD]
            );
            assert_eq!(read_dma(&model, TCR), 0);
            assert_eq!(read_dma(&model, CHCR), CONTROL | 2);
            copy = restored(&model);
            saw_irqlatch = true;
        }
        if let Step::Interrupt { interrupt, .. } = step {
            assert_eq!(interrupt, IRQ);
            interrupts += 1;
        }
    }

    assert!(saw_partial && saw_irqlatch);
    assert_eq!(interrupts, 1);
    let registers = model.registers(CPU);
    assert_eq!(registers.r[6..10], [6, 0, 0x3a, 0x56]);
    assert_eq!(registers.r[15], SDRAM + 0x3fff0);
    assert_eq!(words(&model, SOURCE), SOURCE_WORDS);
    assert_eq!(
        words(&model, DESTINATION),
        [SOURCE_WORDS[0], SOURCE_WORDS[1], GUARD]
    );
    assert_eq!(read_dma(&model, SAR), SOURCE + 8);
    assert_eq!(read_dma(&model, DAR), DESTINATION + 8);
    assert_eq!(read_dma(&model, CHCR), 0);
    assert_eq!(read_dma(&model, DMAOR), 1);
}

fn clock_fixture() -> (InstructionModel, u32) {
    let (master, enable_pc) = firmware(INVALID);
    let mut slave = master.clone();
    slave[0x100..0x104].copy_from_slice(&[0xaf, 0xfe, 0x00, 0x09]);
    let mut model = InstructionModel::new(master, slave, vec![0; SDRAM_BYTES], [0; 16]).unwrap();
    model.bind_cartridge(vec![0; 0x1000].into()).unwrap();
    model.enable_cache().unwrap();
    model.enable_initialization().unwrap();
    model.enable_control_boundary(vec![0; 256], 0).unwrap();
    model
        .enable_startup_boundary(StartupPolicy::CompatibleActiveTimersQuiescentAdapter)
        .unwrap();
    model
        .enable_pwm_boundary(PwmPolicy::RestartPhaseOnProgramming { status_unused: 0 })
        .unwrap();
    model.enable_main_boundary(0).unwrap();
    model
        .enable_post_instruction_clock(
            PostInstructionClockPolicy::FunctionalPostInstructionMinimumAndGrantStalls,
            0,
        )
        .unwrap();
    model.write_main_control(0xa15101, 1).unwrap();
    model.write_main_control(0xa15101, 3).unwrap();
    model.finish_post_instruction(0, 0, None, None).unwrap();
    (model, enable_pc)
}

fn rollback() {
    let (mut model, enable_pc) = clock_fixture();
    let now = (1..=1_000)
        .find(|&now| {
            model.finish_post_instruction(now, 1, None, None).unwrap();
            model.registers(CPU).pc == enable_pc + 2
        })
        .expect("guest armed DMA");
    let checkpoint = model.clone();
    assert_eq!(words(&checkpoint, DESTINATION), [0, 0, GUARD]);
    assert_eq!(read_dma(&checkpoint, TCR), 2);

    let elapsed = 64;
    let fault = model
        .finish_post_instruction(now + elapsed, elapsed, None, None)
        .unwrap_err();
    assert_eq!(fault.fault.processor, Some(CPU));
    assert_eq!(
        fault.source,
        Some(ServiceError::Cpu(Fault::Bus {
            request: Request {
                address: INVALID,
                width: Width::Long,
                kind: AccessKind::Data,
                write: None,
            },
            source: BusError::UnmodeledAddress(INVALID),
        }))
    );
    assert_eq!(model.sdram, checkpoint.sdram);
    assert_eq!(model.cpus, checkpoint.cpus);
    assert_eq!(read_dma(&model, TCR), 2);

    let state = model.encode_state().unwrap();
    let (mut copy, _) = clock_fixture();
    copy.decode_state(&state).unwrap();
    assert_eq!(copy, model);
    assert_eq!(
        copy.finish_post_instruction(now + elapsed + 1, 1, None, None)
            .unwrap_err()
            .fault,
        fault.fault
    );
    assert_eq!(copy, model);

    let mut per_tick = checkpoint;
    let per_tick_fault = (now + 1..=now + elapsed)
        .find_map(|time| per_tick.finish_post_instruction(time, 1, None, None).err())
        .unwrap();
    assert_eq!(per_tick_fault, fault);
    assert_eq!(
        words(&per_tick, DESTINATION),
        [SOURCE_WORDS[0], SOURCE_WORDS[1], GUARD]
    );
}
