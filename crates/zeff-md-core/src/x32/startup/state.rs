use super::*;
use zeff_emu_common::save_state::{StateReader, StateWriter};

impl Startup {
    pub(in crate::x32) fn write_state(&self, w: &mut StateWriter) {
        w.write_u8(self.policy.tag());
        w.write_u8(u8::from(self.pwm.is_some()));
        for pending in self.pending {
            w.write_bool(pending);
        }
        for timer in &self.timers {
            timer.write_state(w);
        }
        if let Some(pwm) = &self.pwm {
            w.write_bytes(b"X32PWM01");
            pwm.write_state(w);
        }
    }
    pub(in crate::x32) fn read_state(&mut self, r: &mut StateReader<'_>) -> anyhow::Result<()> {
        anyhow::ensure!(
            r.read_u8()? == self.policy.tag(),
            "timer compatibility policy mismatch"
        );
        anyhow::ensure!(
            r.read_u8()? == u8::from(self.pwm.is_some()),
            "adapter event domain mismatch"
        );
        for pending in &mut self.pending {
            *pending = r.read_bool()?;
        }
        for timer in &mut self.timers {
            *timer = timer::Timer::read_state(r)?;
        }
        if let Some(pwm) = &mut self.pwm {
            let mut tag = [0; 8];
            r.read_exact(&mut tag)?;
            anyhow::ensure!(&tag == b"X32PWM01", "missing PWM owner");
            **pwm = pwm::Pwm::read_state(r, pwm.policy())?;
        }
        Ok(())
    }
    pub(in crate::x32) fn validate(&self, model: &InstructionModel) -> anyhow::Result<()> {
        let control = model
            .control
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("startup control owner absent"))?;
        let clocks = model
            .initialization
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("startup clock owner absent"))?
            .elapsed_clocks();
        for (index, timer) in self.timers.iter().enumerate() {
            timer.validate()?;
            timer.validate_elapsed(clocks)?;
            if self.pending[index] {
                anyhow::ensure!(
                    model.pending[index].is_some_and(|request| self.owns_request(request)),
                    "unowned IRQ-clear or mask transaction"
                );
            }
        }
        if let Some(pwm) = &self.pwm {
            pwm.validate()?;
            pwm.validate_elapsed(clocks)?;
        }
        if !control.released() {
            let mut expected = Self::new(self.policy);
            expected.pwm = self
                .pwm
                .as_ref()
                .map(|pwm| Box::new(pwm::Pwm::new(pwm.policy()).unwrap()));
            anyhow::ensure!(self == &expected, "active held startup owner");
        }
        Ok(())
    }
}
