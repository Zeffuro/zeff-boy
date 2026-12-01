use super::Emulator;
use crate::{VdpLineError, VdpScanline};
use zeff_emu_common::time::MasterTicks;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VdpCaptureError {
    Busy,
    DeadlineNotFuture {
        current: MasterTicks,
        requested: MasterTicks,
    },
}

impl Emulator {
    pub fn pacing_field_count(&self) -> u64 {
        self.bus.vdp.field_count()
    }

    pub fn nominal_frame_duration_ns(&self) -> u64 {
        let region = self.region();
        if self.bus.owned.is_some() {
            return (region.frame_ticks() * 1_000_000_000 + region.master_hz() / 2)
                / region.master_hz();
        }
        let interlaced = self
            .bus
            .vdp
            .field_position(region)
            .expect("validated VDP calendar")
            .mode
            .interlaced();
        let lines_x2 = region.frame_lines() * 2;
        let lines_x2 = if interlaced {
            if region == crate::Region::Pal {
                lines_x2 - 1
            } else {
                lines_x2 + 1
            }
        } else {
            lines_x2
        };
        let ticks_x2 = lines_x2 * self.bus.vdp.effective_line_ticks();
        (ticks_x2 * 1_000_000_000 + region.master_hz()) / (region.master_hz() * 2)
    }

    /// Sized backing storage; present only when `framebuffer_available()` is true.
    pub fn framebuffer(&self) -> &[u8] {
        if let Some(frame) = self.bus.x32.as_ref().and_then(|m| m.active_frame()) {
            return frame.0;
        }
        self.bus.video.framebuffer()
    }
    pub fn framebuffer_available(&self) -> bool {
        if let Some(frame) = self.bus.x32.as_ref().and_then(|m| m.active_frame()) {
            return frame.2;
        }
        self.bus.video.framebuffer_available()
    }
    pub fn framebuffer_dimensions(&self) -> (usize, usize) {
        if let Some(frame) = self.bus.x32.as_ref().and_then(|m| m.active_frame()) {
            return (320, frame.1);
        }
        self.bus.video.dimensions()
    }
    pub fn frame_ready(&self) -> bool {
        if let Some(frame) = self.bus.x32.as_ref().and_then(|m| m.active_frame()) {
            return frame.3;
        }
        self.bus.video.frame_ready()
    }
    pub fn clear_frame_ready(&mut self) {
        self.bus.video.clear_frame_ready();
        if let Some(model) = &mut self.bus.x32 {
            model.clear_active_frame_ready();
        }
    }
    pub fn frame_count(&self) -> u64 {
        if let Some(frame) = self.bus.x32.as_ref().and_then(|m| m.active_frame()) {
            return frame.4;
        }
        self.bus.video.frame_count()
    }
    pub fn x32_video_error(&self) -> Option<crate::x32::ActiveVideoError> {
        self.bus.x32.as_ref().and_then(|m| m.active_video_error())
    }
    pub fn video_error(&self) -> Option<VdpLineError> {
        self.bus.video.raster_error()
    }
    pub fn queue_vdp_capture(&mut self, at: MasterTicks) -> Result<(), VdpCaptureError> {
        if self.bus.owned.is_some() {
            return Err(VdpCaptureError::Busy);
        }
        self.bus.video.queue(at, self.bus.now)
    }

    pub fn take_vdp_capture(&mut self) -> Option<Result<VdpScanline, VdpLineError>> {
        self.bus.video.take()
    }
}
