use super::*;

impl Emulator {
    pub fn enable_synthetic_x32_sdram_write_through(&mut self) -> Result<()> {
        self.validate_x32_state()?;
        let previous = self.bus.x32.clone();
        self.bus
            .x32
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("32X owner absent"))?
            .enable_sdram_write_through()?;
        if let Err(error) = self.validate_x32_state() {
            self.bus.x32 = previous;
            return Err(error);
        }
        Ok(())
    }
}
