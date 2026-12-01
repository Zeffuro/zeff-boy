use super::*;
use zeff_sh2::bus::{AccessKind, Request};

const MAIN_DREQ: u32 = 0xa15106;

impl InstructionModel {
    pub(super) fn has_rom_rv(&self) -> bool {
        self.hint.is_some() && self.parallel.is_none() && self.system.is_some()
    }

    pub(crate) fn rom_rv(&self) -> bool {
        self.system.as_ref().is_some_and(|system| system.rv)
    }

    pub(crate) fn main_rom_disconnected(&self, address: u32, width: Width) -> bool {
        (0x100..=0x3fffff).contains(&address)
            && !rom_window::rv_overlaps_system(address, width)
            && self.has_rom_rv()
            && !self.rom_rv()
            && self
                .control
                .as_ref()
                .is_some_and(|control| control.stage != 0)
    }

    pub(super) fn main_dreq_control_address(&self, address: u32) -> bool {
        self.has_rom_rv() && matches!(address, MAIN_DREQ | 0xa15107)
    }

    pub(super) fn preflight_main_dreq_control(&self, request: Request) -> Result<(), BusError> {
        if request.kind != AccessKind::Data
            || !matches!(
                (request.address, request.width),
                (MAIN_DREQ, Width::Byte | Width::Word) | (0xa15107, Width::Byte)
            )
        {
            return Err(BusError::VideoUnavailable);
        }
        if let Some(value) = request.write {
            if request.address == MAIN_DREQ && request.width == Width::Byte {
                return if value == 0 {
                    Ok(())
                } else {
                    Err(BusError::VideoUnavailable)
                };
            }
            let adapter_enabled = self
                .control
                .as_ref()
                .is_some_and(|control| control.stage != 0);
            self.system
                .as_ref()
                .unwrap()
                .preflight_dreq_control(value, adapter_enabled)?;
            if value & 1 != 0
                && !self.rom_rv()
                && (!self.processors_released()
                    || self
                        .cache
                        .as_ref()
                        .is_none_or(|caches| caches.iter().any(cache::Cache::cart_pending)))
            {
                return Err(BusError::ControlBusy);
            }
        }
        Ok(())
    }

    pub(super) fn read_main_dreq_control(&self, request: Request) -> Result<u32, BusError> {
        self.preflight_main_dreq_control(request)?;
        if request.address == MAIN_DREQ && request.width == Width::Byte {
            return Ok(0);
        }
        Ok(self.system.as_ref().unwrap().main_dreq_control())
    }

    pub(super) fn write_main_dreq_control(&mut self, request: Request) {
        if request.address != MAIN_DREQ || request.width == Width::Word {
            self.system
                .as_mut()
                .unwrap()
                .write_dreq_control(request.write.unwrap());
        }
    }

    pub(super) fn read_rv_aperture(
        &self,
        address: u32,
        width: Width,
    ) -> Option<Result<u32, BusError>> {
        if !self.rom_rv() {
            return None;
        }
        match address {
            0x100..=0x3fffff => Some(
                rv_rom_bytes(self.cartridge.as_deref()?, address, width)
                    .map(|bytes| memory::read(bytes, 0, width))
                    .ok_or(BusError::UnmodeledAddress(address)),
            ),
            0x880000..=0x9fffff => Some(Err(BusError::UnmodeledAddress(address))),
            _ => None,
        }
    }
}
