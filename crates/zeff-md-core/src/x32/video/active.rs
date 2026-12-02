use super::*;
use std::sync::Arc;

pub(in crate::x32) mod io;
pub(in crate::x32) mod pixels;
mod state;
mod timing;
mod transfer;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    pub unused_bitmap_lower: u8,
    pub unused_frame_upper: u8,
    pub undefined_irq_clear_word: u16,
}

impl Config {
    pub(in crate::x32) fn validate(self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.unused_bitmap_lower & !0x3c == 0 && self.unused_frame_upper & !0x1f == 0,
            "active video undefined inputs"
        );
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum PresentationError {
    MissingLatch = 1,
    Geometry = 2,
    Pixels = 3,
    FrameOverflow = 4,
    Skipped = 5,
    BaseVideo = 6,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Latch {
    field: u64,
    bitmap: u16,
    shift: bool,
    bank: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::x32) struct Active {
    pub config: Config,
    partial: [Option<transfer::Partial>; 2],
    now: u64,
    priority: bool,
    effective_bitmap: u16,
    requested_bank: u8,
    history: u8,
    latches: Vec<Option<Latch>>,
    field: Option<u64>,
    rows: Vec<bool>,
    rgba: Arc<[u8]>,
    height: u16,
    available: bool,
    ready: bool,
    count: u64,
    error: Option<PresentationError>,
}

impl Active {
    pub fn new(config: Config) -> anyhow::Result<Self> {
        config.validate()?;
        Ok(Self {
            config,
            partial: [None; 2],
            now: 0,
            priority: false,
            effective_bitmap: 0,
            requested_bank: 0,
            history: 0,
            latches: vec![None; 240],
            field: None,
            rows: vec![false; 240],
            rgba: vec![0; 320 * 240 * 4].into(),
            height: 224,
            available: false,
            ready: false,
            count: 0,
            error: None,
        })
    }
    fn phase(&self, pal: bool) -> timing::Phase {
        timing::sample(self.now, pal, timing::height(self.effective_bitmap))
    }
    fn begin_field(&mut self, field: u64, height: u16, row: u16) {
        if self.field != Some(field) {
            self.field = Some(field);
            self.rows.fill(false);
            self.available = false;
            self.ready = false;
            self.height = height;
            self.error = if row == 0 {
                None
            } else {
                Some(PresentationError::Skipped)
            };
        }
    }
    fn invalidate(&mut self, error: PresentationError) {
        self.available = false;
        self.ready = false;
        self.error = Some(error);
    }
}

impl Video {
    pub(in crate::x32) fn clear_read_value(&self, request: Request) -> Option<u32> {
        if request.kind == AccessKind::Data
            && request.width == Width::Word
            && request.write.is_none()
            && matches!(
                request.address,
                0x20004014 | 0x20004016 | 0x20004018 | 0x2000401a | 0x2000401c
            )
        {
            self.active
                .as_ref()
                .map(|a| u32::from(a.config.undefined_irq_clear_word))
        } else {
            None
        }
    }
    pub(in crate::x32) fn active_config(&self) -> Option<Config> {
        self.active.as_ref().map(|a| a.config)
    }
    pub(in crate::x32) fn enable_active(&mut self, config: Config) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.active.is_none()
                && self.elapsed == 0
                && self.pending == [false; 2]
                && !self.busy(),
            "active video epoch"
        );
        self.active = Some(Box::new(Active::new(config)?));
        Ok(())
    }
    pub(in crate::x32) fn master_clock(&self) -> Option<u64> {
        self.active.as_ref().map(|a| a.now)
    }
    pub(in crate::x32) fn active_history(&self) -> Option<u8> {
        self.active.as_ref().map(|a| a.history)
    }
    pub(in crate::x32) fn reset_active_irq_epoch(&mut self) {
        if let Some(a) = &mut self.active {
            a.history = 0;
        }
    }
    pub(in crate::x32) fn preflight_master(&self, to: u64) -> Result<(), BusError> {
        if self.active.as_ref().is_some_and(|a| {
            to < a.now
                || a.effective_bitmap & !0xc3 != 0
                || !self.pal && a.effective_bitmap & 0x40 != 0
        }) {
            return Err(BusError::VideoUnavailable);
        }
        Ok(())
    }
    pub(in crate::x32) fn advance_master(&mut self, to: u64, released: bool) -> u8 {
        let Some(a) = &self.active else {
            return 0;
        };
        if a.effective_bitmap & 0x43 == self.bitmap & 0x43 {
            return self.advance_master_segment(to, released);
        }
        let first = (a.now / timing::LINE * timing::LINE)
            .checked_add(timing::LATCH)
            .and_then(|at| {
                if at > a.now {
                    Some(at)
                } else {
                    at.checked_add(timing::LINE)
                }
            });
        let mut occurred = 0;
        if let Some(first) = first
            && first <= to
        {
            occurred |= self.advance_master_segment(first, released);
            self.active.as_mut().unwrap().effective_bitmap = self.bitmap;
            if self.bitmap & 3 == 0 {
                self.fs = self.active.as_ref().unwrap().requested_bank;
            }
        }
        occurred | self.advance_master_segment(to, released)
    }
    fn advance_master_segment(&mut self, to: u64, released: bool) -> u8 {
        let a = self.active.as_mut().unwrap();
        let from = a.now;
        let height = timing::height(a.effective_bitmap);
        let events = timing::events(from, to, self.pal, height).expect("preflight video interval");
        let old_bank = self.fs;
        let old_priority = a.priority;
        let vertical_at = if events.vertical != 0 {
            let period = u64::from(timing::lines(self.pal)) * timing::LINE;
            let edge = u64::from(height) * timing::LINE + timing::VEDGE;
            let candidate = from / period * period + edge;
            Some(if candidate > from {
                candidate
            } else {
                candidate + period
            })
        } else {
            None
        };
        if vertical_at.is_some() {
            self.fs = a.requested_bank;
            a.priority = self.bitmap & 0x80 != 0;
        }
        let next_latch = (from / timing::LINE * timing::LINE)
            .checked_add(timing::LATCH)
            .and_then(|at| {
                if at > from {
                    Some(at)
                } else {
                    at.checked_add(timing::LINE)
                }
            });
        if next_latch.is_some_and(|at| at <= to) {
            for row in 0..240 {
                if let Some((field, at)) = timing::latest_latch(to, row, self.pal)
                    && at > from
                {
                    let after = vertical_at.is_some_and(|edge| at >= edge);
                    a.latches[usize::from(row)] = Some(Latch {
                        field,
                        bitmap: (self.bitmap & !0x80)
                            | (u16::from(if after { a.priority } else { old_priority }) << 7),
                        shift: self.shift != 0,
                        bank: if after { self.fs } else { old_bank },
                    });
                }
            }
        }
        let period = u64::from(timing::lines(self.pal)) * timing::LINE;
        if to / period > from / period + 1 {
            a.invalidate(PresentationError::Skipped);
        }
        a.now = to;
        let occurred = if released {
            (u8::from(events.horizontal != 0) * 4) | (u8::from(events.vertical != 0) * 8)
        } else {
            0
        };
        a.history |= occurred;
        occurred
    }
    pub(in crate::x32) fn palette_ready_at(&self, now: u64) -> bool {
        self.active.as_ref().is_none_or(|a| {
            let next = (a.now / timing::LINE * timing::LINE)
                .checked_add(timing::LATCH)
                .and_then(|at| {
                    if at > a.now {
                        Some(at)
                    } else {
                        at.checked_add(timing::LINE)
                    }
                });
            let bitmap = if next.is_some_and(|at| at <= now) {
                self.bitmap
            } else {
                a.effective_bitmap
            };
            if bitmap & 3 == 0 || bitmap & 3 == 2 {
                return true;
            }
            let phase = timing::sample(now, self.pal, timing::height(bitmap));
            phase.vblank || phase.pen_blank
        })
    }

    pub(in crate::x32) fn is_palette(&self, side: Side, request: Request) -> bool {
        let base = if side == Side::Main {
            0xa15200
        } else {
            0x20004200
        };
        (base..base + 512).contains(&request.address)
    }
    pub(in crate::x32) fn composite_row(
        &mut self,
        row: u16,
        field: u64,
        md_height: usize,
        md_display_enabled: bool,
        (md, opaque): (&[u16], &[bool; 320]),
    ) {
        let Some(a) = &mut self.active else {
            return;
        };
        let Some(latch) = a.latches.get(usize::from(row)).copied().flatten() else {
            a.begin_field(field, timing::height(a.effective_bitmap), row);
            a.invalidate(PresentationError::MissingLatch);
            return;
        };
        let height = timing::height(latch.bitmap);
        a.begin_field(field, height, row);
        let mode = (latch.bitmap & 3) as u8;
        let backdrop;
        let md = if mode == 0 && !md_display_enabled && md.len() == 256 {
            // In blank mode the 32X passes the disabled MD display's backdrop through.
            backdrop = [md[0]; 320];
            &backdrop
        } else {
            md
        };
        if latch.field != field
            || usize::from(row) >= md_height
            || md_height != usize::from(height)
            || md.len() != 320
            || a.height != height
        {
            a.invalidate(PresentationError::Geometry);
            return;
        }
        let Ok(pixels) = pixels::decode(
            &self.banks[usize::from(latch.bank)],
            &self.palette,
            row,
            mode,
            latch.shift,
        ) else {
            a.invalidate(PresentationError::Pixels);
            return;
        };
        let start = usize::from(row) * 320 * 4;
        let rgba = Arc::make_mut(&mut a.rgba);
        for x in 0..320 {
            rgba[start + x * 4..start + x * 4 + 4].copy_from_slice(&pixels::rgba(
                md[x],
                opaque[x],
                pixels[x],
                mode,
                latch.bitmap & 0x80 != 0,
            ));
        }
        a.rows[usize::from(row)] = true;
        if a.error.is_none() && !a.available && a.rows[..usize::from(height)].iter().all(|row| *row)
        {
            if let Some(count) = a.count.checked_add(1) {
                a.count = count;
                a.available = true;
                a.ready = true;
            } else {
                a.invalidate(PresentationError::FrameOverflow);
            }
        }
    }
    pub(in crate::x32) fn invalidate_active_frame(&mut self) {
        if let Some(a) = &mut self.active {
            let height = timing::height(a.effective_bitmap);
            let field = timing::sample(a.now, self.pal, height).field;
            a.begin_field(field, height, 0);
            a.invalidate(PresentationError::BaseVideo);
        }
    }
    pub(in crate::x32) fn active_error(&self) -> Option<PresentationError> {
        self.active.as_ref().and_then(|a| a.error)
    }
    pub(in crate::x32) fn active_frame(&self) -> Option<(&[u8], usize, bool, bool, u64)> {
        self.active.as_ref().map(|a| {
            (
                &a.rgba[..usize::from(a.height) * 320 * 4],
                usize::from(a.height),
                a.available,
                a.ready,
                a.count,
            )
        })
    }
    pub(in crate::x32) fn clear_active_ready(&mut self) {
        if let Some(a) = &mut self.active {
            a.ready = false;
        }
    }
}

#[cfg(test)]
mod timing_tests;

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(in crate::x32) use tests::contract;

#[cfg(test)]
mod palette_tests;
#[cfg(test)]
pub(in crate::x32) use palette_tests::contract as palette_contract;
