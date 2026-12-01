use super::*;
mod run;
mod state;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Policy {
    FunctionalPostInstructionMinimumAndGrantStalls,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FaultKind {
    Cpu,
    Interrupt,
    Peripheral,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClockFault {
    pub processor: Option<Processor>,
    pub pc: u32,
    pub kind: FaultKind,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClockError {
    pub fault: ClockFault,
    pub source: Option<ServiceError>,
}
impl From<ClockFault> for ClockError {
    fn from(fault: ClockFault) -> Self {
        Self {
            fault,
            source: None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub master: u64,
    pub release_boundary: u64,
    pub elapsed: u64,
    pub fraction: u8,
    pub debt: [u8; 2],
    pub fault: Option<ClockFault>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Clock {
    now: u64,
    origin: u64,
    released: bool,
    elapsed: u64,
    fraction: u8,
    debt: [u8; 2],
    charged: [u64; 2],
    polls: [u64; 2],
    zero: [u64; 2],
    abandoned: u64,
    fault: Option<ClockFault>,
}
fn ratio(master: u64) -> (u64, u8) {
    (
        master / 7 * 3 + master % 7 * 3 / 7,
        (master % 7 * 3 % 7) as u8,
    )
}
impl Clock {
    fn new(now: u64) -> Self {
        Self {
            now,
            origin: now,
            released: false,
            elapsed: 0,
            fraction: 0,
            debt: [0; 2],
            charged: [0; 2],
            polls: [0; 2],
            zero: [0; 2],
            abandoned: 0,
            fault: None,
        }
    }
    pub(super) fn restart(&mut self) {
        *self = Self::new(self.now);
    }
    pub(super) fn rebase(&mut self, now: u64) {
        *self = Self::new(now);
    }
    fn snapshot(&self) -> Snapshot {
        Snapshot {
            master: self.now,
            release_boundary: self.origin,
            elapsed: self.elapsed,
            fraction: self.fraction,
            debt: self.debt,
            fault: self.fault,
        }
    }
}
impl InstructionModel {
    pub fn post_instruction_clock(&self) -> Option<Snapshot> {
        self.post_instruction.as_ref().map(Clock::snapshot)
    }
    pub(crate) fn enable_post_instruction_clock(
        &mut self,
        policy: Policy,
        now: u64,
    ) -> anyhow::Result<()> {
        self.validate_owner()?;
        anyhow::ensure!(
            self.post_instruction.is_none()
                && self.main.is_some()
                && self.control.as_ref().is_some_and(|c| c.stage == 0)
                && self
                    .initialization
                    .as_ref()
                    .is_some_and(|c| c.elapsed_clocks() == 0)
                && self.video.as_ref().is_none_or(|v| v.elapsed() == 0),
            "post-instruction clock requires fresh held MAIN owner"
        );
        let mut digest = Sha256::new();
        digest.update(b"32X functional post-MAIN-instruction 3/7 master, release-boundary phase0, Master then Slave, one logical pending poll cycle plus later total retirement floor max(minimum,1), peripheral-before-service, raster already at MAIN endpoint, atomic service-batch rollback on sticky fault 1");
        digest.update(self.identity);
        digest.update([match policy {
            Policy::FunctionalPostInstructionMinimumAndGrantStalls => 1,
        }]);
        self.identity = digest.finalize().into();
        let binding = u64::from_le_bytes(self.identity[..8].try_into().unwrap()) & !1;
        self.bindings = [binding, binding | 1];
        self.post_instruction = Some(Clock::new(now));
        Ok(())
    }
    pub(crate) fn rebase_post_instruction_clock(&mut self, now: u64) {
        if let Some(clock) = &mut self.post_instruction {
            clock.rebase(now);
        }
    }
    pub(super) fn validate_post_instruction(&self) -> anyhow::Result<()> {
        let Some(c) = &self.post_instruction else {
            return Ok(());
        };
        anyhow::ensure!(
            self.main.is_some() && c.origin <= c.now && c.released == self.processors_released(),
            "post-instruction epoch"
        );
        anyhow::ensure!(
            self.video
                .as_ref()
                .is_none_or(|v| v.elapsed() <= ratio(c.now).0),
            "post-instruction video clock bound"
        );
        let (ticks, phase) = ratio(c.now - c.origin);
        anyhow::ensure!(
            c.elapsed == ticks
                && c.fraction == phase
                && self
                    .initialization
                    .as_ref()
                    .is_some_and(|v| v.elapsed_clocks() == ticks),
            "post-instruction clock history"
        );
        let maximum = zeff_sh2::decode::FORMS
            .iter()
            .map(|f| f.minimum_cycles)
            .max()
            .unwrap()
            .max(9);
        for i in 0..2 {
            let cost = self.cpus[i]
                .instruction_minima()
                .checked_add(c.polls[i])
                .and_then(|v| v.checked_add(c.zero[i]))
                .and_then(|v| v.checked_add(c.abandoned));
            anyhow::ensure!(
                c.debt[i] < maximum
                    && cost == Some(c.charged[i])
                    && c.elapsed.checked_add(u64::from(c.debt[i])) == Some(c.charged[i]),
                "post-instruction cost history"
            );
        }
        anyhow::ensure!(
            c.abandoned <= c.elapsed && (c.fault.is_some()) == (c.abandoned != 0),
            "post-instruction fault history"
        );
        if let Some(fault) = c.fault {
            anyhow::ensure!(
                fault.processor.is_some() == (fault.kind != FaultKind::Peripheral)
                    && (fault.processor.is_some() || fault.pc == 0),
                "post-instruction fault owner"
            );
        }
        if !c.released {
            anyhow::ensure!(*c == Clock::new(c.now), "held post-instruction debt");
        }
        Ok(())
    }
}
