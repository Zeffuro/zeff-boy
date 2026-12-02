use crate::x32::BusError;
use zeff_sh2::bus::{AccessKind, Request, Width};

pub(crate) mod signal;
mod state;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Policy {
    RestartPhaseOnProgramming {
        status_unused: u16,
    },
    FunctionalFifoDestinationRestartPhase {
        status_unused: u16,
    },
    FunctionalConsensusMonoWaitControlBytesRestartPhase {
        status_unused: u16,
        control_unused: u16,
    },
}

impl Policy {
    pub(in crate::x32) fn tag(self) -> u8 {
        match self {
            Self::RestartPhaseOnProgramming { .. } => 1,
            Self::FunctionalFifoDestinationRestartPhase { .. } => 2,
            Self::FunctionalConsensusMonoWaitControlBytesRestartPhase { .. } => 3,
        }
    }

    pub(in crate::x32) fn status_unused(self) -> u16 {
        match self {
            Self::RestartPhaseOnProgramming { status_unused }
            | Self::FunctionalFifoDestinationRestartPhase { status_unused }
            | Self::FunctionalConsensusMonoWaitControlBytesRestartPhase { status_unused, .. } => {
                status_unused
            }
        }
    }

    pub(in crate::x32) fn control_unused(self) -> Option<u16> {
        match self {
            Self::FunctionalConsensusMonoWaitControlBytesRestartPhase {
                control_unused, ..
            } => Some(control_unused),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub control: u16,
    pub cycle: u16,
    pub phase: u16,
    pub interrupt_divider: u8,
    pub queued: [u8; 2],
    pub effective_widths: [u16; 2],
    pub output_widths: [u16; 2],
    pub occurrence_history: bool,
    pub source_history: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::x32) struct Pwm {
    policy: Policy,
    control: u16,
    cycle: u16,
    phase: u16,
    divider: u8,
    fifo: [[u16; 3]; 2],
    len: [u8; 2],
    effective: [u16; 2],
    occurred: bool,
    source_history: bool,
}

impl Pwm {
    pub(in crate::x32) fn new(policy: Policy) -> anyhow::Result<Self> {
        anyhow::ensure!(
            policy.status_unused() & 0xc000 == 0
                && policy
                    .control_unused()
                    .is_none_or(|value| value & !0xf070 == 0),
            "PWM undefined-input mask"
        );
        Ok(Self {
            policy,
            control: 0,
            cycle: 0,
            phase: 0,
            divider: 0,
            fifo: [[0; 3]; 2],
            len: [0; 2],
            effective: [0; 2],
            occurred: false,
            source_history: false,
        })
    }

    pub(in crate::x32) fn policy(&self) -> Policy {
        self.policy
    }

    fn valid_control(&self, value: u16) -> bool {
        value & !0x0f0f == 0
            && match self.policy {
                Policy::RestartPhaseOnProgramming { .. } => matches!(value & 15, 0 | 5 | 10),
                Policy::FunctionalFifoDestinationRestartPhase { .. }
                | Policy::FunctionalConsensusMonoWaitControlBytesRestartPhase { .. } => {
                    matches!(value & 15, 0 | 1 | 2 | 4 | 5 | 8 | 10)
                }
            }
    }

    fn period(&self) -> u16 {
        self.cycle.wrapping_sub(1) & 0x0fff
    }

    fn interval(&self) -> u8 {
        let value = (self.control >> 8) as u8;
        if value == 0 { 16 } else { value }
    }

    pub(in crate::x32) fn preflight(&self, request: Request) -> Result<(), BusError> {
        if request.kind != AccessKind::Data {
            return Err(BusError::PwmProfileUnavailable);
        }
        if self.consensus_policy() && request.width == Width::Long {
            return match (request.address, request.write) {
                (0x20004034, Some(value)) if value >> 16 <= 0x0fff && value & 0xffff <= 0x0fff => {
                    Ok(())
                }
                _ => Err(BusError::PwmProfileUnavailable),
            };
        }
        if self.consensus_policy() && request.width == Width::Byte {
            let accepted = match (request.address, request.write) {
                (0x20004030 | 0x20004031, Some(value)) => {
                    value <= 255 && self.valid_control(self.control_value(request))
                }
                (0x20004034..=0x20004039, None) => true,
                _ => false,
            };
            return if accepted {
                Ok(())
            } else {
                Err(BusError::PwmProfileUnavailable)
            };
        }
        if request.width != Width::Word {
            return Err(BusError::PwmProfileUnavailable);
        }
        let accepted = match (request.address, request.write) {
            (0x20004030, Some(value)) => {
                value <= u32::from(u16::MAX) && self.valid_control(value as u16)
            }
            (0x20004032, Some(value)) => value <= 0x0fff && value != 1,
            (0x20004034 | 0x20004036 | 0x20004038, Some(value)) => value <= 0x0fff,
            (0x20004034 | 0x20004036, None) => true,
            (0x20004030 | 0x20004038, None) => self.consensus_policy(),
            _ => false,
        };
        if accepted {
            Ok(())
        } else {
            Err(BusError::PwmProfileUnavailable)
        }
    }

    fn consensus_policy(&self) -> bool {
        matches!(
            self.policy,
            Policy::FunctionalConsensusMonoWaitControlBytesRestartPhase { .. }
        )
    }

    fn control_value(&self, request: Request) -> u16 {
        let value = request.write.unwrap() as u16;
        if request.width == Width::Byte {
            if request.address & 1 == 0 {
                self.control & 255 | value << 8
            } else {
                self.control & 0xff00 | value
            }
        } else {
            value
        }
    }

    fn status(&self, channel: usize) -> u16 {
        match self.len[channel] {
            0 => 0x4000,
            3 => 0x8000,
            _ => 0,
        }
    }

    pub(in crate::x32) fn ready(&self, request: Request) -> bool {
        // Admission/ownership remains independent of FIFO changes during a wait.
        !(self.consensus_policy() && request.write.is_none() && request.address == 0x20004038)
            || self.status(0) == self.status(1)
    }

    fn program(&mut self) {
        self.phase = 0;
        self.divider = 0;
    }

    fn push(&mut self, channel: usize, value: u16) {
        let len = usize::from(self.len[channel]);
        if len == 3 {
            self.fifo[channel].copy_within(1..3, 0);
            self.fifo[channel][2] = value;
        } else {
            self.fifo[channel][len] = value;
            self.len[channel] += 1;
        }
    }

    pub(in crate::x32) fn access(&mut self, request: Request) -> Result<u32, BusError> {
        self.preflight(request)?;
        if !self.ready(request) {
            return Err(BusError::PwmProfileUnavailable);
        }
        if request.width == Width::Long {
            let value = request.write.unwrap();
            self.push(0, (value >> 16) as u16);
            self.push(1, value as u16);
            return Ok(0);
        }
        if let Some(value) = request.write {
            let value = if matches!(request.address, 0x20004030 | 0x20004031) {
                self.control_value(request)
            } else {
                value as u16
            };
            match request.address {
                0x20004030 | 0x20004031 => {
                    if self.control != value {
                        self.control = value;
                        self.program();
                    }
                }
                0x20004032 => {
                    self.cycle = value;
                    self.program();
                }
                0x20004034 => self.push(0, value),
                0x20004036 => self.push(1, value),
                0x20004038 => {
                    self.push(0, value);
                    self.push(1, value);
                }
                _ => unreachable!(),
            }
            Ok(0)
        } else {
            if request.address == 0x20004030 {
                return Ok(u32::from(
                    self.control | self.policy.control_unused().unwrap(),
                ));
            }
            let channel = usize::from(request.address & !1 == 0x20004036);
            let word = self.policy.status_unused() | self.status(channel);
            Ok(u32::from(if request.width == Width::Byte {
                if request.address & 1 == 0 {
                    word >> 8
                } else {
                    word & 255
                }
            } else {
                word
            }))
        }
    }

    #[cfg(test)]
    pub(in crate::x32) fn advance(&mut self, clocks: u64) {
        let _ = self.advance_event(clocks);
    }
    pub(in crate::x32) fn advance_event(&mut self, clocks: u64) -> bool {
        if self.control & 15 == 0 {
            return false;
        }
        let period = u64::from(self.period());
        let remainder = clocks % period + u64::from(self.phase);
        let edges = clocks / period + remainder / period;
        self.phase = (remainder % period) as u16;
        if edges == 0 {
            return false;
        }
        self.occurred = true;
        let interval = u64::from(self.interval());
        let remainder = edges % interval + u64::from(self.divider);
        let source = edges / interval != 0 || remainder >= interval;
        self.source_history |= source;
        self.divider = (remainder % interval) as u8;
        for channel in 0..2 {
            let len = usize::from(self.len[channel]);
            let popped = edges.min(len as u64) as usize;
            if popped != 0 {
                self.effective[channel] = self.fifo[channel][popped - 1].wrapping_sub(1) & 0x0fff;
                self.fifo[channel].copy_within(popped..len, 0);
                self.fifo[channel][len - popped..].fill(0);
                self.len[channel] -= popped as u8;
            }
        }
        source
    }

    pub(in crate::x32) fn source_history(&self) -> bool {
        self.source_history
    }

    pub(in crate::x32) fn snapshot(&self) -> Snapshot {
        Snapshot {
            control: self.control,
            cycle: self.cycle,
            phase: self.phase,
            interrupt_divider: self.divider,
            queued: self.len,
            effective_widths: self.effective,
            output_widths: self.routed_widths().map(Option::unwrap_or_default),
            occurrence_history: self.occurred,
            source_history: self.source_history,
        }
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(in crate::x32) use tests::contract;

#[cfg(test)]
mod consensus_tests;
#[cfg(test)]
pub(in crate::x32) use consensus_tests::contract as consensus_contract;
