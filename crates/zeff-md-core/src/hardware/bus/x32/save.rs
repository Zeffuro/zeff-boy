use super::*;
use crate::x32::cartridge_save;

impl Bus {
    pub(super) fn preflight_x32_save(
        &self,
        access: BusAccess,
        value: Option<u16>,
    ) -> Option<Result<(), BusError>> {
        let model = self.x32.as_ref()?;
        let owner = model.parallel_owner()?;
        let mut request = peripheral::request(access, value);
        let time = (0xa130f0..=0xa130ff).contains(&request.address);
        let route = if time {
            None
        } else {
            Some(model.parallel_main_offset(request.address, request.width)?)
        };
        Some(
            (|| {
                let save = self.cartridge.save.as_ref().ok_or(
                    crate::x32::BusError::CartridgeSaveUnavailable(request.address),
                )?;
                if !owner.backing_matches(save) {
                    return Err(crate::x32::BusError::CartridgeSaveUnavailable(
                        request.address,
                    ));
                }
                if time {
                    return model.preflight_parallel_time(request);
                }
                request.address = route.unwrap()?;
                if owner.serial.is_some() && matches!(request.address, 0x200000 | 0x200001) {
                    let unavailable =
                        crate::x32::BusError::CartridgeSaveUnavailable(request.address);
                    if !matches!(
                        access.function_code,
                        zeff_m68k::bus::FunctionCode::UserData
                            | zeff_m68k::bus::FunctionCode::SupervisorData
                    ) || access.logical_address & zeff_m68k::bus::BUS_ADDRESS_MASK
                        != peripheral::request(access, value).address
                    {
                        return Err(unavailable);
                    }
                    if value.is_some()
                        && self.external_dma_wait().map_err(|_| unavailable)?.is_some()
                    {
                        return Err(unavailable);
                    }
                }
                cartridge_save::preflight_at(
                    save,
                    &self.cartridge.bytes,
                    request,
                    owner.serial_clock(self.now.get(), self.region.master_hz()),
                )
            })()
            .map_err(|cause| peripheral::error(access, value.is_some(), cause)),
        )
    }
    pub(in crate::hardware::bus) fn preflight_x32_serial_cycle(
        &self,
        access: BusAccess,
    ) -> Result<(), BusError> {
        let Some(model) = self.x32.as_ref() else {
            return Ok(());
        };
        if model
            .parallel_owner()
            .is_none_or(|owner| owner.serial.is_none())
        {
            return Ok(());
        }
        let request = peripheral::request(access, None);
        if model
            .parallel_main_offset(request.address, request.width)
            .is_some_and(|route| route.is_ok_and(|offset| matches!(offset, 0x200000 | 0x200001)))
            && self
                .now
                .get()
                .checked_add(u64::from(TRANSFER_CLOCKS) * MAIN_CPU_DIVISOR)
                .and_then(|end| end.checked_add(self.region.master_hz().div_ceil(200)))
                .is_none()
        {
            return Err(BusError::ClockOverflow);
        }
        Ok(())
    }
    pub(super) fn read_x32_save(&self, access: BusAccess) -> Option<Result<u16, BusError>> {
        let model = self.x32.as_ref()?;
        let owner = model.parallel_owner()?;
        let mut request = peripheral::request(access, None);
        let time = (0xa130f0..=0xa130ff).contains(&request.address);
        let route = if time {
            None
        } else {
            Some(model.parallel_main_offset(request.address, request.width)?)
        };
        Some((|| {
            self.preflight_x32_save(access, None).unwrap()?;
            let value = if time {
                u32::from(owner.config.time_readback)
            } else {
                request.address = route
                    .unwrap()
                    .map_err(|cause| peripheral::error(access, false, cause))?;
                cartridge_save::read_at(
                    self.cartridge.save.as_ref().unwrap(),
                    &self.cartridge.bytes,
                    request,
                    owner.serial_clock(self.now.get(), self.region.master_hz()),
                )
                .map_err(|cause| peripheral::error(access, false, cause))?
            };
            Ok(if access.lanes == ByteLanes::Upper {
                (value as u16) << 8
            } else {
                value as u16
            })
        })())
    }
    pub(super) fn write_x32_save(
        &mut self,
        access: BusAccess,
        value: u16,
    ) -> Option<Result<(), BusError>> {
        let model = self.x32.as_ref()?;
        let owner = model.parallel_owner()?;
        let clock = owner.serial_clock(self.now.get(), self.region.master_hz());
        let mut request = peripheral::request(access, Some(value));
        let time = (0xa130f0..=0xa130ff).contains(&request.address);
        let route = if time {
            None
        } else {
            Some(model.parallel_main_offset(request.address, request.width)?)
        };
        Some((|| {
            self.preflight_x32_save(access, Some(value)).unwrap()?;
            let save = self.cartridge.save.as_mut().unwrap();
            if time {
                if save.x32_parallel_control(request.write.unwrap() as u8) {
                    return Ok(());
                }
                return Err(peripheral::error(
                    access,
                    true,
                    crate::x32::BusError::CartridgeSaveUnavailable(request.address),
                ));
            }
            request.address = route
                .unwrap()
                .map_err(|cause| peripheral::error(access, true, cause))?;
            cartridge_save::write_at(save, &self.cartridge.bytes, request, clock)
                .map_err(|cause| peripheral::error(access, true, cause))
        })())
    }
    pub(super) fn peek_x32_save(&self, address: u32) -> Option<Option<u8>> {
        let access = BusAccess {
            logical_address: address,
            bus_address: address & !1,
            function_code: zeff_m68k::bus::FunctionCode::SupervisorData,
            kind: AccessKind::Data,
            lanes: if address & 1 == 0 {
                ByteLanes::Upper
            } else {
                ByteLanes::Lower
            },
        };
        self.read_x32_save(access).map(|result| {
            result.ok().map(|value| {
                if address & 1 == 0 {
                    (value >> 8) as u8
                } else {
                    value as u8
                }
            })
        })
    }
}
