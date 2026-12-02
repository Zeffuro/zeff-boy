use super::*;
use zeff_emu_common::save_state::{StateReader, StateWriter};

#[cfg(test)]
mod barb_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
pub(super) use barb_tests::contract as barb_contract;
#[cfg(test)]
pub(super) use tests::contract;

#[cfg(test)]
const BASES: [u32; 2] = [0xffffff40, 0xffffff44];

impl Controller {
    pub(super) fn disabled_ubc_access(
        &mut self,
        processor: usize,
        request: Request,
    ) -> Option<u32> {
        if request.kind != AccessKind::Data || !(0xffffff40..=0xffffff78).contains(&request.address)
        {
            return None;
        }
        let shift = match (request.address & 3, request.width) {
            (0, Width::Long) => None,
            (0, Width::Word) => Some(16),
            (2, Width::Word) => Some(0),
            _ => return None,
        };
        let value = match request.address & !3 {
            0xffffff40 => &mut self.ubc[processor][0],
            0xffffff44 => &mut self.ubc[processor][1],
            0xffffff60 => &mut self.barb[processor],
            0xffffff64 | 0xffffff70 | 0xffffff74 => {
                return matches!(request.write, None | Some(0)).then_some(0);
            }
            0xffffff48 | 0xffffff68 | 0xffffff78 if request.address & 3 == 0 => {
                return matches!(request.write, None | Some(0)).then_some(0);
            }
            _ => return None,
        };
        if let Some(write) = request.write {
            if let Some(shift) = shift {
                *value = (*value & !(0xffff << shift)) | ((write & 0xffff) << shift);
            } else {
                *value = write;
            }
            Some(0)
        } else {
            Some(shift.map_or(*value, |shift| (*value >> shift) & 0xffff))
        }
    }

    pub(in crate::x32) fn write_barb_state(&self, w: &mut StateWriter) {
        if self.barb != [0; 2] {
            w.write_bytes(b"X32UBB01");
            for value in self.barb {
                w.write_u32(value);
            }
        }
    }

    pub(in crate::x32) fn read_barb_state(
        &mut self,
        r: &mut StateReader<'_>,
    ) -> anyhow::Result<()> {
        let mut tag = [0; 8];
        r.read_exact(&mut tag)?;
        anyhow::ensure!(&tag == b"X32UBB01", "BARB data state tag");
        for value in &mut self.barb {
            *value = r.read_u32()?;
        }
        anyhow::ensure!(self.barb != [0; 2], "redundant BARB data state");
        Ok(())
    }

    pub(in crate::x32) fn write_ubc_state(&self, w: &mut StateWriter) {
        if self.ubc != [[0; 2]; 2] {
            w.write_bytes(b"X32UBC01");
            for registers in self.ubc {
                for value in registers {
                    w.write_u32(value);
                }
            }
        }
    }

    pub(in crate::x32) fn read_ubc_state(&mut self, r: &mut StateReader<'_>) -> anyhow::Result<()> {
        let mut tag = [0; 8];
        r.read_exact(&mut tag)?;
        anyhow::ensure!(&tag == b"X32UBC01", "UBC data state tag");
        for registers in &mut self.ubc {
            for value in registers {
                *value = r.read_u32()?;
            }
        }
        anyhow::ensure!(self.ubc != [[0; 2]; 2], "redundant UBC data state");
        Ok(())
    }
}
