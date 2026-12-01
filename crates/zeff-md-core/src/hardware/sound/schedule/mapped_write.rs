use super::*;
use crate::x32::{InstructionModel, SoundWrite};
use zeff_z80::CycleKind;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct WriteReplay {
    pub transfer: SoundWrite,
    pub source: ReadReplay,
}

impl PendingSound {
    pub(super) fn mapped_replay(&self) -> Option<ReadReplay> {
        self.replay.or(self.mapped_write.map(|write| write.source))
    }
    pub(super) fn guard_mapped_write_shape(&self) -> Result<(), SoundFault> {
        let fail = SoundFault::ExpansionUnavailable;
        let write = self.mapped_write.ok_or(fail)?;
        let source = write.source;
        let access = BankAccess {
            address: write.transfer.address(),
            direction: Direction::Write,
            value: write.transfer.value(),
        };
        let map = self.mapped_rom.ok_or(fail)?;
        if self.replay.is_some()
            || map != map.capture_write()
            || !self.any_bank_access
            || self.bank_access != Some(access)
            || self.observed_bank_access != Some(access)
            || source.bank_identity != Some((access.address, Direction::Write))
            || u32::from(source.bank) != access.address >> SOUND_BANK_SHIFT
            || self.memory.bank != source.bank
            || source.accesses != 1
            || source.cycles != 3
            || !source.preparation.bounded
            || source.preparation.opn2_status != 0
            || source.preparation.state.next_memory_cycle() != Some(3)
            || source.preparation.state.next_segment_reads_opcode()
            || self.instruction.pc > SOUND_RAM_END
            || self.instruction.cycles < 3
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
    pub(super) fn guard_mapped_write_cycle(&self, cpu: &Cpu) -> Result<(), SoundFault> {
        let fail = SoundFault::ExpansionUnavailable;
        let write = self.mapped_write.ok_or(fail)?;
        let bytes = cpu.instruction_bytes();
        let (opcode, low, high, word) = match bytes {
            [opcode @ (0x22 | 0x32), low, high] => (*opcode, *low, *high, cpu.regs().hl()),
            [prefix @ (0xdd | 0xfd), opcode @ (0x22 | 0x32), low, high] => (
                *opcode,
                *low,
                *high,
                if *prefix == 0xdd {
                    cpu.regs().ix
                } else {
                    cpu.regs().iy
                },
            ),
            _ => return Err(fail),
        };
        let address = u16::from_le_bytes([low, high]);
        let (address, value) = if opcode == 0x32 {
            if self.state.pending() {
                return Err(fail);
            }
            (address, cpu.regs().a)
        } else {
            let second = usize::from(!self.state.pending());
            (
                address.wrapping_add(second as u16),
                word.to_le_bytes()[second],
            )
        };
        let cycle = cpu
            .next_physical_cycle(&write.source.preparation.state)
            .map_err(|_| fail)?;
        if cycle.kind() != (CycleKind::MemoryWrite { address, value })
            || address < SOUND_BANK_WINDOW
            || (u32::from(write.source.bank) << SOUND_BANK_SHIFT)
                | u32::from(address & (SOUND_BANK_WINDOW - 1))
                != write.transfer.address()
            || value != write.transfer.value()
            || cpu.last_opcode_pc() != self.instruction.pc
            || cpu.last_opcode() != self.instruction.opcode
            || cpu.regs().pc != self.instruction.pc.wrapping_add(bytes.len() as u16)
        {
            return Err(fail);
        }
        Ok(())
    }
    pub(super) fn refresh_mapped_write(
        &self,
        cpu: &Cpu,
        memory: &SoundMemory,
        cartridge: &Cartridge,
        current: Option<SoundRomMap>,
    ) -> Result<(), SoundFault> {
        self.guard_mapped_write_shape()?;
        self.guard_mapped_write_cycle(cpu)?;
        let write = self.mapped_write.unwrap();
        let fail = SoundFault::ExpansionUnavailable;
        if current.and_then(|map| {
            map.write_target(cartridge, write.transfer.address(), write.transfer.value())
        }) != Some(write.transfer)
        {
            return Err(fail);
        }
        let replay = write.source;
        let mut source = memory.snapshot();
        source.bank = replay.bank;
        let mut verified = Self::prepare_with_policy(
            cpu,
            &source,
            cartridge,
            replay.preparation,
            PreparationPolicy {
                irq_asserted: replay.irq_asserted,
                legacy_relative: None,
                x32_map: self.mapped_rom,
            },
        )?;
        let waits = self
            .instruction
            .cycles
            .checked_sub(replay.cycles)
            .ok_or(fail)?;
        if verified
            .start
            .checked_add(u64::from(waits) * SOUND_CPU_DIVISOR)
            != Some(self.start)
        {
            return Err(fail);
        }
        verified.extend_bus_segment(u64::from(waits))?;
        if verified.cpu != self.cpu
            || verified.state != self.state
            || verified.instruction != self.instruction
            || verified.deadline != self.deadline
            || verified.memory.ram != self.memory.ram
            || verified.memory.bank != self.memory.bank
            || verified.memory.irq_asserted != self.memory.irq_asserted
            || verified.bank_access != self.bank_access
            || verified.observed_bank_access != self.observed_bank_access
            || verified.mapped_write != self.mapped_write
            || verified.mapped_rom != self.mapped_rom
        {
            return Err(fail);
        }
        Ok(())
    }
    pub(super) fn publish_mapped_write(
        &self,
        owner: Option<&mut InstructionModel>,
        cartridge: &Cartridge,
        map: &mut Option<SoundRomMap>,
    ) -> Result<(), SoundFault> {
        let Some(write) = self.mapped_write else {
            return Ok(());
        };
        let owner = owner.ok_or(SoundFault::ExpansionUnavailable)?;
        owner
            .publish_sound_write(cartridge, write.transfer)
            .map_err(|_| SoundFault::ExpansionUnavailable)?;
        *map = Some(
            owner
                .sound_rom_map(cartridge)
                .expect("COMM/command preserves SOUND map"),
        );
        Ok(())
    }
}

impl SoundSchedule {
    pub(crate) fn validate_mapped_write_owner(
        &self,
        owner: Option<&InstructionModel>,
        cartridge: &Cartridge,
    ) -> anyhow::Result<()> {
        if let Some(write) = self.pending.as_ref().and_then(|p| p.mapped_write) {
            owner
                .ok_or_else(|| anyhow::anyhow!("SOUND write owner missing"))?
                .preflight_sound_write(cartridge, write.transfer)
                .map_err(|e| anyhow::anyhow!("SOUND write owner: {e:?}"))?;
        }
        Ok(())
    }
}
