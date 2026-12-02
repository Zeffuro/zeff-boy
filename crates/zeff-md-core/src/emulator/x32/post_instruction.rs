use super::*;
use crate::x32::{
    PostInstructionClockFault, PostInstructionClockPolicy, PostInstructionFaultKind, PwmTrace,
};
impl Emulator {
    pub fn enable_synthetic_x32_post_instruction_clock(
        &mut self,
        policy: PostInstructionClockPolicy,
    ) -> Result<()> {
        ensure!(
            self.bus.owned.is_none()
                && self.bus.cpu_clock.0 == PRIME_CLOCKS
                && self.bus.now.get() == PRIME_CLOCKS * MAIN_CPU_DIVISOR,
            "post-instruction clock requires freshly primed frontend"
        );
        let before = self.bus.x32.clone();
        let result = (|| {
            self.bus
                .x32
                .as_mut()
                .ok_or_else(|| anyhow::anyhow!("32X absent"))?
                .enable_post_instruction_clock(policy, self.bus.now.get())?;
            self.validate_x32_state()
        })();
        if result.is_err() {
            self.bus.x32 = before;
        } else {
            self.bus.audio.enable_pwm_output();
        }
        result
    }
    pub(in crate::emulator) fn preflight_post_instruction_clock(
        &self,
    ) -> std::result::Result<(), MachineFault> {
        if let Some(c) = self
            .bus
            .x32
            .as_ref()
            .and_then(|m| m.post_instruction_clock())
        {
            if let Some(fault) = c.fault {
                return Err(MachineFault::X32Clock(fault.into()));
            }
            if c.master != self.bus.now.get() {
                return Err(MachineFault::X32Clock(
                    PostInstructionClockFault {
                        processor: None,
                        pc: 0,
                        kind: PostInstructionFaultKind::Peripheral,
                    }
                    .into(),
                ));
            }
        }
        Ok(())
    }
    pub(in crate::emulator) fn finish_post_instruction_clock(
        &mut self,
        elapsed: u64,
        pwm_phase: Option<u64>,
    ) -> std::result::Result<(), MachineFault> {
        let Some(model) = self
            .bus
            .x32
            .as_mut()
            .filter(|m| m.post_instruction_clock().is_some())
        else {
            return Ok(());
        };
        let save = if model.parallel_owner().is_some() {
            self.bus.cartridge.save.as_mut()
        } else {
            None
        };
        let serial = model
            .parallel_owner()
            .and_then(|o| o.serial_clock(self.bus.now.get(), self.bus.region.master_hz()));
        let mut pwm = pwm_phase.map(|_| PwmTrace::default());
        let outcome = model.finish_post_instruction_with_pwm(
            self.bus.now.get(),
            elapsed,
            save,
            serial,
            pwm.as_mut(),
        );
        if let Some((phase, trace)) = pwm_phase.zip(pwm) {
            self.bus.audio.publish_pwm(trace, phase, elapsed);
        }
        outcome.map_err(MachineFault::X32Clock)
    }
    pub(in crate::emulator) fn rebase_post_instruction_clock(&mut self) {
        if let Some(model) = &mut self.bus.x32 {
            model.rebase_post_instruction_clock(self.bus.now.get());
        }
    }
    pub(super) fn validate_post_instruction_clock(&self) -> Result<()> {
        ensure!(
            self.bus
                .x32
                .as_ref()
                .and_then(|m| m.post_instruction_clock())
                .is_none_or(|c| c.master == self.bus.now.get()),
            "post-instruction frontend epoch"
        );
        Ok(())
    }
}
