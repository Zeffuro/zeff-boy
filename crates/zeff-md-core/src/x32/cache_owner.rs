use super::*;

impl InstructionModel {
    pub(crate) fn enable_cache(&mut self) -> anyhow::Result<()> {
        let mut reset = Cpu::default();
        reset.begin_reset(ResetKind::PowerOn).unwrap();
        anyhow::ensure!(
            self.cache.is_none()
                && self.pending == [None; 2]
                && self.cpus == [reset.clone(), reset],
            "cache profile requires fresh CPU owners"
        );
        let mut digest = Sha256::new();
        digest.update(b"32X functional four-way cache 1");
        digest.update(self.identity);
        self.identity = digest.finalize().into();
        let binding = u64::from_le_bytes(self.identity[..8].try_into().unwrap()) & !1;
        self.bindings = [binding, binding | 1];
        self.cache = Some(Box::new(std::array::from_fn(|_| cache::Cache::default())));
        Ok(())
    }
}
