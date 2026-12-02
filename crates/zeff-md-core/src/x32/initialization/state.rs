use super::*;
use zeff_emu_common::save_state::{StateReader, StateWriter};

impl Controller {
    pub(in crate::x32) fn write_state(&self, w: &mut StateWriter) {
        w.write_u64(self.clocks);
        w.write_bool(self.refresh);
        w.write_bool(self.mode);
        for (index, local) in self.local.iter().enumerate() {
            w.write_u8(local.configured);
            w.write_bool(local.running);
            w.write_u8(local.counter);
            w.write_u8(local.compare);
            w.write_bool(local.cmf);
            w.write_bool(local.observed);
            w.write_u8(local.phase);
            w.write_bool(self.pending_mode[index]);
        }
    }
    pub(in crate::x32) fn read_state(r: &mut StateReader<'_>) -> anyhow::Result<Self> {
        let mut result = Self {
            clocks: r.read_u64()?,
            refresh: r.read_bool()?,
            mode: r.read_bool()?,
            ..Self::default()
        };
        for (index, local) in result.local.iter_mut().enumerate() {
            local.configured = r.read_u8()?;
            local.running = r.read_bool()?;
            local.counter = r.read_u8()?;
            local.compare = r.read_u8()?;
            local.cmf = r.read_bool()?;
            local.observed = r.read_bool()?;
            local.phase = r.read_u8()?;
            result.pending_mode[index] = r.read_bool()?;
        }
        Ok(result)
    }
    pub(in crate::x32) fn validate(&self, pending: [Option<Request>; 2]) -> anyhow::Result<()> {
        anyhow::ensure!(
            !self.mode || self.local[0].configured(),
            "unconfigured SDRAM mode"
        );
        anyhow::ensure!(
            !self.refresh || self.local[0].configured & 8 != 0 && self.clocks >= 4,
            "unowned refresh request"
        );
        anyhow::ensure!(
            !self.refresh || self.local[0].configured & 0x18 == 0x18,
            "refresh controller/clock owner absent"
        );
        self.validate_sci()?;
        self.validate_dmac()?;
        for (index, local) in self.local.iter().enumerate() {
            anyhow::ensure!(
                local.configured & !0x7f == 0
                    && local.phase < 4
                    && u64::from(local.phase) <= self.clocks,
                "controller configuration/phase"
            );
            anyhow::ensure!(!local.observed || local.cmf, "unowned CMF observation");
            anyhow::ensure!(!local.cmf || self.clocks >= 4, "unclocked compare flag");
            anyhow::ensure!(local.running || local.phase == 0, "disabled divider phase");
            if local.configured & 0x10 == 0 {
                anyhow::ensure!(
                    !local.running && !local.cmf && !local.observed && local.phase == 0,
                    "unconfigured refresh clock"
                );
                anyhow::ensure!(
                    local.configured & 0x20 != 0 || local.counter == 0,
                    "unowned refresh count"
                );
            }
            anyhow::ensure!(
                local.configured & 0x40 != 0 || local.compare == 0,
                "unowned refresh compare"
            );
            self.division[index].validate(pending[index], self.clocks)?;
            anyhow::ensure!(
                !self.pending_mode[index] || !self.division[index].pending(),
                "multiple on-chip transaction owners"
            );
            if self.pending_mode[index] {
                let request =
                    pending[index].ok_or_else(|| anyhow::anyhow!("missing mode transaction"))?;
                self.mode_request(index, request)
                    .map_err(|error| anyhow::anyhow!("mode transaction: {error:?}"))?;
            } else if let Some(request) = pending[index] {
                self.gate(index, request.address)
                    .map_err(|error| anyhow::anyhow!("controller pending: {error:?}"))?;
            }
        }
        Ok(())
    }
    pub(in crate::x32) fn owns_register(&self, processor: usize) -> bool {
        self.pending_mode[processor] || self.division[processor].pending()
    }
}
