use super::*;
use zeff_emu_common::save_state::{StateReader, StateWriter};

impl Control {
    pub(in crate::x32) fn write_state(&self, w: &mut StateWriter) {
        w.write_u8(self.unused);
        w.write_u8(self.stage);
        w.write_u8(self.bank);
        for active in self.active {
            w.write_bool(active);
        }
        for pending in self.pending_register {
            w.write_bool(pending);
        }
    }
    pub(in crate::x32) fn read_state(&mut self, r: &mut StateReader<'_>) -> anyhow::Result<()> {
        anyhow::ensure!(
            r.read_u8()? == self.unused,
            "external control input mismatch"
        );
        self.stage = r.read_u8()?;
        self.bank = r.read_u8()?;
        for active in &mut self.active {
            *active = r.read_bool()?;
        }
        for pending in &mut self.pending_register {
            *pending = r.read_bool()?;
        }
        Ok(())
    }
    pub(in crate::x32) fn validate(&self, model: &InstructionModel) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.unused & !0x7c == 0
                && self.vector.len() == 256
                && matches!(self.stage, 0 | 1 | 3)
                && self.bank < 4,
            "adapter control state"
        );
        anyhow::ensure!(model.cartridge.is_some(), "adapter cartridge absent");
        let caches = model
            .cache
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("adapter cache owner absent"))?;
        let controller = model
            .initialization
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("adapter BSC owner absent"))?;
        if !self.released() {
            let mut reset = Cpu::default();
            reset.begin_reset(ResetKind::PowerOn).unwrap();
            anyhow::ensure!(
                model.cpus == [reset.clone(), reset]
                    && model.pending == [None; 2]
                    && self.active == [false; 2]
                    && self.pending_register == [false; 2],
                "executing held adapter"
            );
            anyhow::ensure!(
                caches.iter().all(|cache| cache == &cache::Cache::default())
                    && **controller == initialization::Controller::default(),
                "held peripheral owner differs"
            );
        } else {
            for (index, cache) in caches.iter().enumerate() {
                cache.validate_active(self.active[index])?;
                if self.pending_register[index] {
                    anyhow::ensure!(
                        model.pending[index].is_some_and(Self::register_request),
                        "unowned register response"
                    );
                }
            }
        }
        Ok(())
    }
}
