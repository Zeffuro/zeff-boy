use super::*;
use crate::sound_trace::SoundCapture;

impl SoundSchedule {
    pub(crate) fn advance_owned<C: SoundCapture>(
        &mut self,
        cpu: &mut Cpu,
        memory: &mut SoundMemory,
        cartridge: &mut Cartridge,
        ram: &mut [u8],
        interval: (
            SoundInterval<'_>,
            Option<SoundRomMap>,
            Option<&mut crate::x32::InstructionModel>,
            &mut C,
        ),
    ) -> bool {
        let (interval, mut x32_map, mut owner, capture) = interval;
        let SoundInterval {
            ticks,
            occupied,
            audio,
            sound_irq,
        } = interval;
        if self.x32_mapped_rom && !self.x32_local_only
            || self.x32_mapped_rom != x32_map.is_some()
            || x32_map.is_some_and(|map| map.validate(cartridge).is_err())
        {
            self.fault = Some(SoundFault::ExpansionUnavailable);
            audio.request_advance_to(ticks.end);
            return false;
        }
        let mut local = !occupied.iter().any(|slot| slot.requester == Requester::VDP);
        if audio.trace.is_enabled() || occupied.iter().any(|slot| slot.requester == Requester::VDP)
        {
            self.materialize_epoch(cpu, memory, capture);
        }
        if self.fault.is_some() {
            self.materialize_epoch(cpu, memory, capture);
            audio.request_advance_to(ticks.end);
            return false;
        }
        let mut cursor = ticks.start;
        while cursor < ticks.end {
            if let Some(deadline) = self.epoch_deadline() {
                if deadline > ticks.end {
                    break;
                }
                self.publish_epoch(memory, audio, capture);
                cursor = deadline;
                continue;
            }
            if self.pending.is_none() {
                if memory.reset_asserted || memory.requested {
                    self.materialize_epoch(cpu, memory, capture);
                    memory.complete_boundary();
                    break;
                }
                let irq = match sound_irq.map(|irq| irq.asserted_at(cursor)).transpose() {
                    Ok(irq) => memory.irq_asserted || irq.unwrap_or(false),
                    Err(error) => {
                        self.materialize_epoch(cpu, memory, capture);
                        self.fault = Some(SoundFault::VdpTiming(error));
                        break;
                    }
                };
                if !occupied.iter().any(|slot| slot.requester == Requester::VDP)
                    && !audio.trace.is_enabled()
                    && self.prepare_epoch(cpu, memory, cursor, irq, capture)
                {
                    continue;
                }
                match PendingSound::prepare_into_captured::<C::Attempt>(
                    &mut self.pending,
                    cpu,
                    memory,
                    cartridge,
                    Preparation {
                        now: cursor,
                        state: self.state,
                        bounded: true,
                        opn2_status: 0,
                    },
                    PreparationPolicy {
                        irq_asserted: irq,
                        legacy_relative: None,
                        x32_map,
                    },
                ) {
                    Ok(attempt) => capture.prepared(attempt),
                    Err(fault) => {
                        self.pending = None;
                        capture.discard_pending();
                        self.fault = Some(fault);
                        break;
                    }
                }
                if audio.trace.is_enabled() {
                    self.pending.as_mut().unwrap().trace_origin =
                        Some(crate::hardware::audio::trace::sound_origin(
                            cpu.regs().pc,
                            memory.bank,
                            cartridge,
                        ));
                }
            }
            if self.x32_local_only
                && let Err(fault) = self.guard_x32_pending(cartridge)
            {
                self.pending = None;
                capture.discard_pending();
                self.fault = Some(fault);
                break;
            }
            if let Err(fault) = self.reserve_pending(occupied, capture) {
                self.pending = None;
                capture.discard_pending();
                self.fault = Some(fault);
                break;
            }
            let pending = self.pending.as_ref().unwrap();
            local &= if pending.bank_access.is_some() {
                pending.start >= ticks.end
            } else {
                !pending.any_bank_access
            };
            let deadline = pending.deadline;
            if deadline > ticks.end {
                break;
            }
            let completed = self.pending.as_mut().unwrap();
            if completed.replay.is_some() {
                audio.flush_pending();
            }
            if let Err(fault) =
                completed.refresh_captured(cpu, memory, cartridge, (audio, x32_map), capture)
            {
                self.pending = None;
                capture.discard_pending();
                self.fault = Some(fault);
                break;
            }
            if self.x32_local_only
                && let Err(fault) = completed.guard_x32_policy(cartridge, self.x32_mapped_rom)
            {
                self.pending = None;
                capture.discard_pending();
                self.fault = Some(fault);
                break;
            }
            if completed
                .sf002_writes
                .validate(cartridge, completed.any_bank_access, completed.bank_access)
                .is_err()
            {
                self.pending = None;
                capture.discard_pending();
                self.fault = Some(SoundFault::UnsupportedAccess {
                    address: cpu.regs().pc,
                    direction: Direction::Write,
                });
                break;
            }
            if let Err(fault) =
                completed.publish_mapped_write(owner.as_deref_mut(), cartridge, &mut x32_map)
            {
                self.pending = None;
                capture.discard_pending();
                self.fault = Some(fault);
                break;
            }
            self.state = completed.state;
            if completed.mapped_rom.is_some() {
                completed.replay = None;
                completed.mapped_write = None;
            }
            completed.publish(cpu, memory, ram, audio, cartridge);
            capture.publish(cpu);
            self.pending = None;
            capture.discard_pending();
            cursor = deadline;
        }
        if self.fault.is_some() {
            capture.fault();
        }
        audio.request_advance_to(ticks.end);
        local && self.fault.is_none()
    }
}
