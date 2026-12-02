use super::*;
use zeff_emu_common::save_state::{StateReader, StateWriter};

const IDLE: &[u8; 8] = b"X32DMA01";
const EXTENDED: &[u8; 8] = b"X32DMA02";
pub(in crate::x32) const DMA_EXTENSION_BYTES: usize = 8;

impl Controller {
    pub(in crate::x32) fn validate_dmac(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.dmac
                .iter()
                .filter(|dmac| dmac.active_channel().is_some())
                .count()
                <= 1,
            "simultaneous DMA owners"
        );
        for (index, dmac) in self.dmac.iter().enumerate() {
            dmac.validate(self.dmac_sdram_ready(index))?;
        }
        Ok(())
    }
    pub(in crate::x32) fn has_dmac_state(tag: Option<&[u8]>) -> bool {
        tag == Some(IDLE) || tag == Some(EXTENDED)
    }

    pub(in crate::x32) fn write_dmac_state(&self, w: &mut StateWriter) {
        if self.dmac == [Dmac::default(), Dmac::default()] {
            return;
        }
        let extended = self.dmac.iter().any(Dmac::needs_extension);
        w.write_bytes(if extended { EXTENDED } else { IDLE });
        for dmac in &self.dmac {
            w.write_u8(dmac.operation);
            for channel in &dmac.channels {
                w.write_u16(channel.control);
                w.write_u8(channel.request);
                w.write_u8(
                    channel
                        .values
                        .iter()
                        .enumerate()
                        .fold(0, |m, (i, v)| m | (u8::from(v.is_some()) << i)),
                );
                for value in channel.values.iter().flatten() {
                    w.write_u32(*value);
                }
            }
            if extended {
                w.write_bool(dmac.cpu_turn);
                w.write_u8(dmac.accepted.map_or(0, |id| id as u8 + 1));
                for channel in &dmac.channels {
                    w.write_bool(channel.observed_end);
                }
            }
        }
    }
    pub(in crate::x32) fn read_dmac_state(
        &mut self,
        r: &mut StateReader<'_>,
    ) -> anyhow::Result<()> {
        let mut tag = [0; 8];
        r.read_exact(&mut tag)?;
        anyhow::ensure!(Self::has_dmac_state(Some(&tag)), "DMAC state tag");
        let extended = &tag == EXTENDED;
        for dmac in &mut self.dmac {
            dmac.operation = r.read_u8()?;
            for channel in &mut dmac.channels {
                channel.control = r.read_u16()?;
                channel.request = r.read_u8()?;
                let mask = r.read_u8()?;
                anyhow::ensure!(mask & !15 == 0, "DMAC known mask");
                for (i, value) in channel.values.iter_mut().enumerate() {
                    *value = if mask & (1 << i) != 0 {
                        Some(r.read_u32()?)
                    } else {
                        None
                    };
                }
            }
            if extended {
                dmac.cpu_turn = r.read_bool()?;
                dmac.accepted = match r.read_u8()? {
                    0 => None,
                    id @ 1..=2 => Some(usize::from(id - 1)),
                    _ => anyhow::bail!("DMAC interrupt channel"),
                };
                for channel in &mut dmac.channels {
                    channel.observed_end = r.read_bool()?;
                }
            }
        }
        self.validate_dmac()?;
        anyhow::ensure!(
            self.dmac != [Dmac::default(), Dmac::default()]
                && extended == self.dmac.iter().any(Dmac::needs_extension),
            "redundant DMAC state"
        );
        Ok(())
    }
}
