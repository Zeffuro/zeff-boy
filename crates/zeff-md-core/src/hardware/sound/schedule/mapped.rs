use super::*;

impl PendingSound {
    pub(super) fn refresh_captured<C: crate::sound_trace::SoundCapture>(
        &mut self,
        cpu: &Cpu,
        memory: &SoundMemory,
        cartridge: &Cartridge,
        source: (&Audio, Option<SoundRomMap>),
        capture: &mut C,
    ) -> Result<(), SoundFault> {
        if self.mapped_rom.is_some() || self.mapped_write.is_some() {
            capture.discard_pending();
            self.refresh_mapped_reads(cpu, memory, cartridge, source)
        } else {
            self.refresh_reads_captured(cpu, memory, cartridge, source.0, capture)
        }
    }

    #[cfg(test)]
    pub(crate) fn mapped_read_witness(&self) -> Option<(SoundRomMap, BankAccess)> {
        self.mapped_rom.zip(self.bank_access)
    }
    pub(super) fn guard_mapped_shape(&self) -> Result<(), SoundFault> {
        if self.mapped_write.is_some() {
            return self.guard_mapped_write_shape();
        }
        let fail = SoundFault::ExpansionUnavailable;
        let access = self.bank_access.ok_or(fail)?;
        let replay = self.replay.ok_or(fail)?;
        let readonly_bit = replay.cycles == 4
            && self.instruction.opcode == 0xcb
            && !self.state.pending()
            && replay
                .preparation
                .state
                .next_readonly_bit_address()
                .is_some_and(|address| {
                    address >= SOUND_BANK_WINDOW
                        && address == self.cpu.regs().hl()
                        && access.address
                            == (u32::from(replay.bank) << SOUND_BANK_SHIFT)
                                | u32::from(address & (SOUND_BANK_WINDOW - 1))
                });
        if self.mapped_rom.is_none()
            || self
                .mapped_rom
                .is_some_and(|map| map.capture(access.address) != map)
            || !self.any_bank_access
            || self.observed_bank_access != Some(access)
            || access.direction != Direction::Read
            || replay.bank_identity != Some((access.address, Direction::Read))
            || u32::from(replay.bank) != access.address >> SOUND_BANK_SHIFT
            || self.memory.bank != replay.bank
            || replay.accesses != 1
            || !(replay.cycles == 3 || readonly_bit)
            || !replay.preparation.bounded
            || replay.preparation.state.next_segment_reads_opcode()
            || self.instruction.pc > SOUND_RAM_END
            || self.instruction.cycles < replay.cycles
            || self.writes != WorkWrites::default()
            || self.register_writes != RegisterWrites::default()
            || self.sf001_writes != Sf001Writes::default()
            || self.sf002_writes != Sf002Writes::default()
            || self.psg_writes != PsgWrites::default()
            || self.opn2_writes != Opn2Writes::default()
        {
            return Err(fail);
        }
        Ok(())
    }
    pub(super) fn guard_x32_policy(
        &self,
        cartridge: &Cartridge,
        mapped: bool,
    ) -> Result<(), SoundFault> {
        if self.mapped_rom.is_none() {
            return self.guard_x32_local();
        }
        if !mapped {
            return Err(SoundFault::ExpansionUnavailable);
        }
        self.guard_mapped_shape()?;
        let access = self.bank_access.unwrap();
        if let Some(write) = self.mapped_write {
            return (self.mapped_rom.unwrap().write_target(
                cartridge,
                access.address,
                access.value,
            ) == Some(write.transfer))
            .then_some(())
            .ok_or(SoundFault::ExpansionUnavailable);
        }
        if self
            .mapped_rom
            .unwrap()
            .read(cartridge, access.address)
            .ok()
            != Some(access.value)
        {
            return Err(SoundFault::ExpansionUnavailable);
        }
        Ok(())
    }
    pub(super) fn refresh_mapped_reads(
        &mut self,
        cpu: &Cpu,
        memory: &SoundMemory,
        cartridge: &Cartridge,
        source: (&Audio, Option<SoundRomMap>),
    ) -> Result<(), SoundFault> {
        let (audio, map) = source;
        if self.mapped_write.is_some() {
            return self.refresh_mapped_write(cpu, memory, cartridge, map);
        }
        if self.mapped_rom.is_none() {
            return self.refresh_reads(cpu, memory, cartridge, audio);
        }
        self.guard_x32_policy(cartridge, true)?;
        let replay = self.replay.unwrap();
        let map = map.ok_or(SoundFault::ExpansionUnavailable)?;
        let mut source = memory.snapshot();
        source.bank = replay.bank;
        let mut refreshed = Self::prepare_with_policy(
            cpu,
            &source,
            cartridge,
            Preparation {
                opn2_status: audio.opn2_status_at(self.deadline),
                ..replay.preparation
            },
            PreparationPolicy {
                irq_asserted: replay.irq_asserted,
                legacy_relative: None,
                x32_map: Some(map),
            },
        )?;
        refreshed.guard_x32_policy(cartridge, true)?;
        let next = refreshed.replay.unwrap();
        if next.cycles != replay.cycles
            || next.accesses != replay.accesses
            || next.bank_identity != replay.bank_identity
            || refreshed.instruction.pc != self.instruction.pc
            || refreshed.instruction.opcode != self.instruction.opcode
        {
            return Err(SoundFault::UnstableCartridgeRead {
                pc: self.instruction.pc,
            });
        }
        let waits = self
            .instruction
            .cycles
            .checked_sub(replay.cycles)
            .ok_or(SoundFault::ClockOverflow)?;
        refreshed.extend_bus_segment(u64::from(waits))?;
        if refreshed.deadline != self.deadline {
            return Err(SoundFault::ClockOverflow);
        }
        refreshed.start = self.start;
        refreshed.trace_origin = self.trace_origin;
        *self = refreshed;
        Ok(())
    }
}

impl SoundSchedule {
    pub(super) fn guard_x32_pending(&self, cartridge: &Cartridge) -> Result<(), SoundFault> {
        if !self.x32_mapped_rom {
            return self.guard_x32_local_pending();
        }
        if let Some(pending) = &self.pending {
            pending.guard_x32_policy(cartridge, self.x32_mapped_rom)?;
        }
        Ok(())
    }
    pub(crate) fn validate_x32_mapped(
        &self,
        cpu: &Cpu,
        memory: &SoundMemory,
        cartridge: &Cartridge,
        current: (u64, SoundRomMap),
    ) -> anyhow::Result<()> {
        let (now, current) = current;
        self.validate_state(cpu, now)?;
        current.validate(cartridge)?;
        anyhow::ensure!(
            self.x32_local_only && self.x32_mapped_rom,
            "mapped SOUND policy absent"
        );
        let Some(pending) = &self.pending else {
            return Ok(());
        };
        let Some(map) = pending.mapped_rom else {
            return self.validate_x32_local(cpu, memory, cartridge, now);
        };
        anyhow::ensure!(current.stage != 0, "mapped SOUND before ADEN epoch");
        pending
            .guard_x32_policy(cartridge, true)
            .map_err(|e| anyhow::anyhow!("mapped SOUND witness: {e:?}"))?;
        if pending.mapped_write.is_none() {
            map.validate_readback(current, pending.bank_access.unwrap().address)?;
        } else {
            anyhow::ensure!(
                current
                    .write_target(
                        cartridge,
                        pending.bank_access.unwrap().address,
                        pending.bank_access.unwrap().value
                    )
                    .is_some(),
                "SOUND current write map unavailable"
            );
        }
        let replay = pending.mapped_replay().unwrap();
        anyhow::ensure!(replay.preparation.now <= now, "future SOUND preparation");
        let mut source = memory.snapshot();
        source.bank = replay.bank;
        let mut verified = PendingSound::prepare_with_policy(
            cpu,
            &source,
            cartridge,
            replay.preparation,
            PreparationPolicy {
                irq_asserted: replay.irq_asserted,
                legacy_relative: None,
                x32_map: Some(map),
            },
        )
        .map_err(|e| anyhow::anyhow!("mapped SOUND reconstruction: {e:?}"))?;
        let waits = pending
            .instruction
            .cycles
            .checked_sub(replay.cycles)
            .ok_or_else(|| anyhow::anyhow!("mapped SOUND wait accounting"))?;
        anyhow::ensure!(
            verified
                .start
                .checked_add(u64::from(waits) * SOUND_CPU_DIVISOR)
                == Some(pending.start),
            "mapped SOUND reservation start"
        );
        verified
            .extend_bus_segment(u64::from(waits))
            .map_err(|e| anyhow::anyhow!("{e:?}"))?;
        verified.start = pending.start;
        anyhow::ensure!(
            pending.cpu == verified.cpu
                && pending.state == verified.state
                && pending.instruction == verified.instruction
                && pending.deadline == verified.deadline
                && pending.memory.ram == verified.memory.ram
                && pending.memory.bank == verified.memory.bank
                && pending.memory.irq_asserted == verified.memory.irq_asserted
                && pending.bank_access == verified.bank_access
                && pending.observed_bank_access == verified.observed_bank_access
                && pending.replay == verified.replay
                && pending.mapped_rom == verified.mapped_rom
                && pending.mapped_write == verified.mapped_write,
            "mapped SOUND continuation effects mismatch"
        );
        Ok(())
    }
}
