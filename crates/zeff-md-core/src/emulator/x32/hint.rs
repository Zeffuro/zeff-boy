use super::*;

impl Emulator {
    pub fn new_synthetic_x32_hint_post_ready(
        rom: Vec<u8>,
        config: LoadConfig,
        model: InstructionModel,
        vector: Vec<u8>,
        profile: crate::x32::HintBootConfig,
    ) -> Result<Self> {
        let mut machine = if let Some(save) = profile.save {
            Self::new_synthetic_x32_parallel_post_ready(
                rom,
                config,
                model,
                vector,
                crate::x32::ParallelBootConfig {
                    main: profile.main,
                    video: profile.video,
                    save,
                },
            )?
        } else {
            Self::new_synthetic_x32_blank_video_post_ready(
                rom,
                config,
                model,
                vector,
                profile.main,
                profile.video,
            )?
        };
        machine
            .bus
            .x32
            .as_mut()
            .unwrap()
            .enable_hint_vector(profile.vector)?;
        machine.validate_x32_state()?;
        Ok(machine)
    }
}
