use super::*;
use zeff_sh2::bus::{AccessKind, Request, Width};

mod port;
pub(super) mod pwm;
mod pwm_owner;
mod state;
mod timer;
pub(super) use port::Port;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Policy {
    StrictActiveTimersQuiescentAdapter,
    CompatibleActiveTimersQuiescentAdapter,
}
impl Policy {
    fn tag(self) -> u8 {
        match self {
            Self::StrictActiveTimersQuiescentAdapter => 0,
            Self::CompatibleActiveTimersQuiescentAdapter => 1,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Startup {
    policy: Policy,
    timers: [timer::Timer; 2],
    pending: [bool; 2],
    pwm: Option<Box<pwm::Pwm>>,
}
impl Startup {
    fn new(policy: Policy) -> Self {
        Self {
            policy,
            timers: [timer::Timer::default(), timer::Timer::default()],
            pending: [false; 2],
            pwm: None,
        }
    }
    pub(in crate::x32) fn reset(&mut self) {
        let pwm = self.pwm.as_ref().map(|pwm| pwm.policy());
        *self = Self::new(self.policy);
        self.pwm = pwm.map(|policy| Box::new(pwm::Pwm::new(policy).unwrap()));
    }
    pub(in crate::x32) fn advance_events(&mut self, clocks: u64) -> bool {
        let event = self
            .pwm
            .as_mut()
            .is_some_and(|pwm| pwm.advance_event(clocks));
        for timer in &mut self.timers {
            timer.advance(clocks);
        }
        event
    }
    pub(in crate::x32) fn owns_register(&self, index: usize) -> bool {
        self.pending[index]
    }
    fn register_request(request: Request) -> bool {
        request.kind == AccessKind::Data
            && match (request.address, request.width, request.write) {
                (
                    0x20004014 | 0x20004016 | 0x20004018 | 0x2000401a | 0x2000401c,
                    Width::Word,
                    Some(_),
                ) => true,
                (0x20004001, Width::Byte, Some(value)) => value as u8 == 0,
                _ => false,
            }
    }
}
impl InstructionModel {
    // Active /8 timers from release and an empty adapter IRQ history are caller preconditions.
    pub(crate) fn enable_startup_boundary(&mut self, policy: Policy) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.startup.is_none() && self.control.as_ref().is_some_and(|c| c.stage == 0),
            "startup requires fresh held control owner"
        );
        self.validate_owner()?;
        anyhow::ensure!(
            self.initialization.as_ref().unwrap().elapsed_clocks() == 0,
            "startup clock history absent"
        );
        let mut digest = Sha256::new();
        digest.update(b"32X active-from-release /8 FRT and quiescent adapter IRQ history 1");
        digest.update(self.identity);
        digest.update([policy.tag()]);
        self.identity = digest.finalize().into();
        let binding = u64::from_le_bytes(self.identity[..8].try_into().unwrap()) & !1;
        self.bindings = [binding, binding | 1];
        self.startup = Some(Box::new(Startup::new(policy)));
        Ok(())
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(super) use tests::contract;

#[cfg(test)]
mod pwm_owner_tests;
#[cfg(test)]
pub(super) use pwm_owner_tests::contract as pwm_contract;

#[cfg(test)]
mod pwm_consensus_tests;
