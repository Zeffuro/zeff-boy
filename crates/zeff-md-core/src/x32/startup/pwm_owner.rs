use super::*;

impl Startup {
    pub(in crate::x32) fn pwm(&self) -> Option<&pwm::Pwm> {
        self.pwm.as_deref()
    }

    pub(super) fn pwm_address(request: Request) -> bool {
        (0x20004030..=0x20004039).contains(&request.address)
    }
    pub(super) fn owns_request(&self, request: Request) -> bool {
        Self::register_request(request)
            || Self::pwm_address(request)
                && self
                    .pwm
                    .as_ref()
                    .is_some_and(|pwm| pwm.preflight(request).is_ok())
    }
    pub(super) fn preflight_register(&self, request: Request) -> Result<(), BusError> {
        if Self::pwm_address(request) {
            return self
                .pwm
                .as_ref()
                .ok_or(BusError::PwmProfileUnavailable)?
                .preflight(request);
        }
        if request.address == 0x2000401c
            && self.pwm.as_ref().is_some_and(|pwm| pwm.source_history())
        {
            return Err(BusError::PwmProfileUnavailable);
        }
        Ok(())
    }
    pub(super) fn complete_register(&mut self, request: Request) -> Result<u32, BusError> {
        self.preflight_register(request)?;
        if Self::pwm_address(request) {
            self.pwm.as_mut().unwrap().access(request)
        } else {
            Ok(0)
        }
    }
}

impl InstructionModel {
    pub(in crate::x32) fn pwm_device(&self) -> Option<&pwm::Pwm> {
        self.startup.as_ref()?.pwm()
    }

    pub(crate) fn pwm_level(&self) -> [i32; 2] {
        if self.processors_released() {
            self.pwm_device().map_or([0; 2], |pwm| pwm.signal().level())
        } else {
            [0; 2]
        }
    }

    // A logical PWM epoch and programming phase policy, not a physical reset/clock claim.
    pub(crate) fn enable_pwm_boundary(&mut self, policy: pwm::Policy) -> anyhow::Result<()> {
        self.validate_owner()?;
        let startup = self
            .startup
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("startup owner absent"))?;
        anyhow::ensure!(
            startup.pwm.is_none() && self.control.as_ref().is_some_and(|c| c.stage == 0),
            "PWM requires a fresh held startup owner"
        );
        let pwm = pwm::Pwm::new(policy)?;
        let mut writer = zeff_emu_common::save_state::StateWriter::new();
        pwm.write_state(&mut writer);
        let mut digest = Sha256::new();
        digest.update(b"32X logical PWM epoch aligned 1:1 with supplied initialization clocks 1");
        digest.update(self.identity);
        digest.update(writer.into_bytes());
        self.identity = digest.finalize().into();
        let binding = u64::from_le_bytes(self.identity[..8].try_into().unwrap()) & !1;
        self.bindings = [binding, binding | 1];
        self.startup.as_mut().unwrap().pwm = Some(Box::new(pwm));
        Ok(())
    }
    pub fn pwm_snapshot(&self) -> Option<pwm::Snapshot> {
        self.startup
            .as_ref()?
            .pwm
            .as_ref()
            .map(|pwm| pwm.snapshot())
    }
}

impl Startup {
    pub(in crate::x32) fn preflight_main_pwm(&self, request: Request) -> Result<(), BusError> {
        let pwm = self.pwm.as_ref().ok_or(BusError::PwmProfileUnavailable)?;
        pwm.preflight(request)?;
        if !pwm.ready(request) {
            return Err(BusError::PwmProfileUnavailable);
        }
        Ok(())
    }
    pub(in crate::x32) fn complete_main_pwm(&mut self, request: Request) -> Result<u32, BusError> {
        self.pwm
            .as_mut()
            .ok_or(BusError::PwmProfileUnavailable)?
            .access(request)
    }
    pub(in crate::x32) fn read_main_pwm(&self, request: Request) -> Result<u32, BusError> {
        self.pwm
            .as_ref()
            .ok_or(BusError::PwmProfileUnavailable)?
            .clone()
            .access(request)
    }
}
