use super::*;

impl Emulator {
    // Adapter event/clock domains remain detached from base-console video in this diagnostic.
    pub fn new_synthetic_x32_main_post_ready(
        rom: Vec<u8>,
        config: LoadConfig,
        mut model: InstructionModel,
        vector: Vec<u8>,
        profile: crate::x32::MainPostReadyConfig,
    ) -> Result<Self> {
        ensure!(
            config.concurrent_sound,
            "MAIN startup requires scheduled SOUND"
        );
        let mut machine = Self::new(rom, config).map_err(|error| anyhow::anyhow!("{error:?}"))?;
        model.bind_cartridge(std::sync::Arc::clone(&machine.bus.cartridge.bytes))?;
        model.enable_cache()?;
        model.enable_initialization()?;
        model.enable_control_boundary(vector, profile.unused_sh2_upper)?;
        model.enable_startup_boundary(profile.peripherals.timers)?;
        model.enable_pwm_boundary(profile.peripherals.pwm)?;
        model.enable_main_boundary(profile.unused_main_lower)?;
        machine.bus.x32 = Some(Box::new(model));
        machine.sound_schedule.x32_local_only = true;
        machine.validate_x32_state()?;
        Ok(machine)
    }
    pub(super) fn validate_x32_main_composition(&self) -> Result<()> {
        let main = self
            .bus
            .x32
            .as_ref()
            .is_some_and(|model| model.has_main_boundary());
        ensure!(
            self.bus.x32.is_none() || self.concurrent_sound == main,
            "unqualified 32X SOUND scheduling"
        );
        ensure!(
            self.sound_schedule.x32_local_only == main,
            "32X SOUND mapping policy mismatch"
        );
        let mapped = self
            .bus
            .x32
            .as_ref()
            .is_some_and(|model| model.has_mapped_sound_rom());
        ensure!(
            self.sound_schedule.x32_mapped_rom == mapped,
            "mapped SOUND factory differs"
        );
        if main {
            if mapped {
                self.sound_schedule
                    .validate_mapped_write_owner(self.bus.x32.as_deref(), &self.bus.cartridge)?;
                self.sound_schedule.validate_x32_mapped(
                    &self.sound_cpu,
                    &self.bus.sound,
                    &self.bus.cartridge,
                    (
                        self.bus.now.get(),
                        self.bus
                            .x32_sound_rom_map()
                            .ok_or_else(|| anyhow::anyhow!("SOUND map absent"))?,
                    ),
                )?;
            } else {
                self.sound_schedule.validate_x32_local(
                    &self.sound_cpu,
                    &self.bus.sound,
                    &self.bus.cartridge,
                    self.bus.now.get(),
                )?;
            }
        }
        Ok(())
    }
}
