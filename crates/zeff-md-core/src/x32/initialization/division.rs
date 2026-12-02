use super::{BusError, Controller};
use zeff_sh2::Step;
use zeff_sh2::bus::{AccessKind, Request, Width};

mod state;
#[cfg(test)]
mod tests;
#[cfg(test)]
pub(in crate::x32) use tests::contract;

const DIVISOR: u8 = 1;
const DIVIDEND: u8 = 2;
const VECTOR: u8 = 8;
const HIGH: u8 = 16;
const LOW: u8 = 32;
const WRITE: u8 = 1;
const START: u8 = 2;

pub(super) fn owns(address: u32) -> bool {
    (0xffffff00..0xffffff40).contains(&address)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Division {
    divisor: u32,
    dividend: u32,
    high: u32,
    low: u32,
    vector: u8,
    ovf: bool,
    known: u8,
    remaining: u8,
    wide: bool,
    previous_write: u8,
    current_write: u8,
    pending: bool,
    read_delay: u8,
    shadow: [u32; 2],
    shadow_known: bool,
}

#[derive(Clone, Copy)]
struct Register {
    slot: u8,
    upper: bool,
}

impl Register {
    fn new(request: Request) -> Result<Self, BusError> {
        if !(0xffffff00..0xffffff20).contains(&request.address)
            || request.address >= 0xffffff18 && request.write.is_some()
        {
            return Err(BusError::DivisionRegisterUnavailable(request.address));
        }
        let offset = request.address - 0xffffff00;
        let slot = (offset / 4) as u8;
        if request.kind != AccessKind::Data
            || !request.address.is_multiple_of(request.width.bytes())
            || !(request.width == Width::Long
                || request.width == Width::Word && matches!(slot, 2 | 3))
        {
            return Err(BusError::DivisionWidthUnavailable);
        }
        Ok(Self {
            slot,
            upper: request.width == Width::Word && offset.is_multiple_of(4),
        })
    }
}

impl Division {
    pub(super) fn pending(&self) -> bool {
        self.pending
    }

    fn require(&self, mask: u8) -> Result<(), BusError> {
        if self.known & mask != mask {
            return Err(BusError::DivisionUninitialized);
        }
        Ok(())
    }

    fn read_slot(&self, slot: u8) -> u8 {
        // DVDNTL also exposes the completed 32-bit dividend's quotient.
        if slot == 5 && self.known & LOW == 0 {
            1
        } else {
            slot
        }
    }

    fn divide(dividend: i64, divisor: u32) -> Result<(u32, u32), BusError> {
        let n = i128::from(dividend);
        let d = i128::from(divisor as i32);
        if d == 0 {
            return Err(BusError::DivisionOverflowUnavailable);
        }
        let q = n / d;
        let r = n % d;
        if q < i128::from(i32::MIN)
            || q > i128::from(i32::MAX)
            || n < 0 && d < 0 && q == i128::from(i32::MAX) && r < 0
        {
            return Err(BusError::DivisionOverflowUnavailable);
        }
        Ok((q as i32 as u32, r as i32 as u32))
    }

    fn operand(&self) -> i64 {
        (u64::from(self.high) << 32 | u64::from(self.low)) as i64
    }

    fn complete(&mut self) {
        let (quotient, remainder) =
            Self::divide(self.operand(), self.divisor).expect("preflighted nonoverflow division");
        self.shadow = [remainder, quotient];
        self.shadow_known = true;
        self.high = remainder;
        if self.wide {
            self.low = quotient;
            self.dividend = 0;
            self.known &= !DIVIDEND;
        } else {
            self.dividend = quotient;
            self.low = 0;
            self.known &= !LOW;
        }
        self.remaining = 0;
        self.wide = false;
    }

    pub(super) fn advance(&mut self, clocks: u64) {
        self.read_delay = self.read_delay.saturating_sub(clocks.min(1) as u8);
        if self.remaining != 0 {
            if clocks >= u64::from(self.remaining) {
                self.complete();
            } else {
                self.remaining -= clocks as u8;
            }
        }
    }

    fn preflight_idle(&self, request: Request, register: Register) -> Result<(), BusError> {
        if let Some(value) = request.write {
            if self.previous_write == START {
                return Err(BusError::DivisionSequenceUnavailable);
            }
            if register.upper {
                return Ok(());
            }
            let value = value & request.width.mask();
            match register.slot {
                1 => {
                    self.require(DIVISOR)?;
                    Self::divide(i64::from(value as i32), self.divisor)?;
                }
                2 if value & 2 != 0 => return Err(BusError::DivisionInterruptUnavailable),
                3 if value & 0xff80 != 0 => return Err(BusError::DivisionVectorUnavailable),
                5 => {
                    self.require(DIVISOR | HIGH)?;
                    let dividend = (u64::from(self.high) << 32 | u64::from(value)) as i64;
                    Self::divide(dividend, self.divisor)?;
                }
                _ => {}
            }
        } else if register.slot >= 6 {
            if !self.shadow_known {
                return Err(BusError::DivisionUninitialized);
            }
        } else if !register.upper && register.slot != 2 {
            self.require(1 << self.read_slot(register.slot))?;
        }
        Ok(())
    }

    fn preflight(&self, request: Request) -> Result<Register, BusError> {
        let register = Register::new(request)?;
        if self.remaining != 0 {
            let mut completed = self.clone();
            completed.complete();
            completed.preflight_idle(request, register)?;
        } else {
            self.preflight_idle(request, register)?;
        }
        Ok(register)
    }

    fn transfer(&mut self, request: Request, register: Register) -> u32 {
        if let Some(value) = request.write {
            self.current_write = WRITE;
            if register.upper {
                return 0;
            }
            let value = value & request.width.mask();
            match register.slot {
                0 => self.divisor = value,
                1 => {
                    self.dividend = value;
                    self.low = value;
                    self.high = (value as i32 >> 31) as u32;
                    self.known |= HIGH | LOW;
                    self.remaining = 39;
                    self.current_write = START;
                }
                2 => self.ovf = value & 1 != 0,
                3 => self.vector = value as u8,
                4 => self.high = value,
                5 => {
                    self.low = value;
                    self.dividend = 0;
                    self.known &= !DIVIDEND;
                    self.remaining = 39;
                    self.wide = true;
                    self.current_write = START;
                }
                _ => unreachable!(),
            }
            if register.slot != 2 {
                self.known |= 1 << register.slot;
            }
            0
        } else if register.upper {
            0
        } else {
            match self.read_slot(register.slot) {
                0 => self.divisor,
                1 => self.dividend,
                2 => u32::from(self.ovf),
                3 => u32::from(self.vector),
                4 => self.high,
                5 => self.low,
                6 | 7 => self.shadow[usize::from(register.slot - 6)],
                _ => unreachable!(),
            }
        }
    }

    pub(super) fn access(
        &mut self,
        request: Request,
        polling: bool,
    ) -> Result<Option<u32>, BusError> {
        if polling != self.pending {
            return Err(BusError::InvalidContinuation);
        }
        let register = self.preflight(request)?;
        if !polling && request.write.is_none() && self.previous_write != 0 {
            // Functional one-clock interlock overlaps an active division.
            self.read_delay = 1;
        }
        if self.remaining != 0 || self.read_delay != 0 {
            self.pending = true;
            return Ok(None);
        }
        let value = self.transfer(request, register);
        self.pending = false;
        Ok(Some(value))
    }

    fn finish_step(&mut self, step: Step) {
        match step {
            Step::Instruction { .. } => {
                self.previous_write = self.current_write;
                self.current_write = 0;
            }
            Step::Waiting { .. } => {}
            _ => {
                self.previous_write = 0;
                self.current_write = 0;
            }
        }
    }
}

impl Controller {
    pub(in crate::x32) fn finish_division_step(&mut self, processor: usize, step: Step) {
        self.division[processor].finish_step(step);
    }
}
