use super::*;

#[derive(Clone, Copy)]
enum Target {
    Bitmap,
    Shift,
    Length,
    Start,
    Data,
    Frame,
    Palette(usize),
    Framebuffer(usize, bool),
}

impl Video {
    pub(in crate::x32) fn owns_address(&self, side: Side, address: u32) -> bool {
        crate::x32::video_owner::video_address(side, address)
            || self.active.is_some()
                && side == Side::Sh2
                && (0x04000000..0x04040000).contains(&address)
    }
    pub(in crate::x32) fn active_fill_waits(&self, side: Side, request: Request) -> bool {
        self.authorized(side)
            && matches!(Self::active_target(side, request), Ok(Target::Data))
            && self
                .active
                .as_ref()
                .is_some_and(|active| active.partial.iter().any(Option::is_some))
    }
    fn active_target(side: Side, request: Request) -> Result<Target, BusError> {
        let (reg, palette, normal) = if side == Side::Main {
            (0xa15180, 0xa15200, 0x840000)
        } else {
            (
                0x20004100,
                0x20004200,
                if request.address < 0x20000000 {
                    0x04000000
                } else {
                    0x24000000
                },
            )
        };
        let address = request.address;
        if request.kind != AccessKind::Data
            || request.width == Width::Word && address & 1 != 0
            || request.width == Width::Long && address & 3 != 0
        {
            return Err(BusError::VideoUnavailable);
        }
        if (reg..reg + 12).contains(&address) && request.width != Width::Long {
            return match address - reg {
                0 | 1 => Ok(Target::Bitmap),
                2 | 3 => Ok(Target::Shift),
                4 | 5 => Ok(Target::Length),
                6 if request.width == Width::Word => Ok(Target::Start),
                8 if request.width == Width::Word && request.write.is_some() => Ok(Target::Data),
                10 | 11 => Ok(Target::Frame),
                _ => Err(BusError::VideoUnavailable),
            };
        }
        if (palette..palette + 512).contains(&address)
            && (request.width == Width::Word || side == Side::Sh2 && request.width == Width::Long)
        {
            return Ok(Target::Palette(((address - palette) / 2) as usize));
        }
        if (normal..normal + 0x40000).contains(&address) {
            let offset = address - normal;
            let overwrite = offset >= 0x20000;
            if overwrite && request.write.is_none() {
                return Err(BusError::VideoUnavailable);
            }
            return Ok(Target::Framebuffer(
                ((offset & 0x1ffff) / 2) as usize,
                overwrite,
            ));
        }
        Err(BusError::VideoUnavailable)
    }
    fn active_word(&self, target: Target) -> Result<u16, BusError> {
        let a = self.active.as_ref().unwrap();
        let phase = a.phase(self.pal);
        Ok(match target {
            Target::Bitmap => {
                u16::from(self.config.unused_bitmap_upper | if self.pal { 0 } else { 0x80 }) << 8
                    | self.bitmap
                    | u16::from(a.config.unused_bitmap_lower)
            }
            // The functional profile reads the unspecified bits as zero.
            Target::Shift => self.shift & 1,
            Target::Length => u16::from(self.length),
            Target::Start => self.start,
            Target::Frame => {
                u16::from(a.config.unused_frame_upper) << 8
                    | (u16::from(phase.vblank) << 15)
                    | (u16::from(phase.hblank) << 14)
                    | (u16::from(self.palette_ready_at(a.now)) << 13)
                    | u16::from(self.config.unused_frame_lower)
                    | (u16::from(self.busy() || phase.refresh) << 1)
                    | u16::from(self.fs)
            }
            Target::Palette(index) => self.palette[index],
            Target::Framebuffer(index, false) => self.banks[usize::from(1 - self.fs)][index],
            _ => return Err(BusError::VideoUnavailable),
        })
    }
    pub(in crate::x32) fn active_preflight(
        &self,
        side: Side,
        request: Request,
    ) -> Result<(), BusError> {
        let target = Self::active_target(side, request)?;
        if side == Side::Main && request.width == Width::Long {
            return Err(BusError::VideoUnavailable);
        }
        if request.write.is_none()
            && matches!(target, Target::Length)
            && (request.width != Width::Byte || request.address & 1 == 0)
        {
            return Err(BusError::VideoUnavailable);
        }
        let maximum = match request.width {
            Width::Byte => 255,
            Width::Word => 65535,
            Width::Long => u32::MAX,
        };
        if request.write.is_some_and(|v| v > maximum) {
            return Err(BusError::VideoUnavailable);
        }
        if !self.authorized(side) {
            return if request.write.is_some() {
                Ok(())
            } else {
                Err(BusError::VideoUnavailable)
            };
        }
        if self.busy()
            && !matches!(target, Target::Bitmap | Target::Palette(_))
            && (request.write.is_some() || !matches!(target, Target::Bitmap | Target::Frame))
        {
            return Err(BusError::VideoBusy);
        }
        if let Some(value) = request.write {
            let word = if request.width == Width::Byte {
                if request.address & 1 == 0 {
                    value << 8
                } else {
                    value
                }
            } else {
                value
            };
            let valid = match target {
                Target::Bitmap => {
                    let candidate = self.merge_register(self.bitmap, request, word as u16) & 0xc3;
                    word & !0x80c3 == 0
                        && (self.pal || candidate & 0x40 == 0)
                        && !(self.shift != 0 && candidate & 3 >= 2)
                }
                Target::Shift => word <= 1 && !(word != 0 && self.bitmap & 3 >= 2),
                Target::Length => word <= 255,
                Target::Frame => {
                    word & !0xffff == 0 && (!self.busy() || word & 1 == u32::from(self.fs))
                }
                Target::Data => {
                    let active = self.active.as_ref().unwrap();
                    active
                        .partial
                        .iter()
                        .flatten()
                        .all(|transfer| self.is_palette(Side::Sh2, transfer.request))
                        && self
                            .elapsed
                            .checked_add(7 + 3 * (u64::from(self.length) + 1))
                            .is_some()
                        && active.requested_bank == self.fs
                }
                _ => true,
            };
            if !valid {
                return Err(BusError::VideoUnavailable);
            }
        }
        Ok(())
    }
    fn merge_register(&self, previous: u16, request: Request, value: u16) -> u16 {
        if request.width == Width::Byte {
            if request.address & 1 == 0 {
                previous & 255 | value & 0xff00
            } else {
                previous & 0xff00 | value & 255
            }
        } else {
            value
        }
    }
    pub(in crate::x32) fn active_read(
        &self,
        side: Side,
        request: Request,
    ) -> Result<u32, BusError> {
        self.active_preflight(side, request)?;
        if request.write.is_some() {
            return Err(BusError::VideoUnavailable);
        }
        let target = Self::active_target(side, request)?;
        if self.is_palette(side, request)
            && (self.busy() || !self.palette_ready_at(self.active.as_ref().unwrap().now))
        {
            return Err(BusError::VideoBusy);
        }
        if request.width == Width::Long {
            return Err(BusError::VideoUnavailable);
        }
        let word = self.active_word(target)?;
        Ok(u32::from(if request.width == Width::Byte {
            if request.address & 1 == 0 {
                word >> 8
            } else {
                word & 255
            }
        } else {
            word
        }))
    }
    pub(in crate::x32) fn active_access(
        &mut self,
        side: Side,
        request: Request,
    ) -> Result<u32, BusError> {
        self.active_preflight(side, request)?;
        let Some(value) = request.write else {
            return self.active_read(side, request);
        };
        if !self.authorized(side) {
            return Ok(0);
        }
        if self.is_palette(side, request)
            && (self.busy() || !self.palette_ready_at(self.active.as_ref().unwrap().now))
        {
            return Err(BusError::VideoBusy);
        }
        if request.width == Width::Long {
            return Err(BusError::VideoUnavailable);
        }
        let word = if request.width == Width::Byte && request.address & 1 == 0 {
            (value << 8) as u16
        } else {
            value as u16
        };
        match Self::active_target(side, request)? {
            Target::Bitmap => {
                self.bitmap = self.merge_register(self.bitmap, request, word) & 0xc3;
                let a = self.active.as_mut().unwrap();
                if a.phase(self.pal).vblank {
                    a.priority = self.bitmap & 0x80 != 0;
                }
                if a.effective_bitmap & 3 == 0 || a.phase(self.pal).vblank {
                    self.fs = a.requested_bank;
                }
            }
            Target::Shift => self.shift = self.merge_register(self.shift, request, word) & 1,
            Target::Length => {
                self.length = self.merge_register(u16::from(self.length), request, word) as u8
            }
            Target::Start => self.start = word,
            Target::Data => {
                if self.active_fill_waits(side, request) {
                    return Err(BusError::VideoBusy);
                }
                self.data = word;
                let count = u16::from(self.length) + 1;
                self.fill = Some(Fill {
                    bank: 1 - self.fs,
                    start: self.start,
                    data: word,
                    count,
                    origin: self.elapsed,
                    remaining: 7 + 3 * count,
                });
            }
            Target::Frame => {
                if request.width != Width::Byte || request.address & 1 != 0 {
                    let a = self.active.as_mut().unwrap();
                    a.requested_bank = (word & 1) as u8;
                    if a.effective_bitmap & 3 == 0 || a.phase(self.pal).vblank {
                        self.fs = a.requested_bank;
                    }
                }
            }
            Target::Palette(index) => self.palette[index] = word,
            Target::Framebuffer(index, overwrite) => {
                let old = self.banks[usize::from(1 - self.fs)][index];
                let next = self.merge_register(old, request, word);
                let mask = if overwrite || request.width == Width::Byte {
                    (if next & 0xff00 != 0 { 0xff00 } else { 0 })
                        | (if next & 255 != 0 { 255 } else { 0 })
                } else {
                    0xffff
                };
                Arc::make_mut(&mut self.banks[usize::from(1 - self.fs)])[index] =
                    old & !mask | next & mask;
            }
        }
        Ok(0)
    }
}
