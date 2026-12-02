use super::*;

impl InstructionModel {
    pub(crate) fn bind_cartridge(&mut self, bytes: Arc<[u8]>) -> anyhow::Result<()> {
        anyhow::ensure!((1..=0x400000).contains(&bytes.len()), "32X cartridge span");
        let mut reset = Cpu::default();
        reset.begin_reset(ResetKind::PowerOn).unwrap();
        anyhow::ensure!(
            self.cache.is_none()
                && self.cartridge.is_none()
                && self.pending == [None; 2]
                && self.cpus == [reset.clone(), reset],
            "32X cartridge binding requires fresh CPU owners"
        );
        let mut digest = Sha256::new();
        digest.update(b"32X CS1 RV0 ROM 1");
        digest.update(self.identity);
        digest.update((bytes.len() as u32).to_le_bytes());
        digest.update(bytes.as_ref());
        self.identity = digest.finalize().into();
        let binding = u64::from_le_bytes(self.identity[..8].try_into().unwrap()) & !1;
        self.bindings = [binding, binding | 1];
        self.cartridge = Some(bytes);
        Ok(())
    }

    pub(crate) fn validate_cartridge(&self, bytes: &Arc<[u8]>) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.cartridge
                .as_ref()
                .is_none_or(|cartridge| Arc::ptr_eq(cartridge, bytes)),
            "32X cartridge has no canonical MAIN storage owner"
        );
        Ok(())
    }
}
