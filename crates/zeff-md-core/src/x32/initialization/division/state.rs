use super::*;
use zeff_emu_common::save_state::{StateReader, StateWriter};

impl Division {
    fn write_state(&self, w: &mut StateWriter) {
        for value in [self.divisor, self.dividend, self.high, self.low] {
            w.write_u32(value);
        }
        w.write_u8(self.vector);
        w.write_bool(self.ovf);
        w.write_u8(self.known);
        w.write_u8(self.remaining);
        w.write_bool(self.wide);
        w.write_u8(self.previous_write);
        w.write_u8(self.current_write);
        w.write_bool(self.pending);
        w.write_u8(self.read_delay);
    }

    fn read_state(r: &mut StateReader<'_>) -> anyhow::Result<Self> {
        Ok(Self {
            divisor: r.read_u32()?,
            dividend: r.read_u32()?,
            high: r.read_u32()?,
            low: r.read_u32()?,
            vector: r.read_u8()?,
            ovf: r.read_bool()?,
            known: r.read_u8()?,
            remaining: r.read_u8()?,
            wide: r.read_bool()?,
            previous_write: r.read_u8()?,
            current_write: r.read_u8()?,
            pending: r.read_bool()?,
            read_delay: r.read_u8()?,
            shadow: [0; 2],
            shadow_known: false,
        })
    }

    pub(in crate::x32::initialization) fn validate(
        &self,
        pending: Option<Request>,
        clocks: u64,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.known & !(DIVISOR | DIVIDEND | VECTOR | HIGH | LOW) == 0
                && self.vector < 128
                && self.remaining <= 39
                && self.read_delay <= 1
                && self.previous_write <= START
                && self.current_write <= START,
            "DIVU fields"
        );
        for (mask, value) in [
            (DIVISOR, self.divisor),
            (DIVIDEND, self.dividend),
            (HIGH, self.high),
            (LOW, self.low),
            (VECTOR, u32::from(self.vector)),
        ] {
            anyhow::ensure!(self.known & mask != 0 || value == 0, "unknown DIVU value");
        }
        anyhow::ensure!(
            self.shadow_known || self.shadow == [0; 2],
            "unknown DIVU shadow"
        );
        if self.shadow_known {
            self.require(DIVISOR | HIGH)
                .map_err(|e| anyhow::anyhow!("DIVU shadow history: {e:?}"))?;
            anyhow::ensure!(
                clocks >= 39 && self.known & (DIVIDEND | LOW) != 0,
                "DIVU shadow completion history"
            );
        }
        anyhow::ensure!(self.remaining != 0 || !self.wide, "idle DIVU mode");
        anyhow::ensure!(
            self.remaining != 0 || self.known & (DIVIDEND | LOW) != (DIVIDEND | LOW),
            "idle DIVU input aliases"
        );
        if self.previous_write == START || self.current_write == START {
            self.require(DIVISOR | HIGH)
                .map_err(|e| anyhow::anyhow!("DIVU trigger witness: {e:?}"))?;
            anyhow::ensure!(self.known & (DIVIDEND | LOW) != 0, "DIVU result witness");
        }
        if self.remaining != 0 {
            self.require(DIVISOR | HIGH | LOW)
                .map_err(|e| anyhow::anyhow!("DIVU operands: {e:?}"))?;
            Self::divide(self.operand(), self.divisor)
                .map_err(|e| anyhow::anyhow!("DIVU arithmetic: {e:?}"))?;
            anyhow::ensure!(
                clocks >= u64::from(39 - self.remaining),
                "DIVU elapsed time"
            );
            if self.wide {
                anyhow::ensure!(self.known & DIVIDEND == 0, "cross-mode DIVU alias");
            } else {
                anyhow::ensure!(
                    self.known & DIVIDEND != 0
                        && self.low == self.dividend
                        && self.high == (self.dividend as i32 >> 31) as u32,
                    "DIVU sign extension"
                );
            }
        }
        anyhow::ensure!(
            self.pending == pending.is_some_and(|r| owns(r.address)),
            "DIVU transaction owner"
        );
        if self.pending {
            let request = pending.unwrap();
            self.preflight(request)
                .map_err(|e| anyhow::anyhow!("DIVU pending request: {e:?}"))?;
            anyhow::ensure!(self.current_write == 0, "DIVU pending instruction effects");
            anyhow::ensure!(
                self.read_delay == 0 || request.write.is_none() && self.previous_write != 0,
                "DIVU read interlock"
            );
        } else {
            anyhow::ensure!(self.read_delay == 0, "unowned DIVU interlock");
        }
        Ok(())
    }
}

impl Controller {
    pub(in crate::x32) fn validate_division_flights(
        &self,
        cpus: &[zeff_sh2::Cpu; 2],
    ) -> anyhow::Result<()> {
        for (unit, cpu) in self.division.iter().zip(cpus) {
            anyhow::ensure!(
                unit.current_write == 0 || cpu.instruction_pending() && cpu.halted(),
                "DIVU unretired write witness"
            );
        }
        Ok(())
    }

    pub(in crate::x32) fn write_division_state(&self, w: &mut StateWriter) {
        if self.division.iter().all(|v| *v == Division::default()) {
            return;
        }
        w.write_bytes(b"X32DIV01");
        for unit in &self.division {
            unit.write_state(w);
        }
        if self.division.iter().any(|unit| unit.shadow_known) {
            w.write_bytes(b"X32DSH01");
            for unit in &self.division {
                w.write_bool(unit.shadow_known);
                w.write_u32(unit.shadow[0]);
                w.write_u32(unit.shadow[1]);
            }
        }
    }

    pub(in crate::x32) fn read_division_state(
        &mut self,
        r: &mut StateReader<'_>,
    ) -> anyhow::Result<()> {
        let mut tag = [0; 8];
        r.read_exact(&mut tag)?;
        anyhow::ensure!(&tag == b"X32DIV01", "DIVU state tag");
        self.division = [Division::read_state(r)?, Division::read_state(r)?];
        if !r.is_exhausted() {
            r.read_exact(&mut tag)?;
            anyhow::ensure!(&tag == b"X32DSH01", "DIVU shadow state tag");
            for unit in &mut self.division {
                unit.shadow_known = r.read_bool()?;
                unit.shadow = [r.read_u32()?, r.read_u32()?];
            }
            anyhow::ensure!(
                self.division.iter().any(|unit| unit.shadow_known),
                "redundant DIVU shadow state"
            );
        }
        anyhow::ensure!(
            self.division.iter().any(|v| *v != Division::default()),
            "redundant DIVU state"
        );
        Ok(())
    }
}
