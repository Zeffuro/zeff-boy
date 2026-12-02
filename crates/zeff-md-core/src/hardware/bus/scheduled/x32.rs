use super::*;
impl<C: SoundCapture> ScheduledBus<'_, C> {
    pub(super) fn preflight_x32_palette(
        &self,
        access: BusAccess,
        value: Option<u16>,
    ) -> Result<(), BusError> {
        if self
            .bus
            .x32
            .as_ref()
            .is_none_or(|m| m.active_video_clock().is_none())
        {
            return Ok(());
        }
        let begin = self.bus.now.get();
        let release = self
            .schedule
            .pending
            .as_ref()
            .and_then(|p| p.reservation())
            .filter(|s| s.requester != Requester::MAIN)
            .map_or(begin, |s| s.ticks.end.max(begin));
        let delay = (release - begin).div_ceil(MAIN_CPU_DIVISOR);
        let end = delay
            .checked_add(u64::from(TRANSFER_CLOCKS))
            .and_then(|clocks| clocks.checked_mul(MAIN_CPU_DIVISOR))
            .and_then(|ticks| begin.checked_add(ticks))
            .ok_or(BusError::ClockOverflow)?;
        self.bus.preflight_x32_palette_at(access, value, end)
    }
}
