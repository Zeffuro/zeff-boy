use super::*;
use zeff_emu_common::save_state::{StateReader, StateWriter};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MainPostReadyConfig {
    pub peripherals: PwmStartupConfig,
    pub unused_sh2_upper: u8,
    pub unused_main_lower: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Main {
    unused_lower: u8,
}
impl Main {
    pub(super) fn lower(&self, stage: u8) -> u32 {
        u32::from(0x80 | self.unused_lower | stage)
    }
    pub(super) fn write_state(&self, writer: &mut StateWriter) {
        writer.write_u8(self.unused_lower);
    }
    pub(super) fn read_state(&self, reader: &mut StateReader<'_>) -> anyhow::Result<()> {
        anyhow::ensure!(
            reader.read_u8()? == self.unused_lower,
            "MAIN readback input mismatch"
        );
        Ok(())
    }
    pub(super) fn validate(&self, model: &InstructionModel) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.unused_lower & !0x7c == 0
                && model.pwm_snapshot().is_some()
                && model.control.is_some(),
            "MAIN post-readiness owner prerequisites"
        );
        Ok(())
    }
}

impl InstructionModel {
    // REN is an external starting precondition; elapsed clocks never generate readiness.
    pub(crate) fn enable_main_boundary(&mut self, unused_lower: u8) -> anyhow::Result<()> {
        self.validate_owner()?;
        anyhow::ensure!(
            self.main.is_none() && self.control.as_ref().is_some_and(|c| c.stage == 0),
            "MAIN requires a fresh held adapter"
        );
        let main = Main { unused_lower };
        main.validate(self)?;
        let mut digest = Sha256::new();
        digest.update(b"32X external post-ready MAIN lower readback and concurrent local SOUND 1");
        digest.update(self.identity);
        digest.update([unused_lower]);
        self.identity = digest.finalize().into();
        let binding = u64::from_le_bytes(self.identity[..8].try_into().unwrap()) & !1;
        self.bindings = [binding, binding | 1];
        self.main = Some(main);
        Ok(())
    }
    pub(crate) fn has_main_boundary(&self) -> bool {
        self.main.is_some()
    }
    pub fn processors_released(&self) -> bool {
        self.control
            .as_ref()
            .is_none_or(|control| control.released())
    }
}
