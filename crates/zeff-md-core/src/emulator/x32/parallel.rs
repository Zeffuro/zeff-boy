use super::*;

impl Emulator {
    pub fn new_synthetic_x32_parallel_post_ready(
        rom: Vec<u8>,
        config: LoadConfig,
        mut model: InstructionModel,
        vector: Vec<u8>,
        profile: crate::x32::ParallelBootConfig,
    ) -> Result<Self> {
        ensure!(
            config.concurrent_sound,
            "parallel MAIN startup requires scheduled SOUND"
        );
        let cartridge = crate::cartridge::Cartridge::new_x32_parallel(rom)
            .map_err(|error| anyhow::anyhow!("{error:?}"))?;
        let geometry = cartridge
            .save
            .as_ref()
            .unwrap()
            .x32_parallel_geometry()
            .unwrap();
        let mut machine = Self::new_with_cartridge(cartridge, config)
            .map_err(|error| anyhow::anyhow!("{error:?}"))?;
        model.bind_cartridge(std::sync::Arc::clone(&machine.bus.cartridge.bytes))?;
        model.enable_cache()?;
        model.enable_initialization()?;
        model.enable_control_boundary(vector, profile.main.unused_sh2_upper)?;
        model.enable_startup_boundary(profile.main.peripherals.timers)?;
        model.enable_pwm_boundary(profile.main.peripherals.pwm)?;
        model.enable_main_boundary(profile.main.unused_main_lower)?;
        model.enable_blank_video(profile.video, config.region == Region::Pal)?;
        model.enable_parallel(profile.save, geometry)?;
        machine.bus.x32 = Some(Box::new(model));
        machine.sound_schedule.x32_local_only = true;
        machine.validate_x32_state()?;
        Ok(machine)
    }
}
