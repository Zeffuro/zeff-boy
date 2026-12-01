use super::*;
use crate::cartridge::SaveMemory;
use crate::x32::PwmTrace;
impl InstructionModel {
    #[cfg(test)]
    pub(crate) fn finish_post_instruction(
        &mut self,
        now: u64,
        elapsed: u64,
        save: Option<&mut SaveMemory>,
        serial: Option<cartridge_save::SerialClock>,
    ) -> Result<(), ClockError> {
        self.finish_post_instruction_with_pwm(now, elapsed, save, serial, None)
    }

    pub(crate) fn finish_post_instruction_with_pwm(
        &mut self,
        now: u64,
        elapsed: u64,
        mut save: Option<&mut SaveMemory>,
        serial: Option<cartridge_save::SerialClock>,
        mut pwm: Option<&mut PwmTrace>,
    ) -> Result<(), ClockError> {
        let Some(c) = &self.post_instruction else {
            return Ok(());
        };
        if let Some(fault) = c.fault {
            return Err(fault.into());
        }
        let unavailable = ClockFault {
            processor: None,
            pc: 0,
            kind: FaultKind::Peripheral,
        };
        if c.now.checked_add(elapsed) != Some(now) {
            return Err(unavailable.into());
        }
        let released = self.processors_released();
        if !c.released || !released {
            if released
                && let Some(trace) = &mut pwm
                && let Some(pwm) = self.pwm_device()
            {
                trace.release(pwm.signal(), elapsed);
            }
            let c = self.post_instruction.as_mut().unwrap();
            c.rebase(now);
            c.released = released;
            return Ok(());
        }
        let starting_fraction = c.fraction;
        if let Some(trace) = &mut pwm {
            trace.reset(
                self.pwm_device()
                    .map(|pwm| pwm.signal())
                    .unwrap_or_default(),
            );
        }
        let (total, fraction) = ratio(now - c.origin);
        let ticks = total - c.elapsed;
        if ticks == 0 {
            let c = self.post_instruction.as_mut().unwrap();
            c.now = now;
            c.fraction = fraction;
            return Ok(());
        }
        // One checkpoint per post-instruction batch, never per service edge.
        let checkpoint = self.clone();
        let saved = save.as_deref().cloned();
        let result = self.run_post_instruction(
            ticks,
            save.as_deref_mut(),
            serial,
            pwm.as_deref_mut(),
            starting_fraction,
        );
        if let Err(error) = &result {
            *self = checkpoint;
            if let (Some(out), Some(before)) = (save, saved) {
                *out = before;
            }
            if let Some(trace) = pwm
                && let Some(mut pwm) = self.pwm_device().cloned()
            {
                trace.reset(pwm.signal());
                for tick in 1..=ticks {
                    pwm.advance_event(1);
                    trace.tick(pwm.signal(), tick, starting_fraction);
                }
            }
            self.advance_owned_clocks(ticks)
                .expect("bounded epoch clock range");
            let c = self.post_instruction.as_mut().unwrap();
            c.abandoned += ticks;
            for charged in &mut c.charged {
                *charged += ticks;
            }
            c.fault = Some(error.fault);
        }
        let c = self.post_instruction.as_mut().unwrap();
        c.now = now;
        c.elapsed = total;
        c.fraction = fraction;
        result
    }
    fn run_post_instruction(
        &mut self,
        ticks: u64,
        mut save: Option<&mut SaveMemory>,
        serial: Option<cartridge_save::SerialClock>,
        mut pwm: Option<&mut PwmTrace>,
        starting_fraction: u8,
    ) -> Result<(), ClockError> {
        for tick in 1..=ticks {
            self.advance_owned_clocks(1).map_err(|_| ClockFault {
                processor: None,
                pc: 0,
                kind: FaultKind::Peripheral,
            })?;
            for (i, role) in [Processor::Master, Processor::Slave]
                .into_iter()
                .enumerate()
            {
                let c = self.post_instruction.as_mut().unwrap();
                if c.debt[i] != 0 {
                    c.debt[i] -= 1;
                    continue;
                }
                let before = self.cpus[i].instruction_minima();
                let pc = self.cpus[i].registers.pc;
                let step = self
                    .service_clocked(role, true, save.as_deref_mut(), serial)
                    .map_err(|error| ClockError {
                        fault: ClockFault {
                            processor: Some(role),
                            pc,
                            kind: if matches!(&error, ServiceError::Interrupt(_)) {
                                FaultKind::Interrupt
                            } else {
                                FaultKind::Cpu
                            },
                        },
                        source: Some(error),
                    })?;
                if matches!(step, Step::Sleeping) || self.cpus[i].sleeping() {
                    return Err(ClockFault {
                        processor: Some(role),
                        pc,
                        kind: FaultKind::Cpu,
                    }
                    .into());
                }
                let minimum = self.cpus[i].instruction_minima() - before;
                let cost = minimum.max(1);
                let c = self.post_instruction.as_mut().unwrap();
                if matches!(step, Step::Waiting { .. }) {
                    c.polls[i] += 1;
                } else if minimum == 0 {
                    c.zero[i] += 1;
                }
                c.charged[i] += cost;
                c.debt[i] = (cost - 1) as u8;
            }
            if let Some(trace) = &mut pwm
                && let Some(pwm) = self.pwm_device()
            {
                trace.tick(pwm.signal(), tick, starting_fraction);
            }
        }
        Ok(())
    }
}
