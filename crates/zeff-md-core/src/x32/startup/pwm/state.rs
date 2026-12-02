use super::*;
use zeff_emu_common::save_state::{StateReader, StateWriter};

impl Pwm {
    pub(in crate::x32) fn write_state(&self, w: &mut StateWriter) {
        w.write_u8(self.policy.tag());
        w.write_u16(self.policy.status_unused());
        if let Some(value) = self.policy.control_unused() {
            w.write_u16(value);
        }
        w.write_u16(self.control);
        w.write_u16(self.cycle);
        w.write_u16(self.phase);
        w.write_u8(self.divider);
        w.write_bool(self.occurred);
        w.write_bool(self.source_history);
        for channel in 0..2 {
            w.write_u8(self.len[channel]);
            for value in self.fifo[channel] {
                w.write_u16(value);
            }
            w.write_u16(self.effective[channel]);
        }
    }

    pub(in crate::x32) fn read_state(
        r: &mut StateReader<'_>,
        expected: Policy,
    ) -> anyhow::Result<Self> {
        anyhow::ensure!(r.read_u8()? == expected.tag(), "PWM phase policy mismatch");
        anyhow::ensure!(
            r.read_u16()? == expected.status_unused(),
            "PWM undefined-input mismatch"
        );
        if let Some(value) = expected.control_unused() {
            anyhow::ensure!(
                r.read_u16()? == value,
                "PWM control undefined-input mismatch"
            );
        }
        let mut result = Self::new(expected)?;
        result.control = r.read_u16()?;
        result.cycle = r.read_u16()?;
        result.phase = r.read_u16()?;
        result.divider = r.read_u8()?;
        result.occurred = r.read_bool()?;
        result.source_history = r.read_bool()?;
        for channel in 0..2 {
            result.len[channel] = r.read_u8()?;
            for value in &mut result.fifo[channel] {
                *value = r.read_u16()?;
            }
            result.effective[channel] = r.read_u16()?;
        }
        result.validate()?;
        Ok(result)
    }

    pub(in crate::x32) fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.valid_control(self.control)
                && self.policy.status_unused() & 0xc000 == 0
                && self
                    .policy
                    .control_unused()
                    .is_none_or(|value| value & !0xf070 == 0)
                && self.cycle <= 0x0fff
                && self.cycle != 1
                && self.phase < self.period()
                && self.divider < self.interval(),
            "unsupported PWM configuration or phase"
        );
        anyhow::ensure!(
            self.control & 15 != 0 || self.phase == 0 && self.divider == 0,
            "clocked stopped PWM"
        );
        anyhow::ensure!(
            (!self.source_history || self.occurred)
                && (self.occurred || self.divider == 0 && self.effective == [0; 2]),
            "unowned PWM event history"
        );
        for channel in 0..2 {
            let len = usize::from(self.len[channel]);
            anyhow::ensure!(
                len <= 3
                    && self.effective[channel] <= 0x0fff
                    && self.fifo[channel].iter().all(|value| *value <= 0x0fff),
                "invalid PWM FIFO or effective width"
            );
            anyhow::ensure!(
                self.fifo[channel][len..].iter().all(|value| *value == 0),
                "noncanonical PWM FIFO tail"
            );
        }
        Ok(())
    }

    pub(in crate::x32) fn validate_elapsed(&self, clocks: u64) -> anyhow::Result<()> {
        anyhow::ensure!(
            u64::from(self.phase) + u64::from(self.divider) * u64::from(self.period()) <= clocks
                && (!self.occurred || clocks != 0),
            "PWM history exceeds clock epoch"
        );
        Ok(())
    }
}
