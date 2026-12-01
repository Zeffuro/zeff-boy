use super::*;
use crate::hardware::vdp::{VdpDmaError, VdpDmaRegisters};

impl Vdp {
    pub(crate) fn preflight_x32_dma_control(
        &self,
        word: u16,
        source: VdpDmaSource<'_>,
    ) -> Result<(), VdpPortError> {
        self.require_legacy_port()?;
        let mut control = self.state.control;
        let mut command = self.state.command;
        let request = control
            .complete_control_write(&mut command, word, true)
            .map_err(VdpPortError::Control)?;
        if !matches!(request, ControlWrite::Command(_))
            || (command.code | self.state.command.code) & COMMAND_CD5 == 0
        {
            return Ok(());
        }
        if let Some(pending) = self.state.registers.pending()
            && pending.index == MODE_REGISTER
        {
            return Err(VdpPortError::Dma(VdpDmaError::PendingRegister(pending)));
        }
        let mode = self.state.registers.registers()[usize::from(MODE_REGISTER)].ok_or(
            VdpPortError::Dma(VdpDmaError::UnknownRegister(MODE_REGISTER)),
        )?;
        if mode & DMA_ENABLE == 0 {
            command.code = (command.code & !COMMAND_CD5) | (self.state.command.code & COMMAND_CD5);
        }
        if command.code & COMMAND_CD5 == 0 {
            return Ok(());
        }
        let dma =
            VdpDmaRegisters::from_registers(&self.state.registers).map_err(VdpPortError::Dma)?;
        if dma.source_high() & DMA_SOURCE_LOCAL == 0 {
            let address = dma.external_source_address().map_err(VdpPortError::Dma)?;
            if address < DMA_WORK_RAM_START {
                let base = address & !((1 << DMA_EXTERNAL_SOURCE_SHIFT) - 1);
                let words = u32::from(dma.length().wrapping_sub(1)) + 1;
                for offset in 0..words {
                    let low = u32::from(dma.source().wrapping_add(offset as u16)) << 1;
                    source
                        .read_x32_cart(base | low)
                        .map_err(VdpPortError::Dma)?;
                }
            }
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn assert_x32_dma_guard(cartridge: &crate::cartridge::Cartridge) {
        let ram = vec![0x5a; 65536];
        let source = VdpDmaSource::from_cartridge(cartridge, &ram);
        for address in [0, 0x200000, 0x300000] {
            assert_eq!(
                source.read(address),
                Err(VdpDmaError::UnsupportedSource(address))
            );
        }
        assert_eq!(source.read(DMA_WORK_RAM_START), Ok(0x5a5a));
        let region = Region::NtscUs;
        let mut vdp = Self::bootstrap_mode5();
        for (index, value) in [
            (1, 0x14),
            (15, 2),
            (19, 1),
            (20, 0),
            (21, 0),
            (22, 0),
            (23, 0),
        ] {
            vdp.advance_to(MasterTicks::new(vdp.now().get() + 1), region)
                .unwrap();
            let write = vdp.queue_register(index, value, region).unwrap();
            vdp.advance_to(write.publish_at, region).unwrap();
        }
        vdp.write_control(0x4000, region).unwrap();
        let before = vdp.clone();
        assert_eq!(
            vdp.preflight_x32_dma_control(0x80, source),
            Err(VdpPortError::Dma(VdpDmaError::UnsupportedSource(0)))
        );
        assert_eq!(vdp, before);
        let mut active = vdp.clone();
        active.write_control(0x80, region).unwrap();
        assert!(active.external_dma_release(region, source).is_err());
        vdp.advance_to(MasterTicks::new(vdp.now().get() + 1), region)
            .unwrap();
        let write = vdp.queue_register(23, 0x70, region).unwrap();
        assert!(matches!(
            vdp.preflight_x32_dma_control(0x80, source),
            Err(VdpPortError::Dma(VdpDmaError::PendingRegister(_)))
        ));
        vdp.advance_to(write.publish_at, region).unwrap();
        assert_eq!(vdp.preflight_x32_dma_control(0x80, source), Ok(()));
        vdp.advance_to(MasterTicks::new(vdp.now().get() + 1), region)
            .unwrap();
        let write = vdp.queue_register(1, 4, region).unwrap();
        assert!(matches!(
            vdp.preflight_x32_dma_control(0x80, source),
            Err(VdpPortError::Dma(VdpDmaError::PendingRegister(_)))
        ));
        vdp.advance_to(write.publish_at, region).unwrap();
        assert_eq!(vdp.preflight_x32_dma_control(0x80, source), Ok(()));
    }
}
