use super::*;
use crate::x32::Width;
mod dma;
mod hint;
mod mapping;
mod peripheral;
mod raster;
mod save;
mod sound;

fn domain(address: u32) -> bool {
    (0xa15100..0xa15200).contains(&address)
}

fn failure(access: BusAccess, direction: Direction) -> BusError {
    BusError::X32 {
        address: access.bus_address,
        direction,
        cause: crate::x32::BusError::UnmodeledAddress(access.bus_address),
    }
}

impl Bus {
    fn x32_boot_write(&self, access: BusAccess) -> bool {
        let Some(address) = access
            .bus_address
            .checked_add(u32::from(access.lanes == ByteLanes::Lower))
        else {
            return false;
        };
        let width = if access.lanes == ByteLanes::Both {
            Width::Word
        } else {
            Width::Byte
        };
        access.kind == AccessKind::Data
            && access.bus_address & 1 == 0
            && matches!(
                access.function_code,
                zeff_m68k::bus::FunctionCode::UserData
                    | zeff_m68k::bus::FunctionCode::SupervisorData
            )
            && (access.logical_address & zeff_m68k::bus::BUS_ADDRESS_MASK) == address
            && address.is_multiple_of(width.bytes())
            && address < 0x100
            && address + width.bytes() <= 0x100
            && !crate::x32::hint_overlap(address, width)
            && self.x32.as_ref().is_some_and(|model| {
                model
                    .read_main_mapping(address, width)
                    .is_some_and(|result| result.is_ok())
            })
    }

    pub(super) fn preflight_x32(
        &self,
        access: BusAccess,
        write: Option<u16>,
    ) -> Result<(), BusError> {
        if self.x32.is_none() {
            return Ok(());
        }
        if let Some(result) = self.preflight_x32_hint(access, write.is_some()) {
            return result;
        }
        self.preflight_x32_dma(access, write)?;
        let direction = if write.is_some() {
            Direction::Write
        } else {
            Direction::Read
        };
        if let Some(result) = self.preflight_x32_save(access, write) {
            return result;
        }
        if let Some(result) = self.preflight_x32_peripheral(access, write) {
            return result;
        }
        if write.is_some() && self.x32_boot_write(access) {
            return Ok(());
        }
        self.preflight_x32_mapping(access, write)?;
        let control = self.x32_control_write(access, write);
        let mapped_read = write.is_none() && self.read_x32_mapping(access).is_some();
        if domain(access.bus_address)
            && !(0xa15120..0xa15130).contains(&access.bus_address)
            && !control
            && !mapped_read
        {
            return Err(failure(access, direction));
        }
        if !self.x32.as_ref().unwrap().has_main_boundary()
            && write.is_some_and(|value| value & 0x100 != 0)
            && access.lanes != ByteLanes::Lower
            && super::sound::Control::decode(access.bus_address)
                == Some(super::sound::Control::Reset)
        {
            return Err(failure(access, direction));
        }
        Ok(())
    }

    pub(super) fn peek_x32(&self, address: u32) -> Option<Option<u8>> {
        if let Some(value) = self.peek_x32_save(address) {
            return Some(value);
        }
        let model = self.x32.as_ref()?;
        if model.hint_selected() && crate::x32::hint_overlap(address, Width::Byte) {
            return Some(None);
        }
        if let Some(value) = model.read_main_mapping(address, Width::Byte) {
            return Some(value.ok().map(|value| value as u8));
        }
        domain(address).then(|| {
            model
                .read_main_communication(address, Width::Byte)
                .ok()
                .map(|value| value as u8)
        })
    }

    pub(super) fn read_x32(&self, access: BusAccess) -> Option<Result<u16, BusError>> {
        let model = self.x32.as_ref()?;
        if let Some(value) = self.read_x32_mapping(access) {
            return Some(value);
        }
        if !domain(access.bus_address) {
            return None;
        }
        Some((|| {
            self.preflight_x32(access, None)?;
            let (address, width) = match access.lanes {
                ByteLanes::Both => (access.bus_address, Width::Word),
                ByteLanes::Upper => (access.bus_address, Width::Byte),
                ByteLanes::Lower => (access.bus_address + 1, Width::Byte),
            };
            let value = model
                .read_main_communication(address, width)
                .map_err(|cause| BusError::X32 {
                    address,
                    direction: Direction::Read,
                    cause,
                })? as u16;
            Ok(if access.lanes == ByteLanes::Upper {
                value << 8
            } else {
                value
            })
        })())
    }

    pub(super) fn write_x32(
        &mut self,
        access: BusAccess,
        value: u16,
    ) -> Option<Result<(), BusError>> {
        self.x32.as_ref()?;
        if let Some(result) = self.write_x32_hint(access, value) {
            return Some(result);
        }
        if let Some(result) = self.write_x32_save(access, value) {
            return Some(result);
        }
        if let Some(result) = self.write_x32_peripheral(access, value) {
            return Some(result);
        }
        if self.x32_boot_write(access) {
            return Some(Ok(()));
        }
        if self.x32_control_write(access, Some(value)) {
            return Some(self.write_x32_control(access, value));
        }
        if !domain(access.bus_address) {
            return None;
        }
        Some((|| {
            self.preflight_x32(access, Some(value))?;
            let (address, width, value) = match access.lanes {
                ByteLanes::Both => (access.bus_address, Width::Word, u32::from(value)),
                ByteLanes::Upper => (access.bus_address, Width::Byte, u32::from(value >> 8)),
                ByteLanes::Lower => (access.bus_address + 1, Width::Byte, u32::from(value & 0xff)),
            };
            self.x32
                .as_mut()
                .unwrap()
                .write_main_communication(address, width, value)
                .map_err(|cause| BusError::X32 {
                    address,
                    direction: Direction::Write,
                    cause,
                })
        })())
    }

    pub(crate) fn validate_x32_composition(&self) -> anyhow::Result<()> {
        self.validate_x32_composition_inner(true)
    }
    pub(super) fn validate_x32_during_decode(&self) -> anyhow::Result<()> {
        self.validate_x32_composition_inner(false)
    }
    fn validate_x32_composition_inner(&self, tail_decoded: bool) -> anyhow::Result<()> {
        let Some(model) = &self.x32 else {
            return Ok(());
        };
        let cart = &self.cartridge;
        anyhow::ensure!(
            self.owned.is_none()
                && self.tmss.is_none()
                && cart.svp.is_none()
                && (cart.save.is_none()
                    || model.parallel_owner().is_some()
                        && cart.save.as_ref().is_some_and(|save| save.x32_save_owner()))
                && cart.save_latch.is_none()
                && cart.download.is_none()
                && cart.linear_rom.is_none()
                && cart.unprotected_rom.is_none()
                && cart.parallel_adapter.is_none()
                && cart.registers.is_none()
                && cart.protection.is_none()
                && cart.sf001.is_none()
                && cart.sf002.is_none()
                && cart.sf004.is_none()
                && cart.extended_ssf.is_none()
                && cart.realtec.is_none()
                && cart.ssf2.is_none()
                && cart.lock_on.is_none()
                && cart.lock_on_save.is_none(),
            "unqualified 32X communication bridge composition"
        );
        anyhow::ensure!(
            model.has_main_boundary() || self.sound.reset_asserted,
            "unqualified 32X SOUND owner"
        );
        if tail_decoded {
            if let Some(clock) = model.active_video_clock() {
                anyhow::ensure!(
                    clock == self.now.get() && clock == self.vdp.now().get(),
                    "32X raster clock ownership"
                );
                self.preflight_x32_raster(self.now)
                    .map_err(|e| anyhow::anyhow!("{e:?}"))?;
            }
            self.validate_x32_dma()?;
        }
        model.validate_parallel_backing(cart.save.as_ref())?;
        if let Some(save) = cart.save.as_ref().filter(|save| save.x32_serial_profile()) {
            save.x32_serial_validate_time(self.now.get(), self.region.master_hz())?;
        }
        model.validate_cartridge(&cart.bytes)?;
        model.validate_owner()
    }
}
