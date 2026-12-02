use super::*;
use zeff_emu_common::save_state::{StateReader, StateWriter};

impl SoundSchedule {
    pub(super) fn write_mapped_tail(
        &self,
        cpu: &Cpu,
        writer: &mut StateWriter,
    ) -> anyhow::Result<()> {
        if !self.x32_mapped_rom {
            return Ok(());
        }
        writer.write_bytes(b"X32SND01");
        let map = self.pending.as_ref().and_then(|pending| pending.mapped_rom);
        writer.write_bool(map.is_some());
        if let Some(map) = map {
            map.write_state(writer);
            map.write_readback(writer);
            if let Some(write) = self.pending.as_ref().and_then(|p| p.mapped_write) {
                writer.write_bytes(b"X32SWR01");
                write.transfer.write_state(writer);
                write.source.write_state(cpu, writer)?;
            }
        }
        Ok(())
    }
    pub(super) fn read_mapped_tail(
        enabled: bool,
        cpu: &Cpu,
        pending: &mut Option<PendingSound>,
        reader: &mut StateReader<'_>,
    ) -> anyhow::Result<()> {
        if !enabled {
            return Ok(());
        }
        let mut tag = [0; 8];
        reader.read_exact(&mut tag)?;
        anyhow::ensure!(&tag == b"X32SND01", "mapped SOUND state profile");
        if reader.read_bool()? {
            let target = pending
                .as_mut()
                .ok_or_else(|| anyhow::anyhow!("unowned SOUND map witness"))?;
            let mut map = SoundRomMap::read_state(reader)?;
            if target
                .bank_access
                .is_some_and(|a| a.direction == Direction::Write)
            {
                let mut tag = [0; 8];
                reader.read_exact(&mut tag)?;
                anyhow::ensure!(&tag == b"X32SWR01", "SOUND write witness missing");
                target.mapped_write = Some(WriteReplay {
                    transfer: crate::x32::SoundWrite::read_state(reader)?,
                    source: ReadReplay::read_state(cpu, reader)?,
                });
            } else if target
                .bank_access
                .is_some_and(|access| SoundRomMap::readback_address(access.address))
            {
                map.read_readback(reader)?;
            }
            target.mapped_rom = Some(map);
        }
        Ok(())
    }
    pub(super) fn validate_mapped_shape(&self) -> Result<(), SoundFault> {
        if self.x32_mapped_rom && !self.x32_local_only {
            return Err(SoundFault::ExpansionUnavailable);
        }
        if let Some(pending) = &self.pending {
            if pending.mapped_rom.is_some() {
                if !self.x32_mapped_rom {
                    return Err(SoundFault::ExpansionUnavailable);
                }
                pending.guard_mapped_shape()?;
            } else if self.x32_local_only {
                pending.guard_x32_local()?;
            }
        }
        Ok(())
    }
}
