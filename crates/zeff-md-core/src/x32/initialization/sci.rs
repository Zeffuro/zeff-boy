use super::*;

mod state;
#[cfg(test)]
mod tests;
#[cfg(test)]
pub(super) use tests::contract;

const BASE: u32 = 0xfffffe00;
const TDRE: u8 = 0x80;
const RDRF: u8 = 0x40;
const ERRORS: u8 = 0x38;
const TEND: u8 = 4;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Serial {
    smr: u8,
    brr: u8,
    scr: u8,
    tdr: u8,
    ssr: u8,
    rdr: u8,
    observed: u8,
    receive: u8,
    bits: u8,
    tx: Option<Transmit>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Transmit {
    data: u8,
    edge: u8,
    phase: u32,
    next: Option<u8>,
}

impl Default for Serial {
    fn default() -> Self {
        Self {
            smr: 0,
            brr: 0xff,
            scr: 0,
            tdr: 0xff,
            ssr: TDRE | TEND,
            rdr: 0,
            observed: 0,
            receive: 0,
            bits: 0,
            tx: None,
        }
    }
}

pub(super) fn owns(address: u32) -> bool {
    (BASE..BASE + 6).contains(&address)
}

impl Serial {
    fn half_period(&self) -> u32 {
        8 * (1 << (2 * (self.smr & 3))) * (u32::from(self.brr) + 1)
    }

    fn enabled_profile(&self, scr: u8) -> Result<(), BusError> {
        if scr != 0 && self.smr & 0xfc != 0x80 {
            return Err(BusError::SciProfileUnavailable {
                register: 0,
                value: self.smr,
            });
        }
        if !matches!(scr, 0 | 0x20 | 0x12) {
            return Err(BusError::SciProfileUnavailable {
                register: 2,
                value: scr,
            });
        }
        Ok(())
    }

    fn load(&mut self) {
        self.tx = Some(Transmit {
            data: self.tdr,
            edge: 0,
            phase: 0,
            next: None,
        });
        self.ssr |= TDRE;
        self.observed &= !TDRE;
    }

    fn write(&mut self, register: u8, value: u8) -> Result<(), BusError> {
        match register {
            0 | 1 if self.scr != 0 => return Err(BusError::SciSequenceUnavailable),
            0 => self.smr = value,
            1 => self.brr = value,
            2 => {
                self.enabled_profile(value)?;
                if value != 0 && self.scr != value && self.scr != 0 {
                    return Err(BusError::SciSequenceUnavailable);
                }
                if value & 0x20 == 0 {
                    self.tx = None;
                    self.ssr |= TDRE | TEND;
                    self.observed &= !TDRE;
                }
                if value & 0x10 == 0 {
                    self.receive = 0;
                    self.bits = 0;
                }
                self.scr = value;
            }
            3 => self.tdr = value,
            4 => {
                let clear = self.observed & !value & 0xf8;
                self.ssr = (self.ssr & !clear & !1) | (value & 1);
                self.observed &= self.ssr & 0xf8;
                if self.scr & 0x20 == 0 {
                    self.ssr |= TDRE;
                } else if clear & TDRE != 0 {
                    self.ssr &= !TEND;
                }
                if self.scr == 0x20 && self.ssr & (TDRE | ERRORS) == 0 && self.tx.is_none() {
                    self.load();
                }
            }
            _ => return Err(BusError::SciRegisterUnavailable(BASE + u32::from(register))),
        }
        Ok(())
    }

    fn read(&mut self, register: u8) -> u8 {
        match register {
            0 => self.smr,
            1 => self.brr,
            2 => self.scr,
            3 => self.tdr,
            4 => {
                self.observed |= self.ssr & 0xf8;
                self.ssr
            }
            5 => self.rdr,
            _ => unreachable!(),
        }
    }

    fn sample(&mut self, bit: u8) {
        if self.scr != 0x12 || self.ssr & ERRORS != 0 {
            return;
        }
        self.receive |= bit << self.bits;
        self.bits += 1;
        if self.bits == 8 {
            if self.ssr & RDRF == 0 {
                self.rdr = self.receive;
                self.ssr |= RDRF;
            } else {
                self.ssr |= 0x20;
            }
            self.receive = 0;
            self.bits = 0;
        }
    }
}

impl Controller {
    pub(super) fn sci_access(
        &mut self,
        processor: usize,
        request: Request,
    ) -> Result<u32, BusError> {
        if request.width != Width::Byte || request.kind != AccessKind::Data {
            return Err(BusError::SciWidthUnavailable);
        }
        let register = (request.address - BASE) as u8;
        if let Some(value) = request.write {
            if register == 2
                && (processor == 1 && value as u8 == 0x20 || processor == 0 && value as u8 == 0x12)
            {
                return Err(BusError::SciClockUnavailable);
            }
            if register == 2 && value as u8 == 0x20 && self.sci[processor ^ 1].scr == 0x20 {
                return Err(BusError::SciClockUnavailable);
            }
            self.sci[processor].write(register, value as u8)?;
            Ok(0)
        } else {
            Ok(u32::from(self.sci[processor].read(register)))
        }
    }

    pub(super) fn advance_sci(&mut self, clocks: u64) {
        if self.sci.iter().all(|port| port.tx.is_none()) {
            return;
        }
        for index in 0..2 {
            let mut remaining = clocks;
            while let Some(mut tx) = self.sci[index].tx.take() {
                if self.sci[index].ssr & ERRORS != 0 {
                    self.sci[index].tx = Some(tx);
                    break;
                }
                let period = self.sci[index].half_period();
                let until = u64::from(period - tx.phase);
                if remaining < until {
                    tx.phase += remaining as u32;
                    self.sci[index].tx = Some(tx);
                    break;
                }
                remaining -= until;
                tx.phase = 0;
                if tx.edge % 2 == 1 {
                    self.sci[index ^ 1].sample((tx.data >> (tx.edge / 2)) & 1);
                } else if tx.edge == 14 {
                    if self.sci[index].ssr & TDRE == 0 {
                        tx.next = Some(self.sci[index].tdr);
                        self.sci[index].ssr |= TDRE;
                        self.sci[index].observed &= !TDRE;
                    } else {
                        self.sci[index].ssr |= TEND;
                    }
                }
                tx.edge += 1;
                if tx.edge == 16 {
                    if tx.next.is_none() && self.sci[index].ssr & TDRE == 0 {
                        tx.next = Some(self.sci[index].tdr);
                        self.sci[index].ssr |= TDRE;
                        self.sci[index].observed &= !TDRE;
                    }
                    if let Some(data) = tx.next {
                        self.sci[index].ssr &= !TEND;
                        tx = Transmit {
                            data,
                            edge: 0,
                            phase: 0,
                            next: None,
                        };
                    } else {
                        break;
                    }
                }
                self.sci[index].tx = Some(tx);
            }
        }
    }
}
