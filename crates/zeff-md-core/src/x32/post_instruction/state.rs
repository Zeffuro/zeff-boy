use super::*;
use zeff_emu_common::save_state::{StateReader, StateWriter};
impl Clock {
    pub(in crate::x32) fn write_state(&self, w: &mut StateWriter) {
        w.write_bytes(b"X32PCLK1");
        for v in [self.now, self.origin, self.elapsed] {
            w.write_u64(v);
        }
        w.write_bool(self.released);
        w.write_u8(self.fraction);
        for v in self.debt {
            w.write_u8(v);
        }
        for values in [self.charged, self.polls, self.zero] {
            for v in values {
                w.write_u64(v);
            }
        }
        w.write_u64(self.abandoned);
        w.write_bool(self.fault.is_some());
        if let Some(f) = self.fault {
            w.write_u8(match f.processor {
                Some(Processor::Master) => 0,
                Some(Processor::Slave) => 1,
                None => 2,
            });
            w.write_u32(f.pc);
            w.write_u8(match f.kind {
                FaultKind::Cpu => 0,
                FaultKind::Interrupt => 1,
                FaultKind::Peripheral => 2,
            });
        }
    }
    pub(in crate::x32) fn read_state(&mut self, r: &mut StateReader<'_>) -> anyhow::Result<()> {
        let mut tag = [0; 8];
        r.read_exact(&mut tag)?;
        anyhow::ensure!(&tag == b"X32PCLK1", "missing post-instruction clock");
        self.now = r.read_u64()?;
        self.origin = r.read_u64()?;
        self.elapsed = r.read_u64()?;
        self.released = r.read_bool()?;
        self.fraction = r.read_u8()?;
        for v in &mut self.debt {
            *v = r.read_u8()?;
        }
        for values in [&mut self.charged, &mut self.polls, &mut self.zero] {
            for v in values {
                *v = r.read_u64()?;
            }
        }
        self.abandoned = r.read_u64()?;
        self.fault = if r.read_bool()? {
            let processor = match r.read_u8()? {
                0 => Some(Processor::Master),
                1 => Some(Processor::Slave),
                2 => None,
                _ => anyhow::bail!("clock fault role"),
            };
            let pc = r.read_u32()?;
            let kind = match r.read_u8()? {
                0 => FaultKind::Cpu,
                1 => FaultKind::Interrupt,
                2 => FaultKind::Peripheral,
                _ => anyhow::bail!("clock fault kind"),
            };
            Some(ClockFault {
                processor,
                pc,
                kind,
            })
        } else {
            None
        };
        Ok(())
    }
}
