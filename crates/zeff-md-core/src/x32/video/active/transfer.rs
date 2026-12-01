use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Partial {
    pub request: Request,
    pub bank: u8,
    pub high: u16,
}

impl Video {
    pub(in crate::x32) fn frame_draw_bank(&self) -> u8 {
        1 - self.fs
    }
    pub(in crate::x32) fn frame_read_word(&self, bank: u8, address: u32) -> Result<u16, BusError> {
        if bank > 1 || !(0x04000000..0x04020000).contains(&address) {
            return Err(BusError::VideoUnavailable);
        }
        self.active_preflight(
            Side::Sh2,
            Request {
                address,
                width: Width::Word,
                kind: AccessKind::Data,
                write: None,
            },
        )?;
        Ok(self.banks[usize::from(bank)][((address & 0x1ffff) / 2) as usize])
    }
    pub(in crate::x32) fn active_beat(
        &mut self,
        processor: usize,
        request: Request,
    ) -> Result<Option<u32>, BusError> {
        if request.width != Width::Long {
            return self.access(Side::Sh2, request).map(Some);
        }
        self.active_preflight(Side::Sh2, request)?;
        let partial = self.active.as_ref().unwrap().partial[processor];
        if partial.is_some_and(|p| p.request != request) {
            return Err(BusError::InvalidContinuation);
        }
        let palette = self.is_palette(Side::Sh2, request);
        let bank = if palette {
            0
        } else {
            partial.map_or(1 - self.fs, |p| p.bank)
        };
        let address = request.address + if partial.is_some() { 2 } else { 0 };
        let index = ((address & 0x1ffff) / 2) as usize;
        let overwrite = address & 0x20000 != 0;
        let value = if palette {
            self.access(
                Side::Sh2,
                Request {
                    address,
                    width: Width::Word,
                    write: request.write.map(|write| {
                        if partial.is_some() {
                            write & 0xffff
                        } else {
                            write >> 16
                        }
                    }),
                    ..request
                },
            )? as u16
        } else {
            self.banks[usize::from(bank)][index]
        };
        if let Some(write) = request.write
            && self.authorized(Side::Sh2)
            && !palette
        {
            let word = if partial.is_some() {
                write as u16
            } else {
                (write >> 16) as u16
            };
            let mask = if overwrite {
                (if word & 0xff00 != 0 { 0xff00 } else { 0 })
                    | (if word & 255 != 0 { 255 } else { 0 })
            } else {
                0xffff
            };
            Arc::make_mut(&mut self.banks[usize::from(bank)])[index] = value & !mask | word & mask;
        }
        let active = self.active.as_mut().unwrap();
        if let Some(partial) = partial {
            active.partial[processor] = None;
            Ok(Some(if request.write.is_some() {
                0
            } else {
                u32::from(partial.high) << 16 | u32::from(value)
            }))
        } else {
            active.partial[processor] = Some(Partial {
                request,
                bank,
                high: if request.write.is_some() { 0 } else { value },
            });
            Ok(None)
        }
    }
    pub(in crate::x32) fn validate_active_pending(
        &self,
        processor: usize,
        request: Option<Request>,
    ) -> anyhow::Result<()> {
        if let Some(active) = &self.active
            && let Some(partial) = active.partial[processor]
        {
            anyhow::ensure!(
                self.pending[processor]
                    && request == Some(partial.request)
                    && partial.bank <= 1
                    && partial.request.width == Width::Long
                    && ((self.is_palette(Side::Sh2, partial.request) && partial.bank == 0)
                        || (0x24000000..0x24040000).contains(&partial.request.address)
                        || (0x04000000..0x04040000).contains(&partial.request.address)
                            && partial.request.write.is_some())
                    && partial.request.address & 3 == 0
                    && partial.request.kind == AccessKind::Data
                    && (partial.request.write.is_none() || partial.high == 0),
                "active video partial transfer owner"
            );
            self.active_preflight(Side::Sh2, partial.request)
                .map_err(|e| anyhow::anyhow!("{e:?}"))?;
        }
        Ok(())
    }
}
