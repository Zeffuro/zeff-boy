use super::*;
use zeff_emu_common::save_state::{StateReader, StateWriter};

impl Controller {
    pub(in crate::x32) fn write_state(&self, writer: &mut StateWriter) {
        writer.write_u8(self.config.policy.tag());
        writer.write_u8(self.config.unused_sh2_mask);
        writer.write_u16(self.config.unused_main_command);
        for mask in self.masks {
            writer.write_u8(mask);
        }
        for latched in self.latched {
            writer.write_u8(latched);
        }
        writer.write_u8(self.history);
        for pending in self.pending {
            writer.write_bool(pending);
        }
        for accepted in self.accepted {
            writer.write_u8(accepted.map_or(0, Source::bit));
        }
    }
    pub(in crate::x32) fn read_state(
        reader: &mut StateReader<'_>,
        expected: Config,
    ) -> anyhow::Result<Self> {
        expected.validate()?;
        anyhow::ensure!(
            reader.read_u8()? == expected.policy.tag(),
            "interrupt policy mismatch"
        );
        anyhow::ensure!(
            reader.read_u8()? == expected.unused_sh2_mask,
            "interrupt SH2 undefined-input mismatch"
        );
        anyhow::ensure!(
            reader.read_u16()? == expected.unused_main_command,
            "interrupt MAIN undefined-input mismatch"
        );
        let mut result = Self::new(expected)?;
        for mask in &mut result.masks {
            *mask = reader.read_u8()?;
        }
        for latched in &mut result.latched {
            *latched = reader.read_u8()?;
        }
        result.history = reader.read_u8()?;
        for pending in &mut result.pending {
            *pending = reader.read_bool()?;
        }
        for accepted in &mut result.accepted {
            *accepted = match reader.read_u8()? {
                0 => None,
                1 => Some(Source::Pwm),
                2 => Some(Source::Command),
                4 => Some(Source::Horizontal),
                8 => Some(Source::Vertical),
                16 => Some(Source::Reset),
                _ => anyhow::bail!("interrupt accepted-source tag"),
            };
        }
        result.validate()?;
        Ok(result)
    }
    pub(in crate::x32) fn validate(&self) -> anyhow::Result<()> {
        self.config.validate()?;
        anyhow::ensure!(self.history & !0x1f == 0, "interrupt source history");
        for role in 0..2 {
            anyhow::ensure!(self.masks[role] & !15 == 0, "interrupt mask/HEN state");
            anyhow::ensure!(
                self.latched[role] & !0x1f == 0 && self.latched[role] & !self.history == 0,
                "interrupt pending source history"
            );
            anyhow::ensure!(
                self.accepted[role].is_none_or(|source| self.history & source.bit() != 0),
                "interrupt accepted cause without occurrence"
            );
        }
        Ok(())
    }
}
