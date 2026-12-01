use crate::decode::Operation;
use crate::{Cpu, Fault, Flight, INTERRUPT_MASK, Registers, SR_MASK};
use std::convert::Infallible;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interrupt {
    Nmi,
    Irq { level: u8, vector: u8 },
}

impl Interrupt {
    fn valid(self) -> bool {
        match self {
            Self::Nmi => true,
            Self::Irq { level, vector } => (1..=15).contains(&level) && vector <= 127,
        }
    }

    fn eligible(self, registers: Registers) -> bool {
        match self {
            Self::Nmi => true,
            Self::Irq { level, .. } => u32::from(level) > (registers.sr & INTERRUPT_MASK) >> 4,
        }
    }
}

impl Flight {
    pub(crate) fn interrupt(registers: Registers, interrupt: Interrupt) -> Option<Self> {
        if !interrupt.valid() || !interrupt.eligible(registers) {
            return None;
        }
        let mut flight = Self::new(registers);
        flight.interrupt = Some(interrupt);
        let (level, vector) = match interrupt {
            Interrupt::Nmi => (15, 11),
            Interrupt::Irq { level, vector } => (level, vector),
        };
        flight.exception(vector, registers.pc);
        flight.staged.sr = (registers.sr & !INTERRUPT_MASK) | (u32::from(level) << 4);
        // EX-to-EX functional minimum; interrupt recognition is owned by the machine.
        flight.minimum_cycles = 9;
        Some(flight)
    }
}

impl Cpu {
    // On true, the owner consumes this event in the same outer operation before snapshots.
    // Resolve sources first; accepting a level request does not clear its device status.
    pub fn begin_interrupt<B: crate::bus::Bus>(
        &mut self,
        bus: &B,
        interrupt: Interrupt,
    ) -> Result<bool, Fault<Infallible>> {
        if self.halted {
            return Err(Fault::Halted);
        }
        if self.registers.sr & !SR_MASK != 0 {
            return Err(Fault::InvalidRegisters);
        }
        if !interrupt.valid() {
            return Err(Fault::InvalidInterrupt);
        }
        if let Some(expected) = self.sleeping {
            let actual = bus.binding();
            if actual != expected {
                return Err(Fault::BusBinding { expected, actual });
            }
        }
        if self.flight.is_some()
            || self.branch.is_some()
            || self.interrupt_inhibited
            || !interrupt.eligible(self.registers)
        {
            return Ok(false);
        }
        let mut flight = Flight::interrupt(self.registers, interrupt).unwrap();
        flight.binding = Some(bus.binding());
        self.flight = Some(flight);
        self.sleeping = None;
        Ok(true)
    }
}

pub(crate) fn excludes_following(operation: Operation) -> bool {
    matches!(
        operation,
        Operation::LoadStatus
            | Operation::LoadGlobalBase
            | Operation::LoadVectorBase
            | Operation::LoadMacHigh
            | Operation::LoadMacLow
            | Operation::LoadProcedure
            | Operation::LoadStatusMemory
            | Operation::LoadGlobalBaseMemory
            | Operation::LoadVectorBaseMemory
            | Operation::LoadMacHighMemory
            | Operation::LoadMacLowMemory
            | Operation::LoadProcedureMemory
            | Operation::StoreStatus
            | Operation::StoreGlobalBase
            | Operation::StoreVectorBase
            | Operation::StoreMacHigh
            | Operation::StoreMacLow
            | Operation::StoreProcedure
            | Operation::StoreStatusMemory
            | Operation::StoreGlobalBaseMemory
            | Operation::StoreVectorBaseMemory
            | Operation::StoreMacHighMemory
            | Operation::StoreMacLowMemory
            | Operation::StoreProcedureMemory
            | Operation::BranchFalseDelayed
            | Operation::BranchTrueDelayed
    )
}
