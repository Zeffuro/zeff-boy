use super::*;

impl Bus {
    pub(in crate::hardware::bus) fn preflight_x32_raster(
        &self,
        next: MasterTicks,
    ) -> Result<(), BusError> {
        let Some(model) = self
            .x32
            .as_ref()
            .filter(|m| m.active_video_clock().is_some())
        else {
            return Ok(());
        };
        let field = self
            .vdp
            .field_position(self.region)
            .map_err(BusError::Vdp)?;
        if model.active_video_clock() != Some(self.vdp.now().get())
            || field.mode.interlaced()
            || field.active_mode.interlaced()
            || field.line_ticks != 3420
            || Some(field.start.get()) != field.id.checked_mul(self.region.frame_lines() * 3420)
        {
            return Err(BusError::X32 {
                address: 0,
                direction: Direction::Read,
                cause: crate::x32::BusError::VideoUnavailable,
            });
        }
        if self
            .vdp
            .registers()
            .pending()
            .is_some_and(|w| w.index == 12 && w.value & 6 != 0 && w.publish_at <= next)
        {
            return Err(BusError::X32 {
                address: 0xc00004,
                direction: Direction::Write,
                cause: crate::x32::BusError::VideoUnavailable,
            });
        }
        model
            .preflight_active_video(next.get())
            .map_err(|cause| BusError::X32 {
                address: 0,
                direction: Direction::Read,
                cause,
            })
    }
    pub(in crate::hardware::bus) fn advance_x32_raster(&mut self, at: MasterTicks) {
        if let Some(model) = &mut self.x32 {
            model.advance_active_video(at.get());
        }
    }
    pub(in crate::hardware::bus) fn preflight_x32_palette(
        &self,
        access: BusAccess,
        value: Option<u16>,
    ) -> Result<(), BusError> {
        if self
            .x32
            .as_ref()
            .is_none_or(|m| !m.active_palette_request(peripheral::request(access, value)))
        {
            return Ok(());
        }
        let end = self
            .now
            .get()
            .checked_add(u64::from(TRANSFER_CLOCKS) * MAIN_CPU_DIVISOR)
            .ok_or(BusError::ClockOverflow)?;
        self.preflight_x32_palette_at(access, value, end)
    }
    pub(in crate::hardware::bus) fn preflight_x32_palette_at(
        &self,
        access: BusAccess,
        value: Option<u16>,
        end: u64,
    ) -> Result<(), BusError> {
        let Some(model) = &self.x32 else {
            return Ok(());
        };
        let request = peripheral::request(access, value);
        if !model.active_palette_request(request) {
            return Ok(());
        }
        let unavailable =
            || peripheral::error(access, value.is_some(), crate::x32::BusError::VideoBusy);
        if self.external_dma_wait()?.is_some() {
            return Err(unavailable());
        }
        if !model.active_palette_ready(end) {
            return Err(unavailable());
        }
        Ok(())
    }
}
