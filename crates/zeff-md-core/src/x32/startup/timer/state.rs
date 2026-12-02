use super::*;
use zeff_emu_common::save_state::{StateReader, StateWriter};

impl Timer {
    pub(in crate::x32::startup) fn write_state(&self, w: &mut StateWriter) {
        w.write_u8(self.tier);
        w.write_u8(self.ftcsr);
        w.write_u16(self.frc);
        for value in self.ocr {
            w.write_u16(value);
        }
        w.write_u8(self.tcr);
        w.write_u8(self.tocr);
        w.write_u16(self.ficr);
        w.write_bool(self.temp.is_some());
        w.write_u8(self.temp.unwrap_or(0));
        w.write_u8(self.phase);
        w.write_u8(self.observed);
        w.write_u8(self.outputs);
    }

    pub(in crate::x32::startup) fn read_state(r: &mut StateReader<'_>) -> anyhow::Result<Self> {
        let result = Self {
            tier: r.read_u8()?,
            ftcsr: r.read_u8()?,
            frc: r.read_u16()?,
            ocr: [r.read_u16()?, r.read_u16()?],
            tcr: r.read_u8()?,
            tocr: r.read_u8()?,
            ficr: r.read_u16()?,
            temp: {
                let initialized = r.read_bool()?;
                let value = r.read_u8()?;
                anyhow::ensure!(initialized || value == 0, "unknown FRT TEMP payload");
                initialized.then_some(value)
            },
            phase: r.read_u8()?,
            observed: r.read_u8()?,
            outputs: r.read_u8()?,
        };
        result.validate()?;
        Ok(result)
    }

    pub(in crate::x32::startup) fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.tier == 1
                && self.ftcsr & !0x0f == 0
                && self.tcr & !0x80 == 0
                && self.tocr & !0x13 == 0xe0
                && self.ficr == 0
                && self.phase < 8
                && self.outputs & !3 == 0,
            "unsupported FRT state"
        );
        anyhow::ensure!(
            self.observed & !FLAGS == 0 && self.observed & !self.ftcsr == 0,
            "unowned FRT flag observation"
        );
        Ok(())
    }

    pub(in crate::x32::startup) fn validate_elapsed(&self, clocks: u64) -> anyhow::Result<()> {
        self.validate()?;
        anyhow::ensure!(self.phase == (clocks % 8) as u8, "FRT clock phase mismatch");
        anyhow::ensure!(
            clocks >= 8 || self.ftcsr & FLAGS == 0 && self.outputs == 0,
            "unclocked FRT event"
        );
        Ok(())
    }
}
