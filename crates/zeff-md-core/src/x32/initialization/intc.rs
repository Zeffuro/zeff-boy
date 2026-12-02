use super::{AccessKind, BusError, Controller, Request, Width};
use zeff_emu_common::save_state::{StateReader, StateWriter};

const IPRA: u32 = 0xfffffee2;
const VCRWDT: u32 = 0xfffffee4;
const PRIORITY_MASK: u16 = 0xfff0;
const VECTOR_MASK: u16 = 0x7f7f;
pub(in crate::x32) const INTC_STATE: &[u8; 8] = b"X32INT01";
pub(in crate::x32) const INTC_STATE_BYTES: usize = INTC_STATE.len() + 8;

pub(super) fn owns(address: u32) -> bool {
    (IPRA..=VCRWDT + 1).contains(&address)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Registers {
    priority: u16,
    vector: u16,
}

impl Registers {
    pub(super) fn dmac_priority(self) -> u8 {
        (self.priority >> 8) as u8 & 15
    }

    pub(super) fn watchdog_irq(self) -> Option<zeff_sh2::Interrupt> {
        let level = (self.priority >> 4) as u8 & 15;
        (level != 0).then_some(zeff_sh2::Interrupt::Irq {
            level,
            vector: (self.vector >> 8) as u8,
        })
    }

    pub(super) fn access(&mut self, request: Request) -> Result<u32, BusError> {
        let fault = BusError::UnmodeledAddress(request.address);
        let odd = request.address & 1 != 0;
        let (shift, width_mask) = match (request.kind, request.width, odd) {
            (AccessKind::Data, Width::Word, false) => (0, u16::MAX),
            (AccessKind::Data, Width::Byte, false) => (8, 0xff),
            (AccessKind::Data, Width::Byte, true) => (0, 0xff),
            _ => return Err(fault),
        };
        let (register, mask) = match request.address & !1 {
            IPRA => (&mut self.priority, PRIORITY_MASK),
            VCRWDT => (&mut self.vector, VECTOR_MASK),
            _ => return Err(fault),
        };
        if let Some(value) = request.write {
            if value & !u32::from((mask >> shift) & width_mask) != 0 {
                return Err(fault);
            }
            *register = (*register & !(width_mask << shift)) | ((value as u16) << shift);
            Ok(0)
        } else {
            Ok(u32::from((*register >> shift) & width_mask))
        }
    }
}

impl Controller {
    pub(in crate::x32) fn write_intc_state(&self, writer: &mut StateWriter) {
        if self.intc != [Registers::default(); 2] {
            writer.write_bytes(INTC_STATE);
            for registers in self.intc {
                writer.write_u16(registers.priority);
                writer.write_u16(registers.vector);
            }
        }
    }

    pub(in crate::x32) fn read_intc_state(
        &mut self,
        reader: &mut StateReader<'_>,
    ) -> anyhow::Result<()> {
        let mut tag = [0; INTC_STATE.len()];
        reader.read_exact(&mut tag)?;
        let mut registers = [Registers::default(); 2];
        for entry in &mut registers {
            entry.priority = reader.read_u16()?;
            entry.vector = reader.read_u16()?;
        }
        anyhow::ensure!(
            &tag == INTC_STATE
                && registers != [Registers::default(); 2]
                && registers
                    .iter()
                    .all(|r| r.priority & !PRIORITY_MASK == 0 && r.vector & !VECTOR_MASK == 0),
            "invalid on-chip interrupt registers"
        );
        self.intc = registers;
        Ok(())
    }
}

#[cfg(test)]
pub(super) fn contract() {
    use crate::x32::{InstructionModel, Processor, SDRAM_BYTES};
    use zeff_sh2::Step;

    fn boot(value: u32) -> Vec<u8> {
        let mut image = vec![0; 0x400];
        for (address, word) in [
            (0, 0x100_u32),
            (4, 0x2603fff0),
            (0x300, IPRA),
            (0x304, value),
            (0x308, 0xffffff00),
        ] {
            image[address..address + 4].copy_from_slice(&word.to_be_bytes());
        }
        for (offset, instruction) in [
            0xd17f_u16, 0x6211, 0xd07f, 0x2101, 0x6311, 0xd47f, 0x2402, 0xaffe, 9,
        ]
        .into_iter()
        .enumerate()
        {
            let address = 0x100 + offset * 2;
            image[address..address + 2].copy_from_slice(&instruction.to_be_bytes());
        }
        image
    }

    let mut model =
        InstructionModel::new(boot(0x0050), boot(0x0400), vec![0; SDRAM_BYTES], [0; 16]).unwrap();
    model.enable_cache().unwrap();
    model.enable_initialization().unwrap();
    let legacy = model.encode_state().unwrap();
    assert!(!legacy.windows(8).any(|tag| tag == INTC_STATE));
    for (role, value) in [(Processor::Master, 0x0050), (Processor::Slave, 0x0400)] {
        let mut instructions = 0;
        for _ in 0..40 {
            if matches!(model.advance(role, true).unwrap(), Step::Instruction { .. }) {
                instructions += 1;
                if instructions == 7 {
                    break;
                }
            }
        }
        assert_eq!(instructions, 7);
        assert_eq!(model.registers(role).r[2], 0);
        assert_eq!(model.registers(role).r[3], value);
    }
    let controller = model.initialization.as_mut().unwrap();
    assert_eq!(controller.intc.map(|r| r.priority), [0x0050, 0x0400]);
    for (address, width, write, expected) in [
        (IPRA, Width::Byte, Some(4), 0),
        (IPRA + 1, Width::Byte, Some(0x40), 0),
        (IPRA, Width::Word, None, 0x0440),
        (VCRWDT, Width::Word, Some(0x4800), 0),
        (VCRWDT + 1, Width::Byte, Some(7), 0),
        (VCRWDT, Width::Byte, None, 0x48),
        (VCRWDT, Width::Word, None, 0x4807),
    ] {
        let request = Request {
            address,
            width,
            kind: AccessKind::Data,
            write,
        };
        assert_eq!(controller.intc[0].access(request), Ok(expected));
    }
    let before = controller.intc;
    for (address, width, kind, write) in [
        (IPRA + 1, Width::Word, AccessKind::Data, None),
        (IPRA, Width::Long, AccessKind::Data, Some(0x0050)),
        (IPRA, Width::Word, AccessKind::Fetch, None),
        (IPRA, Width::Word, AccessKind::Data, Some(0x0401)),
        (VCRWDT, Width::Byte, AccessKind::Data, Some(0x80)),
    ] {
        let request = Request {
            address,
            width,
            kind,
            write,
        };
        assert_eq!(
            controller.intc[0].access(request),
            Err(BusError::UnmodeledAddress(address))
        );
    }
    assert_eq!(controller.intc, before);
    assert_eq!(controller.intc[1].vector, 0);
    let state = model.encode_state().unwrap();
    let at = state.windows(8).position(|tag| tag == INTC_STATE).unwrap();
    assert_eq!(
        &state[at + INTC_STATE_BYTES..at + INTC_STATE_BYTES + 8],
        b"X32DIV01"
    );
    let mut target = model.clone();
    target.decode_state(&legacy).unwrap();
    assert_eq!(
        target.initialization.as_ref().unwrap().intc,
        [Registers::default(); 2]
    );
    assert_eq!(target.encode_state().unwrap(), legacy);
    target.decode_state(&state).unwrap();
    assert_eq!(target, model);
    let mut invalid = state.clone();
    invalid[at + 8] |= 1;
    assert!(target.decode_state(&invalid).is_err());
    assert!(
        target
            .decode_state(&state[..at + INTC_STATE_BYTES - 1])
            .is_err()
    );
    assert_eq!(target, model);
    target.reset_synthetic();
    assert_eq!(
        target.initialization.as_ref().unwrap().intc,
        [Registers::default(); 2]
    );
}
