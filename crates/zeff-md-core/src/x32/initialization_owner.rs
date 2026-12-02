use super::*;

impl InstructionModel {
    pub(super) fn finish_division_step(&mut self, processor: usize, step: Step) {
        if let Some(controller) = &mut self.initialization {
            controller.finish_division_step(processor, step);
        }
    }

    pub(crate) fn enable_initialization(&mut self) -> anyhow::Result<()> {
        let mut reset = Cpu::default();
        reset.begin_reset(ResetKind::PowerOn).unwrap();
        anyhow::ensure!(
            self.initialization.is_none()
                && self.cache.is_some()
                && self.pending == [None; 2]
                && self.cpus == [reset.clone(), reset],
            "initialization profile requires fresh cached CPU owners"
        );
        let mut digest = Sha256::new();
        digest.update(b"32X fixed functional boot controller 1");
        digest.update(self.identity);
        self.identity = digest.finalize().into();
        let binding = u64::from_le_bytes(self.identity[..8].try_into().unwrap()) & !1;
        self.bindings = [binding, binding | 1];
        self.initialization = Some(Box::default());
        Ok(())
    }
    pub fn advance_initialization_clocks(&mut self, clocks: u64) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.post_instruction.is_none(),
            "post-instruction clock owns elapsed time"
        );
        self.advance_owned_clocks(clocks)
    }
    pub(super) fn advance_owned_clocks(&mut self, clocks: u64) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.control
                .as_ref()
                .is_none_or(|control| control.released()),
            "reset-held clock domain"
        );
        if let Some(video) = &self.video {
            video
                .preflight_clocks(clocks)
                .map_err(|error| anyhow::anyhow!("video clock: {error:?}"))?;
        }
        self.initialization
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("initialization controller absent"))?
            .advance(clocks)?;
        if let Some(system) = &mut self.system {
            system.advance_dreq(clocks);
        }
        if let Some(video) = &mut self.video {
            video.advance(clocks);
        }
        if let Some(startup) = &mut self.startup {
            let event = startup.advance_events(clocks);
            if event && let Some(interrupts) = &mut self.interrupts {
                interrupts.pwm_event();
            }
        }
        Ok(())
    }
}
