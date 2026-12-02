use super::*;
impl Emulator {
    pub fn new_synthetic_x32_blank_video_post_ready(
        rom: Vec<u8>,
        config: LoadConfig,
        model: InstructionModel,
        vector: Vec<u8>,
        main: crate::x32::MainPostReadyConfig,
        video: crate::x32::BlankVideoConfig,
    ) -> Result<Self> {
        let mut machine =
            Self::new_synthetic_x32_main_post_ready(rom, config, model, vector, main)?;
        machine
            .bus
            .x32
            .as_mut()
            .unwrap()
            .enable_blank_video(video, config.region == Region::Pal)?;
        machine.validate_x32_state()?;
        Ok(machine)
    }
}

impl Emulator {
    pub fn new_synthetic_x32_active_video_post_ready(
        rom: Vec<u8>,
        config: LoadConfig,
        model: InstructionModel,
        vector: Vec<u8>,
        profile: crate::x32::InterruptBootConfig,
        video: crate::x32::ActiveVideoConfig,
    ) -> Result<Self> {
        let mut machine =
            Self::new_synthetic_x32_interrupt_post_ready(rom, config, model, vector, profile)?;
        ensure!(
            machine.bus.now == machine.bus.vdp.now(),
            "active video master epoch"
        );
        machine
            .bus
            .x32
            .as_mut()
            .unwrap()
            .enable_active_video(video)?;
        machine
            .bus
            .x32
            .as_mut()
            .unwrap()
            .advance_active_video(machine.bus.now.get());
        machine.validate_x32_state()?;
        Ok(machine)
    }
}
