use super::*;
use zeff_sh2::bus::{AccessKind as Kind, Request};
pub(super) fn request(access: BusAccess, value: Option<u16>) -> Request {
    let (address, width, value) = match access.lanes {
        ByteLanes::Both => (access.bus_address, Width::Word, value.map(u32::from)),
        ByteLanes::Upper => (
            access.bus_address,
            Width::Byte,
            value.map(|value| u32::from(value >> 8)),
        ),
        ByteLanes::Lower => (
            access.bus_address + 1,
            Width::Byte,
            value.map(|value| u32::from(value & 255)),
        ),
    };
    Request {
        address,
        width,
        write: value,
        kind: if access.kind == AccessKind::Data {
            Kind::Data
        } else {
            Kind::Fetch
        },
    }
}
pub(super) fn error(access: BusAccess, write: bool, cause: crate::x32::BusError) -> BusError {
    BusError::X32 {
        address: request(access, None).address,
        direction: if write {
            Direction::Write
        } else {
            Direction::Read
        },
        cause,
    }
}
impl Bus {
    pub(super) fn preflight_x32_peripheral(
        &self,
        access: BusAccess,
        value: Option<u16>,
    ) -> Option<Result<(), BusError>> {
        let model = self.x32.as_ref()?;
        let request = request(access, value);
        if !model.main_special_address(request.address) {
            return None;
        }
        if model.irq_main_address(request.address)
            && (!matches!(
                access.function_code,
                zeff_m68k::bus::FunctionCode::UserData
                    | zeff_m68k::bus::FunctionCode::SupervisorData
            ) || access.logical_address & zeff_m68k::bus::BUS_ADDRESS_MASK != request.address)
        {
            return Some(Err(error(
                access,
                value.is_some(),
                crate::x32::BusError::InterruptUnavailable,
            )));
        }
        Some(
            model
                .preflight_main_special(request)
                .map_err(|cause| error(access, value.is_some(), cause)),
        )
    }
    pub(super) fn write_x32_peripheral(
        &mut self,
        access: BusAccess,
        value: u16,
    ) -> Option<Result<(), BusError>> {
        let request = request(access, Some(value));
        if !self.x32.as_ref()?.main_special_address(request.address) {
            return None;
        }
        Some(
            self.x32
                .as_mut()
                .unwrap()
                .write_main_special(request)
                .map_err(|cause| error(access, true, cause)),
        )
    }
}
