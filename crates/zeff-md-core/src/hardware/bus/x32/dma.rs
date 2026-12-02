use super::*;

impl Bus {
    pub(super) fn preflight_x32_dma(
        &self,
        access: BusAccess,
        value: Option<u16>,
    ) -> Result<(), BusError> {
        let Some(value) = value else {
            return Ok(());
        };
        if self
            .x32
            .as_ref()
            .is_none_or(|model| model.parallel_owner().is_none() && !model.has_hint_owner())
            || access.bus_address & VDP_DECODE_MASK != VDP_DECODE_VALUE
            || !(VDP_CONTROL_START..=VDP_CONTROL_END)
                .contains(&(access.bus_address & VDP_PORT_MASK))
        {
            return Ok(());
        }
        let [high, low] = value.to_be_bytes();
        let word = match access.lanes {
            ByteLanes::Both => value,
            ByteLanes::Upper => u16::from_be_bytes([high; 2]),
            ByteLanes::Lower => u16::from_be_bytes([low; 2]),
        };
        if self
            .x32
            .as_ref()
            .is_some_and(|m| m.active_video_clock().is_some())
            && self.vdp.control().pending_word().is_none()
            && word & 0xff00 == 0x8c00
            && word & 6 != 0
        {
            return Err(BusError::X32 {
                address: access.bus_address,
                direction: Direction::Write,
                cause: crate::x32::BusError::VideoUnavailable,
            });
        }
        self.vdp
            .preflight_x32_dma_control(
                word,
                VdpDmaSource::from_cartridge(&self.cartridge, &self.ram)
                    .with_x32_cart(self.x32.as_deref()),
            )
            .map_err(BusError::VdpPort)
    }

    pub(super) fn validate_x32_dma(&self) -> anyhow::Result<()> {
        if self
            .x32
            .as_ref()
            .is_some_and(|model| model.parallel_owner().is_some() || model.has_hint_owner())
        {
            self.vdp
                .external_dma_release(
                    self.region,
                    VdpDmaSource::from_cartridge(&self.cartridge, &self.ram)
                        .with_x32_cart(self.x32.as_deref()),
                )
                .map_err(|error| anyhow::anyhow!("unowned 32X cartridge DMA: {error:?}"))?;
        }
        Ok(())
    }
}
