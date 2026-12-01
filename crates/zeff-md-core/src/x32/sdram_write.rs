use super::*;

impl InstructionModel {
    pub(crate) fn enable_sdram_write_through(&mut self) -> anyhow::Result<()> {
        self.validate_owner()?;
        let mut reset = Cpu::default();
        reset.begin_reset(ResetKind::PowerOn).unwrap();
        anyhow::ensure!(
            !self.sdram_write_through
                && self.cpus == [reset.clone(), reset]
                && self.pending == [None; 2]
                && self.cache.as_ref().is_some_and(|caches| caches
                    .iter()
                    .all(|cache| cache == &cache::Cache::default()))
                && self
                    .control
                    .as_ref()
                    .is_none_or(|control| control.stage == 0),
            "SDRAM write-through requires fresh cached held/reset CPUs"
        );
        let mut digest = Sha256::new();
        digest.update(b"32X functional P2 SDRAM Data write-hit backing-only, local LRU on grant, stale local and peer cache 1");
        digest.update(self.identity);
        self.identity = digest.finalize().into();
        let binding = u64::from_le_bytes(self.identity[..8].try_into().unwrap()) & !1;
        self.bindings = [binding, binding | 1];
        self.sdram_write_through = true;
        Ok(())
    }
}
