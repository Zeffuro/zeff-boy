use super::*;

impl InstructionModel {
    pub fn active_video_error(&self) -> Option<ActiveVideoError> {
        self.video.as_ref().and_then(|v| v.active_error())
    }
    pub(crate) fn enable_active_video(&mut self, config: ActiveVideoConfig) -> anyhow::Result<()> {
        self.validate_owner()?;
        anyhow::ensure!(
            self.interrupts.is_some() && self.control.as_ref().is_some_and(|c| c.stage == 0),
            "active video requires fresh interrupt owner"
        );
        self.video.as_mut().unwrap().enable_active(config)?;
        let mut digest = Sha256::new();
        digest.update(b"32X functional progressive MD master epoch, line668 modes, row snapshots, VBlank queued PRI/FS, PEN24..860, refresh94 once per line, RGB5 replication, P0 write-miss noallocate, captured-bank two-word SH2 Long 1");
        digest.update(self.identity);
        digest.update([config.unused_bitmap_lower, config.unused_frame_upper]);
        digest.update(b"explicit undefined IRQ-clear Word read input; no acknowledge; P0 Long write-miss two-word grants; serialize palette after fill 1");
        digest.update(config.undefined_irq_clear_word.to_le_bytes());
        self.identity = digest.finalize().into();
        let binding = u64::from_le_bytes(self.identity[..8].try_into().unwrap()) & !1;
        self.bindings = [binding, binding | 1];
        Ok(())
    }
    pub(crate) fn active_video_clock(&self) -> Option<u64> {
        self.video.as_ref().and_then(|v| v.master_clock())
    }
    pub(crate) fn preflight_active_video(&self, to: u64) -> Result<(), BusError> {
        if let Some(video) = &self.video {
            video.preflight_master(to)?;
        }
        Ok(())
    }
    pub(crate) fn advance_active_video(&mut self, to: u64) {
        let released = self.processors_released();
        let Some(video) = &mut self.video else {
            return;
        };
        let events = video.advance_master(to, released);
        if events & 4 != 0 {
            self.interrupts
                .as_mut()
                .unwrap()
                .occurrence(AdapterInterruptEvent::Horizontal);
        }
        if events & 8 != 0 {
            self.interrupts
                .as_mut()
                .unwrap()
                .occurrence(AdapterInterruptEvent::Vertical);
        }
    }
    pub(crate) fn active_palette_request(&self, request: zeff_sh2::bus::Request) -> bool {
        self.video.as_ref().is_some_and(|v| {
            !v.fm() && v.active_config().is_some() && v.is_palette(video::Side::Main, request)
        })
    }
    pub(crate) fn active_palette_ready(&self, at: u64) -> bool {
        self.video
            .as_ref()
            .is_none_or(|v| !v.busy() && v.palette_ready_at(at))
    }
    pub(crate) fn composite_x32_row(
        &mut self,
        row: u16,
        field: u64,
        height: usize,
        md_display_enabled: bool,
        md_line: (&[u16], &[bool; 320]),
    ) {
        if let Some(v) = &mut self.video {
            v.composite_row(row, field, height, md_display_enabled, md_line);
        }
    }
    pub(crate) fn invalidate_x32_frame(&mut self) {
        if let Some(v) = &mut self.video {
            v.invalidate_active_frame();
        }
    }
    pub(crate) fn active_frame(&self) -> Option<(&[u8], usize, bool, bool, u64)> {
        self.video.as_ref().and_then(|v| v.active_frame())
    }
    pub(crate) fn clear_active_frame_ready(&mut self) {
        if let Some(v) = &mut self.video {
            v.clear_active_ready();
        }
    }
}
