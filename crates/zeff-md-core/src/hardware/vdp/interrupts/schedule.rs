use super::super::timing::FieldPosition;
use super::*;
use crate::hardware::vdp::{VdpRegisterError, VdpRegisterWrite};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VdpEvent {
    Register(VdpRegisterWrite),
    Interrupt(VdpInterruptEdge),
}

impl VdpEvent {
    pub fn at(self) -> MasterTicks {
        match self {
            Self::Register(write) => write.publish_at,
            Self::Interrupt(edge) => edge.at,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VdpScheduleError {
    Interrupt(VdpInterruptError),
    Register(VdpRegisterError),
    ClockMismatch {
        interrupt: MasterTicks,
        registers: MasterTicks,
    },
    PhaseMismatch,
    CoincidentPublication(MasterTicks),
    CoincidentAcknowledge(MasterTicks),
    EmptyAcknowledgeInterval,
    CoincidentMemory(MasterTicks),
    Read(crate::hardware::vdp::VdpReadError),
    Dma(crate::hardware::vdp::VdpDmaError),
}

impl From<VdpInterruptError> for VdpScheduleError {
    fn from(error: VdpInterruptError) -> Self {
        Self::Interrupt(error)
    }
}
impl From<VdpRegisterError> for VdpScheduleError {
    fn from(error: VdpRegisterError) -> Self {
        Self::Register(error)
    }
}

impl VdpInterrupts {
    pub fn advance_registers_to(
        &mut self,
        at: MasterTicks,
        region: Region,
        registers: &mut VdpRegisterPipeline,
    ) -> Result<Option<VdpEvent>, VdpScheduleError> {
        self.advance_pair(at, region, registers, true)
    }

    pub(crate) fn advance_pair(
        &mut self,
        at: MasterTicks,
        region: Region,
        registers: &mut VdpRegisterPipeline,
        require_display: bool,
    ) -> Result<Option<VdpEvent>, VdpScheduleError> {
        self.advance_pair_with_position(at, region, registers, require_display, &mut None, false)
    }

    // A failed advance may modify this scratch pair.
    pub(in crate::hardware::vdp) fn advance_pair_on_scratch(
        &mut self,
        at: MasterTicks,
        region: Region,
        registers: &mut VdpRegisterPipeline,
        position: &mut Option<FieldPosition>,
    ) -> Result<Option<VdpEvent>, VdpScheduleError> {
        self.advance_pair_with_position(at, region, registers, false, position, true)
    }

    #[inline(always)]
    #[expect(clippy::too_many_arguments)]
    fn advance_pair_with_position(
        &mut self,
        at: MasterTicks,
        region: Region,
        registers: &mut VdpRegisterPipeline,
        require_display: bool,
        position: &mut Option<FieldPosition>,
        on_scratch: bool,
    ) -> Result<Option<VdpEvent>, VdpScheduleError> {
        if self.now != registers.now() {
            return Err(VdpScheduleError::ClockMismatch {
                interrupt: self.now,
                registers: registers.now(),
            });
        }
        let (epoch, published) = registers.published_state();
        if !self.timing.shares_internal_phase(epoch) {
            return Err(VdpScheduleError::PhaseMismatch);
        }
        if at < self.now {
            return Err(VdpInterruptError::TimeReversal {
                current: self.now,
                requested: at,
            }
            .into());
        }
        if self.timing.blank.is_some() {
            return self.advance_blank_pair(at, region, registers, require_display);
        }
        if self.timing.uses_history(registers) {
            return self.advance_anchored_pair(at, region, registers, require_display);
        }
        if on_scratch {
            return self.advance_ordinary_pair(
                at,
                region,
                registers,
                &published,
                require_display,
                position,
            );
        }

        let mut candidate = *self;
        let mut candidate_registers = *registers;
        let event = candidate.advance_ordinary_pair(
            at,
            region,
            &mut candidate_registers,
            &published,
            require_display,
            position,
        )?;
        *self = candidate;
        *registers = candidate_registers;
        Ok(event)
    }

    #[expect(clippy::too_many_arguments)]
    fn advance_ordinary_pair(
        &mut self,
        at: MasterTicks,
        region: Region,
        registers: &mut VdpRegisterPipeline,
        published: &VdpRegisterPipeline,
        require_display: bool,
        position: &mut Option<FieldPosition>,
    ) -> Result<Option<VdpEvent>, VdpScheduleError> {
        let interrupt = match self.timing.next_counter_edge_with_position(
            self.now,
            region,
            published,
            require_display,
            position,
        ) {
            Ok(edge) => Some(edge),
            Err(VdpTimingError::ClockOverflow) => None,
            Err(error) => return Err(VdpInterruptError::from(error).into()),
        };
        let write = registers.pending().filter(|write| write.publish_at <= at);
        if let (Some(edge), Some(write)) = (interrupt, write)
            && edge.at == write.publish_at
            && require_display
        {
            return Err(VdpScheduleError::CoincidentPublication(edge.at));
        }
        let event = match (interrupt.filter(|edge| edge.at <= at), write) {
            (Some(edge), Some(write)) if write.publish_at < edge.at => {
                Some(VdpEvent::Register(write))
            }
            (Some(edge), _) => Some(VdpEvent::Interrupt(edge)),
            (None, Some(write)) => Some(VdpEvent::Register(write)),
            (None, None) => None,
        };
        let horizon = event.map_or(at, VdpEvent::at);
        let edge =
            self.advance_with_edge(horizon, region, published, require_display, |_, _| {
                interrupt.ok_or(VdpTimingError::ClockOverflow)
            })?;
        let write = registers.advance_to(horizon)?;
        self.timing
            .counter_in_mode(
                horizon,
                region,
                &registers.published_state().1,
                require_display,
            )
            .map_err(VdpInterruptError::from)?;
        debug_assert_eq!(
            edge.map(VdpEvent::Interrupt)
                .or(write.map(VdpEvent::Register)),
            event
        );
        Ok(event)
    }

    pub fn complete_scheduled_acknowledge(
        &mut self,
        at: MasterTicks,
        region: Region,
        registers: &mut VdpRegisterPipeline,
    ) -> Result<u8, VdpScheduleError> {
        self.acknowledge_interval(at, region, registers, true)
    }

    pub(crate) fn acknowledge_interval(
        &mut self,
        at: MasterTicks,
        region: Region,
        registers: &mut VdpRegisterPipeline,
        require_display: bool,
    ) -> Result<u8, VdpScheduleError> {
        if at == self.now {
            return Err(VdpScheduleError::EmptyAcknowledgeInterval);
        }
        let mut candidate = *self;
        let mut candidate_registers = *registers;
        while let Some(event) =
            candidate.advance_pair(at, region, &mut candidate_registers, require_display)?
        {
            if event.at() == at {
                return Err(VdpScheduleError::CoincidentAcknowledge(at));
            }
        }
        let level = candidate.complete_acknowledge(&candidate_registers)?;
        *self = candidate;
        *registers = candidate_registers;
        Ok(level)
    }
}
