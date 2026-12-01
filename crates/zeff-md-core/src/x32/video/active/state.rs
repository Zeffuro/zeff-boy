use super::*;
use zeff_emu_common::save_state::{StateReader, StateWriter};

impl Active {
    pub(in crate::x32) fn write_state(&self, w: &mut StateWriter) {
        w.write_bytes(b"X32ACT01");
        w.write_u8(self.config.unused_bitmap_lower);
        w.write_u8(self.config.unused_frame_upper);
        w.write_u16(self.config.undefined_irq_clear_word);
        w.write_u64(self.now);
        w.write_bool(self.priority);
        w.write_u16(self.effective_bitmap);
        w.write_u8(self.requested_bank);
        w.write_u8(self.history);
        for partial in self.partial {
            w.write_bool(partial.is_some());
            if let Some(p) = partial {
                w.write_u32(p.request.address);
                w.write_bool(p.request.write.is_some());
                if let Some(v) = p.request.write {
                    w.write_u32(v);
                }
                w.write_u8(p.bank);
                w.write_u16(p.high);
            }
        }
        for latch in &self.latches {
            w.write_bool(latch.is_some());
            if let Some(latch) = latch {
                w.write_u64(latch.field);
                w.write_u16(latch.bitmap);
                w.write_bool(latch.shift);
                w.write_u8(latch.bank);
            }
        }
        w.write_bool(self.field.is_some());
        if let Some(field) = self.field {
            w.write_u64(field);
        }
        for row in &self.rows {
            w.write_bool(*row);
        }
        w.write_bytes(&self.rgba);
        w.write_u16(self.height);
        w.write_bool(self.available);
        w.write_bool(self.ready);
        w.write_u64(self.count);
        w.write_u8(self.error.map_or(0, |e| e as u8));
    }
    pub(in crate::x32) fn read_state(
        r: &mut StateReader<'_>,
        expected: Config,
        pal: bool,
    ) -> anyhow::Result<Self> {
        let mut tag = [0; 8];
        r.read_exact(&mut tag)?;
        anyhow::ensure!(
            &tag == b"X32ACT01"
                && r.read_u8()? == expected.unused_bitmap_lower
                && r.read_u8()? == expected.unused_frame_upper
                && r.read_u16()? == expected.undefined_irq_clear_word,
            "active video profile mismatch"
        );
        let mut a = Self::new(expected)?;
        a.now = r.read_u64()?;
        a.priority = r.read_bool()?;
        a.effective_bitmap = r.read_u16()?;
        a.requested_bank = r.read_u8()?;
        a.history = r.read_u8()?;
        for partial in &mut a.partial {
            *partial = if r.read_bool()? {
                Some(transfer::Partial {
                    request: Request {
                        address: r.read_u32()?,
                        width: Width::Long,
                        kind: AccessKind::Data,
                        write: if r.read_bool()? {
                            Some(r.read_u32()?)
                        } else {
                            None
                        },
                    },
                    bank: r.read_u8()?,
                    high: r.read_u16()?,
                })
            } else {
                None
            };
        }
        for latch in &mut a.latches {
            *latch = if r.read_bool()? {
                Some(Latch {
                    field: r.read_u64()?,
                    bitmap: r.read_u16()?,
                    shift: r.read_bool()?,
                    bank: r.read_u8()?,
                })
            } else {
                None
            };
        }
        a.field = if r.read_bool()? {
            Some(r.read_u64()?)
        } else {
            None
        };
        for row in &mut a.rows {
            *row = r.read_bool()?;
        }
        r.read_exact(Arc::make_mut(&mut a.rgba))?;
        a.height = r.read_u16()?;
        a.available = r.read_bool()?;
        a.ready = r.read_bool()?;
        a.count = r.read_u64()?;
        a.error = match r.read_u8()? {
            0 => None,
            1 => Some(PresentationError::MissingLatch),
            2 => Some(PresentationError::Geometry),
            3 => Some(PresentationError::Pixels),
            4 => Some(PresentationError::FrameOverflow),
            5 => Some(PresentationError::Skipped),
            6 => Some(PresentationError::BaseVideo),
            _ => anyhow::bail!("active video presentation error"),
        };
        a.validate(pal)?;
        Ok(a)
    }
    pub(in crate::x32) fn validate(&self, pal: bool) -> anyhow::Result<()> {
        self.config.validate()?;
        let valid_bitmap = |b: u16| b & !0xc3 == 0 && (pal || b & 0x40 == 0);
        anyhow::ensure!(
            valid_bitmap(self.effective_bitmap)
                && self.requested_bank <= 1
                && self.history & !12 == 0
                && (self.height == 224 || pal && self.height == 240),
            "active video registers"
        );
        anyhow::ensure!(
            (self.history & 4 == 0 || self.now >= timing::LINE)
                && (self.history & 8 == 0 || self.now >= 224 * timing::LINE + timing::VEDGE),
            "active video source precedes epoch"
        );
        let current_field = timing::sample(self.now, pal, 224).field;
        for (row, latch) in self.latches.iter().enumerate() {
            let expected = timing::latest_latch(self.now, row as u16, pal);
            anyhow::ensure!(
                latch.is_some() == expected.is_some(),
                "missing active line latch"
            );
            if let Some(latch) = latch {
                anyhow::ensure!(
                    Some(latch.field) == expected.map(|(field, _)| field)
                        && valid_bitmap(latch.bitmap)
                        && !(latch.shift && latch.bitmap & 3 >= 2)
                        && latch.bank <= 1,
                    "active video line latch"
                );
            }
        }
        anyhow::ensure!(
            self.field.is_none_or(|f| f <= current_field)
                && (!self.available
                    || self.error.is_none()
                        && self.field.is_some()
                        && self.rows[..usize::from(self.height)].iter().all(|r| *r))
                && (!self.ready || self.available)
                && (self.field.is_some() || !self.rows.iter().any(|r| *r)),
            "active video presentation ownership"
        );
        anyhow::ensure!(
            (self.now >= timing::LATCH || self.effective_bitmap == 0)
                && self.count <= current_field + 1
                && (!self.available || self.count > 0),
            "active video presentation epoch"
        );
        for (row, valid) in self.rows.iter().enumerate() {
            if *valid {
                let at = self
                    .field
                    .and_then(|field| {
                        field.checked_mul(u64::from(timing::lines(pal)) * timing::LINE)
                    })
                    .and_then(|at| at.checked_add(row as u64 * timing::LINE + timing::LATCH));
                anyhow::ensure!(
                    at.is_some_and(|at| at <= self.now),
                    "active video row precedes latch"
                );
                anyhow::ensure!(
                    row < usize::from(self.height)
                        && self.rgba[row * 1280..(row + 1) * 1280]
                            .as_chunks::<4>()
                            .0
                            .iter()
                            .all(|p| p[3] == 255),
                    "active video row data"
                );
            }
        }
        Ok(())
    }
}
