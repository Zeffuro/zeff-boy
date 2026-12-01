use super::*;

fn shape(access: BusAccess) -> (u32, Width) {
    (
        access.bus_address + u32::from(access.lanes == ByteLanes::Lower),
        if access.lanes == ByteLanes::Both {
            Width::Word
        } else {
            Width::Byte
        },
    )
}

impl Bus {
    pub(super) fn preflight_x32_hint(
        &self,
        access: BusAccess,
        write: bool,
    ) -> Option<Result<(), BusError>> {
        let model = self.x32.as_ref()?;
        if !model.has_hint_owner() {
            return None;
        }
        let (address, width) = shape(access);
        if !crate::x32::hint_overlap(address, width) || !model.hint_selected() && !write {
            return None;
        }
        let data = access.kind == AccessKind::Data
            && matches!(
                access.function_code,
                zeff_m68k::bus::FunctionCode::UserData
                    | zeff_m68k::bus::FunctionCode::SupervisorData
            );
        let vector = !write
            && access.kind == AccessKind::Vector
            && access.function_code == zeff_m68k::bus::FunctionCode::SupervisorData
            && model.hint_vector_reads();
        let result = if !(data || vector)
            || (access.logical_address & zeff_m68k::bus::BUS_ADDRESS_MASK) != address
        {
            Err(crate::x32::BusError::HintVectorUnavailable(address))
        } else {
            model.preflight_hint(address, width)
        };
        Some(result.map_err(|cause| peripheral::error(access, write, cause)))
    }
    pub(super) fn read_x32_hint(&self, access: BusAccess) -> Option<Result<u16, BusError>> {
        let checked = self.preflight_x32_hint(access, false)?;
        let (address, width) = shape(access);
        Some(checked.and_then(|()| {
            self.x32
                .as_ref()
                .unwrap()
                .read_hint(address, width)
                .map(|value| value as u16)
                .map_err(|cause| peripheral::error(access, false, cause))
        }))
    }
    pub(super) fn write_x32_hint(
        &mut self,
        access: BusAccess,
        value: u16,
    ) -> Option<Result<(), BusError>> {
        let checked = self.preflight_x32_hint(access, true)?;
        let (address, width) = shape(access);
        Some(checked.and_then(|()| {
            self.x32
                .as_mut()
                .unwrap()
                .write_hint(address, width, u32::from(value))
                .map_err(|cause| peripheral::error(access, true, cause))
        }))
    }
}
