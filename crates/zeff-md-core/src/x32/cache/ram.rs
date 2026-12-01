use super::*;
use crate::x32::BusError;
use std::sync::Arc;

mod state;
pub(in crate::x32) use state::{read_ram_state, write_ram_state};

const BASE: u32 = 0xc0000000;
const BYTES: usize = 2048;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Ram {
    data: [u8; BYTES],
    known: [u8; BYTES / 8],
}

impl Default for Ram {
    fn default() -> Self {
        Self {
            data: [0; BYTES],
            known: [0; BYTES / 8],
        }
    }
}

impl Ram {
    fn known(&self, offset: usize) -> bool {
        self.known[offset / 8] & (1 << (offset % 8)) != 0
    }
    fn write(&mut self, offset: usize, bytes: &[u8]) {
        self.data[offset..offset + bytes.len()].copy_from_slice(bytes);
        for at in offset..offset + bytes.len() {
            self.known[at / 8] |= 1 << (at % 8);
        }
    }
}

pub(super) fn owns(address: u32) -> bool {
    (BASE..BASE + BYTES as u32).contains(&address)
}

impl Cache {
    pub(super) fn ram_access(&mut self, request: Request) -> Result<u32, BusError> {
        let address = request.address;
        if !address.is_multiple_of(request.width.bytes()) {
            return Err(BusError::Misaligned(address));
        }
        if !matches!(request.kind, AccessKind::Data | AccessKind::Stack)
            && !(request.kind == AccessKind::Fetch
                && request.width == Width::Word
                && request.write.is_none())
        {
            return Err(BusError::UnmodeledAddress(address));
        }
        let offset = (address - BASE) as usize;
        let count = request.width.bytes() as usize;
        if offset + count > BYTES
            || !self.known
            || self.ccr & 8 == 0
            || self
                .sets
                .iter()
                .any(|set| set.lines[..2].iter().any(Option::is_some))
        {
            return Err(BusError::UnmodeledAddress(address));
        }
        if let Some(value) = request.write {
            let encoded = value.to_be_bytes();
            let ram = self.ram.get_or_insert_with(|| Arc::new(Ram::default()));
            Arc::make_mut(ram).write(offset, &encoded[4 - count..]);
            Ok(0)
        } else {
            let Some(ram) = &self.ram else {
                return Err(BusError::UnmodeledAddress(address));
            };
            if let Some(at) = (offset..offset + count).find(|at| !ram.known(*at)) {
                return Err(BusError::CacheRamUninitialized(BASE + at as u32));
            }
            Ok(memory::read(&ram.data, offset, request.width))
        }
    }

    pub(super) fn sync_ram_line(&mut self, way: usize, set: usize, data: [u8; 16]) {
        if way < 2
            && let Some(ram) = &mut self.ram
        {
            Arc::make_mut(ram).write(way * 1024 + set * 16, &data);
        }
    }
}
