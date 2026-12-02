use super::{BusError, memory};
use crate::cartridge::SaveMemory;
use zeff_sh2::bus::{AccessKind, Request, Width};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SerialClock {
    pub now: u64,
    pub master_hz: u64,
    pub unused_upper: u8,
}

pub(crate) struct SaveView<'a> {
    pub rv: bool,
    pub save: &'a mut SaveMemory,
}

pub(crate) fn cart_offset(request: Request) -> Option<u32> {
    if request.address >= 0x40000000 {
        return None;
    }
    (request.address & !0x20000000)
        .checked_sub(0x02000000)
        .filter(|offset| *offset < 0x400000)
}

pub(crate) fn preflight_shape(
    save: &SaveMemory,
    rom: &[u8],
    request: Request,
) -> Result<(), BusError> {
    let geometry = geometry(save).ok_or(BusError::CartridgeSaveUnavailable(request.address))?;
    preflight_geometry(geometry, rom, request)
}

pub(crate) fn geometry(save: &SaveMemory) -> Option<(u32, usize)> {
    if save.x32_serial_profile() {
        Some((0x200000, 256))
    } else {
        save.x32_parallel_geometry()
    }
}

pub(crate) fn preflight_geometry(
    (start, cells): (u32, usize),
    rom: &[u8],
    request: Request,
) -> Result<(), BusError> {
    let offset = request.address;
    if start != 0x200000 || !matches!(cells, 256 | 512 | 32768) {
        return Err(BusError::CartridgeSaveUnavailable(offset));
    }
    if !offset.is_multiple_of(request.width.bytes()) {
        return Err(BusError::Misaligned(offset));
    }
    if offset
        .checked_add(request.width.bytes())
        .is_none_or(|end| end > 0x400000 || end as usize > rom.len())
    {
        return Err(BusError::UnmodeledAddress(offset));
    }
    if request.write.is_some()
        && !(request.width == Width::Byte
            && request.kind == AccessKind::Data
            && odd_cell((start, cells), offset))
    {
        return Err(BusError::ReadOnly(offset));
    }
    Ok(())
}

pub(crate) fn preflight(save: &SaveMemory, rom: &[u8], request: Request) -> Result<(), BusError> {
    let (start, _) = save
        .x32_parallel_geometry()
        .ok_or(BusError::CartridgeSaveUnavailable(request.address))?;
    preflight_shape(save, rom, request)?;
    if save.enabled && request.address >= start {
        if request.width != Width::Byte
            || request.kind != AccessKind::Data
            || save.x32_parallel_byte(request.address).is_none()
        {
            return Err(BusError::CartridgeSaveUnavailable(request.address));
        }
    } else if request.write.is_some() {
        return Err(BusError::ReadOnly(request.address));
    }
    Ok(())
}

pub(crate) fn read(save: &SaveMemory, rom: &[u8], request: Request) -> Result<u32, BusError> {
    preflight(save, rom, request)?;
    if request.write.is_some() {
        return Err(BusError::InvalidContinuation);
    }
    if save.enabled
        && let Some(value) = save.x32_parallel_byte(request.address)
    {
        return Ok(u32::from(value));
    }
    Ok(memory::read(rom, request.address as usize, request.width))
}

pub(crate) fn write(save: &mut SaveMemory, rom: &[u8], request: Request) -> Result<(), BusError> {
    preflight(save, rom, request)?;
    let value = request.write.ok_or(BusError::InvalidContinuation)?;
    if !save.x32_parallel_store(request.address, value as u8) {
        return Err(BusError::CartridgeSaveUnavailable(request.address));
    }
    Ok(())
}

pub(crate) fn odd_cell((start, cells): (u32, usize), offset: u32) -> bool {
    cells != 256
        && offset & 1 != 0
        && offset
            .checked_sub(start)
            .is_some_and(|delta| u64::from(delta) / 2 < cells as u64)
}

pub(crate) fn preflight_sh2(
    save: &SaveMemory,
    rom: &[u8],
    request: Request,
) -> Result<(), BusError> {
    if save.x32_serial_profile() {
        preflight_shape(save, rom, request)
    } else {
        preflight(save, rom, request)
    }
}

pub(crate) fn read_sh2(save: &SaveMemory, rom: &[u8], request: Request) -> Result<u32, BusError> {
    if !save.x32_serial_profile() {
        return read(save, rom, request);
    }
    preflight_sh2(save, rom, request)?;
    Ok(memory::read(rom, request.address as usize, request.width))
}

pub(crate) fn write_sh2(
    save: &mut SaveMemory,
    rom: &[u8],
    request: Request,
) -> Result<(), BusError> {
    if save.x32_serial_profile() {
        preflight_sh2(save, rom, request)?;
        Err(BusError::InvalidContinuation)
    } else {
        write(save, rom, request)
    }
}

fn preflight_main_serial_shape(rom: &[u8], request: Request) -> Result<(), BusError> {
    preflight_geometry(
        (0x200000, 256),
        rom,
        Request {
            write: None,
            ..request
        },
    )?;
    let offset = request.address;
    if offset < 0x200002 && offset + request.width.bytes() > 0x200000 {
        return if request.kind == AccessKind::Data
            && matches!(
                (offset, request.width, request.write),
                (0x200000 | 0x200001, Width::Byte, Some(_))
                    | (0x200001, Width::Byte, None)
                    | (0x200000, Width::Word, Some(0))
            ) {
            Ok(())
        } else {
            Err(BusError::CartridgeSaveUnavailable(offset))
        };
    }
    if request.write.is_some() {
        return Err(BusError::ReadOnly(offset));
    }
    Ok(())
}

pub(crate) fn preflight_at(
    save: &SaveMemory,
    rom: &[u8],
    request: Request,
    clock: Option<SerialClock>,
) -> Result<(), BusError> {
    if !save.x32_serial_profile() {
        return if clock.is_none() {
            preflight(save, rom, request)
        } else {
            Err(BusError::CartridgeSaveUnavailable(request.address))
        };
    }
    preflight_main_serial_shape(rom, request)?;
    let clock = clock.ok_or(BusError::CartridgeSaveUnavailable(request.address))?;
    let fault = |_| BusError::CartridgeSaveUnavailable(request.address);
    save.x32_serial_preflight_read(clock.now, clock.master_hz, clock.unused_upper)
        .map_err(fault)?;
    match (request.address, request.width, request.write) {
        (0x200000 | 0x200001, Width::Byte, Some(value)) => save
            .x32_serial_preflight(request.address, value as u8, clock.now, clock.master_hz)
            .map_err(fault),
        (0x200000, Width::Word, Some(0)) => save
            .x32_serial_preflight_word_zero(request.address, 0, clock.now, clock.master_hz)
            .map_err(fault),
        _ => Ok(()),
    }
}

pub(crate) fn read_at(
    save: &SaveMemory,
    rom: &[u8],
    request: Request,
    clock: Option<SerialClock>,
) -> Result<u32, BusError> {
    preflight_at(save, rom, request, clock)?;
    if !save.x32_serial_profile() {
        return read(save, rom, request);
    }
    if request.write.is_some() {
        return Err(BusError::InvalidContinuation);
    }
    if request.address == 0x200001 {
        let clock = clock.unwrap();
        return save
            .x32_serial_read(clock.now, clock.master_hz, clock.unused_upper)
            .map(u32::from)
            .map_err(|_| BusError::CartridgeSaveUnavailable(request.address));
    }
    Ok(memory::read(rom, request.address as usize, request.width))
}

pub(crate) fn write_at(
    save: &mut SaveMemory,
    rom: &[u8],
    request: Request,
    clock: Option<SerialClock>,
) -> Result<(), BusError> {
    preflight_at(save, rom, request, clock)?;
    if !save.x32_serial_profile() {
        return write(save, rom, request);
    }
    let value = request.write.ok_or(BusError::InvalidContinuation)?;
    let clock = clock.unwrap();
    let result = if request.width == Width::Word {
        save.x32_serial_word_zero(request.address, value as u16, clock.now, clock.master_hz)
    } else {
        save.x32_serial_write(request.address, value as u8, clock.now, clock.master_hz)
    };
    result.map_err(|_| BusError::CartridgeSaveUnavailable(request.address))
}
