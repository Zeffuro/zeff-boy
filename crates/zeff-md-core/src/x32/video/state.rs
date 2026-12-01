use super::*;
use zeff_emu_common::save_state::{StateReader, StateWriter};

impl Video {
    pub(in crate::x32) fn write_state(&self, w: &mut StateWriter) {
        w.write_u8(self.policy().tag());
        w.write_u8(self.config.unused_main_upper);
        w.write_u8(self.config.unused_bitmap_upper);
        w.write_u8(self.config.unused_frame_lower);
        w.write_bool(self.pal);
        w.write_bool(self.fm);
        w.write_u16(self.bitmap);
        w.write_u16(self.shift);
        w.write_u8(self.length);
        w.write_u16(self.start);
        w.write_u16(self.data);
        w.write_u8(self.fs);
        w.write_u64(self.elapsed());
        for pending in self.pending {
            w.write_bool(pending);
        }
        w.write_bool(self.fill.is_some());
        if let Some(fill) = &self.fill {
            w.write_u8(fill.bank);
            w.write_u16(fill.start);
            w.write_u16(fill.data);
            w.write_u16(fill.count);
            w.write_u64(fill.origin);
            w.write_u16(fill.remaining);
        }
        for bank in &self.banks {
            for value in bank.iter() {
                w.write_u16(*value);
            }
        }
        for value in self.palette {
            w.write_u16(value);
        }
    }

    pub(in crate::x32) fn read_state(
        r: &mut StateReader<'_>,
        expected: BlankVideoConfig,
        pal: bool,
    ) -> anyhow::Result<Self> {
        Self::read_state_with_active(r, expected, pal, None)
    }

    pub(in crate::x32) fn read_state_with_active(
        r: &mut StateReader<'_>,
        expected: BlankVideoConfig,
        pal: bool,
        active: Option<active::Config>,
    ) -> anyhow::Result<Self> {
        expected.validate()?;
        anyhow::ensure!(
            r.read_u8()? == expected.policy.tag()
                && r.read_u8()? == expected.unused_main_upper
                && r.read_u8()? == expected.unused_bitmap_upper
                && r.read_u8()? == expected.unused_frame_lower
                && r.read_bool()? == pal,
            "blank video profile mismatch"
        );
        let mut result = Self::new(expected, pal)?;
        if let Some(config) = active {
            result.enable_active(config)?;
        }
        result.fm = r.read_bool()?;
        result.bitmap = r.read_u16()?;
        result.shift = r.read_u16()?;
        result.length = r.read_u8()?;
        result.start = r.read_u16()?;
        result.data = r.read_u16()?;
        result.fs = r.read_u8()?;
        result.elapsed = r.read_u64()?;
        for pending in &mut result.pending {
            *pending = r.read_bool()?;
        }
        result.fill = if r.read_bool()? {
            Some(Fill {
                bank: r.read_u8()?,
                start: r.read_u16()?,
                data: r.read_u16()?,
                count: r.read_u16()?,
                origin: r.read_u64()?,
                remaining: r.read_u16()?,
            })
        } else {
            None
        };
        for bank in &mut result.banks {
            for value in Arc::get_mut(bank).unwrap() {
                *value = r.read_u16()?;
            }
        }
        for value in &mut result.palette {
            *value = r.read_u16()?;
        }
        result.validate()?;
        Ok(result)
    }

    pub(in crate::x32) fn validate(&self) -> anyhow::Result<()> {
        self.config.validate()?;
        anyhow::ensure!(
            self.bitmap & !(if self.active.is_some() { 0xc3 } else { 0xc0 }) == 0
                && (self.pal || self.bitmap & 0x40 == 0)
                && self.shift <= 1
                && self.fs <= 1
                && self.banks.iter().all(|bank| bank.len() == 0x10000),
            "invalid blank video registers or geometry"
        );
        if let Some(active) = &self.active {
            active.validate(self.pal)?;
        }
        if let Some(fill) = &self.fill {
            let duration = 7 + 3 * u64::from(fill.count);
            anyhow::ensure!(
                (1..=256).contains(&fill.count)
                    && fill.count == u16::from(self.length) + 1
                    && fill.start == self.start
                    && fill.data == self.data
                    && fill.bank == 1 - self.fs
                    && fill.origin <= self.elapsed
                    && self.elapsed - fill.origin < duration
                    && u64::from(fill.remaining) == duration - (self.elapsed - fill.origin)
                    && fill.origin.checked_add(duration).is_some(),
                "invalid blank video fill ownership or progress"
            );
        }
        Ok(())
    }

    pub(in crate::x32) fn validate_elapsed(&self, elapsed: u64) -> anyhow::Result<()> {
        self.validate()?;
        anyhow::ensure!(
            self.elapsed >= elapsed,
            "blank video clock precedes CPU epoch"
        );
        Ok(())
    }
}
