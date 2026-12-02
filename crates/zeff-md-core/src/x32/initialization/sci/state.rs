use super::*;
use zeff_emu_common::save_state::{StateReader, StateWriter};

impl Serial {
    fn write_state(&self, w: &mut StateWriter) {
        w.write_bytes(&[self.smr, self.brr, self.scr, self.tdr, self.ssr, self.rdr]);
        w.write_u8(self.observed);
        w.write_u8(self.receive);
        w.write_u8(self.bits);
        w.write_bool(self.tx.is_some());
        if let Some(tx) = &self.tx {
            w.write_u8(tx.data);
            w.write_u8(tx.edge);
            w.write_u32(tx.phase);
            w.write_bool(tx.next.is_some());
            if let Some(next) = tx.next {
                w.write_u8(next);
            }
        }
    }

    fn read_state(r: &mut StateReader<'_>) -> anyhow::Result<Self> {
        Ok(Self {
            smr: r.read_u8()?,
            brr: r.read_u8()?,
            scr: r.read_u8()?,
            tdr: r.read_u8()?,
            ssr: r.read_u8()?,
            rdr: r.read_u8()?,
            observed: r.read_u8()?,
            receive: r.read_u8()?,
            bits: r.read_u8()?,
            tx: if r.read_bool()? {
                Some(Transmit {
                    data: r.read_u8()?,
                    edge: r.read_u8()?,
                    phase: r.read_u32()?,
                    next: if r.read_bool()? {
                        Some(r.read_u8()?)
                    } else {
                        None
                    },
                })
            } else {
                None
            },
        })
    }

    fn validate(&self, clocks: u64) -> anyhow::Result<()> {
        self.enabled_profile(self.scr)
            .map_err(|e| anyhow::anyhow!("SCI profile: {e:?}"))?;
        anyhow::ensure!(
            self.ssr & 0x1a == 0 && self.observed & !(self.ssr & 0xf8) == 0,
            "SCI status/observation"
        );
        anyhow::ensure!(
            self.bits < 8 && self.receive >> self.bits == 0,
            "SCI receive shift"
        );
        anyhow::ensure!(
            self.scr == 0x12 || self.bits == 0 && self.receive == 0,
            "SCI receiver owner"
        );
        anyhow::ensure!(
            self.ssr & 0x20 == 0 || self.bits == 0 && self.receive == 0,
            "SCI stopped overrun receiver"
        );
        anyhow::ensure!(
            clocks >= u64::from(self.bits) * 16
                && (self.rdr == 0 && self.ssr & RDRF == 0 || clocks >= 128)
                && (self.ssr & 0x20 == 0 || clocks >= 256),
            "SCI receive clock witness"
        );
        if self.scr != 0x20 {
            anyhow::ensure!(
                self.tx.is_none() && self.ssr & (TDRE | TEND) == TDRE | TEND,
                "SCI disabled transmitter"
            );
        }
        if let Some(tx) = &self.tx {
            anyhow::ensure!(
                self.scr == 0x20 && tx.edge < 16 && tx.phase < self.half_period(),
                "SCI transmitter clock"
            );
            anyhow::ensure!(
                clocks >= u64::from(tx.edge) * u64::from(self.half_period()) + u64::from(tx.phase),
                "SCI transmit clock witness"
            );
            anyhow::ensure!(
                tx.next.is_none() || tx.edge == 15,
                "SCI queued shift register"
            );
            anyhow::ensure!(
                self.ssr & TEND == 0 || tx.edge == 15 && tx.next.is_none() && self.ssr & TDRE != 0,
                "SCI transmission end"
            );
        } else {
            anyhow::ensure!(
                self.ssr & (TDRE | TEND) == TDRE | TEND,
                "SCI idle transmitter"
            );
        }
        Ok(())
    }
}

impl Controller {
    pub(in crate::x32) fn validate_sci(&self) -> anyhow::Result<()> {
        for port in &self.sci {
            port.validate(self.clocks)?;
        }
        let master = &self.sci[0];
        anyhow::ensure!(
            master.rdr == 0
                && master.receive == 0
                && master.bits == 0
                && master.ssr & (RDRF | ERRORS) == 0,
            "SCI master receive owner"
        );
        anyhow::ensure!(
            self.sci[0].scr != 0x12 && self.sci[1].scr != 0x20,
            "SCI clock direction"
        );
        Ok(())
    }

    pub(in crate::x32) fn write_sci_state(&self, w: &mut StateWriter) {
        if self.sci.iter().all(|port| *port == Serial::default()) {
            return;
        }
        w.write_bytes(b"X32SCI01");
        for port in &self.sci {
            port.write_state(w);
        }
    }

    pub(in crate::x32) fn read_sci_state(&mut self, r: &mut StateReader<'_>) -> anyhow::Result<()> {
        let mut tag = [0; 8];
        r.read_exact(&mut tag)?;
        anyhow::ensure!(&tag == b"X32SCI01", "SCI state tag");
        self.sci = [Serial::read_state(r)?, Serial::read_state(r)?];
        anyhow::ensure!(
            self.sci.iter().any(|port| *port != Serial::default()),
            "redundant SCI state"
        );
        self.validate_sci()
    }
}
