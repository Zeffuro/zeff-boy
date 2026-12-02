use super::*;

impl Emulator {
    pub fn enable_synthetic_x32_mapped_sound_rom(&mut self) -> Result<()> {
        self.validate_x32_state()?;
        ensure!(
            self.concurrent_sound
                && self.bus.sound.reset_asserted
                && self.sound_cpu.cycles() == 0
                && self.sound_schedule.pending.is_none()
                && self.sound_schedule.state == zeff_z80::BusState::default()
                && self.sound_schedule.epoch.is_none()
                && self.sound_schedule.rmw_checkpoint.is_none()
                && self.sound_schedule.fault.is_none()
                && !self.sound_schedule.x32_mapped_rom,
            "mapped SOUND requires fresh reset SOUND owner"
        );
        let previous = self.bus.x32.clone();
        self.bus
            .x32
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("32X owner absent"))?
            .enable_mapped_sound_rom()?;
        self.sound_schedule.x32_mapped_rom = true;
        if let Err(error) = self.validate_x32_state() {
            self.bus.x32 = previous;
            self.sound_schedule.x32_mapped_rom = false;
            return Err(error);
        }
        Ok(())
    }
}
