use super::*;
use zeff_m68k::bus::FunctionCode;

fn lane(access: BusAccess) -> (u32, Width) {
    match access.lanes {
        ByteLanes::Both => (access.bus_address, Width::Word),
        ByteLanes::Upper => (access.bus_address, Width::Byte),
        ByteLanes::Lower => (access.bus_address + 1, Width::Byte),
    }
}
fn error(access: BusAccess, direction: Direction, cause: crate::x32::BusError) -> BusError {
    BusError::X32 {
        address: lane(access).0,
        direction,
        cause,
    }
}
impl Bus {
    pub(in crate::hardware::bus) fn read_x32_open_rom(&self, access: BusAccess) -> Option<u16> {
        let model = self.x32.as_ref()?;
        if self.rmw.is_some()
            || access.kind != AccessKind::Data
            || !matches!(
                access.function_code,
                FunctionCode::UserData | FunctionCode::SupervisorData
            )
            || access.bus_address & 1 != 0
        {
            return None;
        }
        let (address, width) = lane(access);
        if access.logical_address & BUS_ADDRESS_MASK != address
            || !model.main_rom_disconnected(address, width)
        {
            return None;
        }
        self.prefetch.sample(access.lanes)
    }

    pub(in crate::hardware) fn x32_mapped_prefetch(&self, access: BusAccess) -> bool {
        if let Some(result) = self.read_x32_hint(access) {
            return result.is_ok();
        }
        if let Some(result) = self.read_x32_save(access) {
            return result.is_ok();
        }
        self.x32
            .as_ref()
            .filter(|model| !model.main_special_address(access.bus_address))
            .and_then(|model| model.read_main_mapping(access.bus_address, Width::Word))
            .is_some_and(|result| result.is_ok())
    }
    pub(super) fn x32_control_write(&self, access: BusAccess, value: Option<u16>) -> bool {
        value.is_some()
            && access.lanes == ByteLanes::Lower
            && matches!(access.bus_address, 0xa15100 | 0xa15104)
            && self
                .x32
                .as_ref()
                .is_some_and(|model| model.has_control_boundary())
    }
    pub(super) fn preflight_x32_mapping(
        &self,
        access: BusAccess,
        value: Option<u16>,
    ) -> Result<(), BusError> {
        if let Some(result) = self.preflight_x32_hint(access, value.is_some()) {
            return result;
        }
        if let Some(result) = self.preflight_x32_save(access, value) {
            return result;
        }
        let Some(model) = &self.x32 else {
            return Ok(());
        };
        let (address, width) = lane(access);
        if self.x32_control_write(access, value) {
            return model
                .preflight_main_control(address, value.unwrap() as u8)
                .map_err(|cause| error(access, Direction::Write, cause));
        }
        if let Some(result) = model.read_main_mapping(address, width) {
            let direction = if value.is_some() {
                Direction::Write
            } else {
                Direction::Read
            };
            result.map_err(|cause| error(access, direction, cause))?;
            if value.is_some() {
                return Err(error(
                    access,
                    direction,
                    crate::x32::BusError::ReadOnly(address),
                ));
            }
        }
        Ok(())
    }
    pub(super) fn read_x32_mapping(&self, access: BusAccess) -> Option<Result<u16, BusError>> {
        if let Some(result) = self.read_x32_hint(access) {
            return Some(result);
        }
        if let Some(result) = self.read_x32_save(access) {
            return Some(result);
        }
        let (address, width) = lane(access);
        Some(
            self.x32
                .as_ref()?
                .read_main_mapping(address, width)?
                .map(|value| {
                    let value = value as u16;
                    if access.lanes == ByteLanes::Upper {
                        value << 8
                    } else {
                        value
                    }
                })
                .map_err(|cause| error(access, Direction::Read, cause)),
        )
    }
    pub(super) fn write_x32_control(
        &mut self,
        access: BusAccess,
        value: u16,
    ) -> Result<(), BusError> {
        self.x32
            .as_mut()
            .unwrap()
            .write_main_control(lane(access).0, value as u8)
            .map_err(|cause| error(access, Direction::Write, cause))
    }
}
