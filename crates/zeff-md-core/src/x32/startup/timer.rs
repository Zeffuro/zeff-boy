use crate::x32::BusError;
use zeff_sh2::bus::{AccessKind, Request, Width};

mod state;

const FLAGS: u8 = 0x8e;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::x32::startup) struct Timer {
    tier: u8,
    ftcsr: u8,
    frc: u16,
    ocr: [u16; 2],
    tcr: u8,
    tocr: u8,
    ficr: u16,
    temp: Option<u8>,
    phase: u8,
    observed: u8,
    outputs: u8,
}

impl Default for Timer {
    fn default() -> Self {
        Self {
            tier: 1,
            ftcsr: 0,
            frc: 0,
            ocr: [u16::MAX; 2],
            tcr: 0,
            tocr: 0xe0,
            ficr: 0,
            temp: None,
            phase: 0,
            observed: 0,
            outputs: 0,
        }
    }
}

impl Timer {
    fn matched(&mut self, index: usize) {
        let flag = if index == 0 { 8 } else { 4 };
        let output = if index == 0 { 2 } else { 1 };
        self.ftcsr |= flag;
        self.outputs = (self.outputs & !output) | (self.tocr & output);
    }

    fn linear(&mut self, edges: u64) {
        for index in 0..2 {
            if edges > u64::from(self.ocr[index].wrapping_sub(self.frc)) {
                self.matched(index);
            }
        }
        if edges > u64::from(u16::MAX - self.frc) {
            self.ftcsr |= 2;
        }
        self.frc = self.frc.wrapping_add(edges as u16);
    }

    pub(in crate::x32::startup) fn advance(&mut self, clocks: u64) {
        let fraction = u64::from(self.phase) + clocks % 8;
        let mut edges = clocks / 8 + fraction / 8;
        self.phase = (fraction % 8) as u8;
        if edges == 0 {
            return;
        }
        if self.ftcsr & 1 == 0 {
            self.linear(edges);
            return;
        }
        let before_clear = u64::from(self.ocr[0].wrapping_sub(self.frc));
        if edges <= before_clear {
            self.linear(edges);
            return;
        }
        self.linear(before_clear);
        self.matched(0);
        if self.ocr[0] == self.ocr[1] {
            self.matched(1);
        }
        self.frc = 0;
        edges -= before_clear + 1;
        // Each remaining cycle leaves OCRA and clears, without an overflow edge.
        let period = u64::from(self.ocr[0]) + 1;
        if edges >= period {
            self.matched(0);
            if self.ocr[1] <= self.ocr[0] {
                self.matched(1);
            }
        }
        self.linear(edges % period);
    }

    pub(in crate::x32::startup) fn access(
        &mut self,
        request: Request,
        compatible_read_ones: bool,
    ) -> Result<u32, BusError> {
        if request.width != Width::Byte
            || request.kind != AccessKind::Data
            || !(0xfffffe10..=0xfffffe19).contains(&request.address)
        {
            return Err(BusError::TimerProfileUnavailable);
        }
        let slot = request.address - 0xfffffe10;
        if let Some(value) = request.write {
            let value = value as u8;
            self.write(slot, value, compatible_read_ones)?;
            Ok(0)
        } else {
            self.read(slot).map(u32::from)
        }
    }

    fn read(&mut self, slot: u32) -> Result<u8, BusError> {
        let selected = usize::from(self.tocr & 0x10 != 0);
        Ok(match slot {
            0 => self.tier,
            1 => {
                self.observed |= self.ftcsr & FLAGS;
                self.ftcsr
            }
            2 | 8 => {
                let value = if slot == 2 { self.frc } else { self.ficr };
                self.temp = Some(value as u8);
                (value >> 8) as u8
            }
            3 | 9 => self.temp.ok_or(BusError::TimerProfileUnavailable)?,
            4 => (self.ocr[selected] >> 8) as u8,
            5 => self.ocr[selected] as u8,
            6 => self.tcr,
            7 => self.tocr,
            _ => unreachable!(),
        })
    }

    fn write(&mut self, slot: u32, value: u8, compatible: bool) -> Result<(), BusError> {
        let selected = usize::from(self.tocr & 0x10 != 0);
        match slot {
            0 if value == 1 || compatible && value == 0 => self.tier = 1,
            1 if value & !0x8f == 0 => {
                let clear = self.observed & !value & FLAGS;
                self.ftcsr = (self.ftcsr & !clear & !1) | (value & 1);
                self.observed &= !clear;
            }
            2 | 4 => self.temp = Some(value),
            3 | 5 => {
                let high = self.temp.ok_or(BusError::TimerProfileUnavailable)?;
                let combined = u16::from_be_bytes([high, value]);
                if slot == 3 {
                    self.frc = combined;
                } else {
                    self.ocr[selected] = combined;
                }
            }
            6 if value & !0x80 == 0 => self.tcr = value,
            7 if value & 0x0c == 0 && (compatible || value & 0xe0 == 0xe0) => {
                self.tocr = value | 0xe0
            }
            _ => return Err(BusError::TimerProfileUnavailable),
        }
        Ok(())
    }
}
