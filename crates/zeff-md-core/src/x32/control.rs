use super::*;
use zeff_sh2::bus::{AccessKind, Request, Width};

mod port;
mod state;
pub(super) use port::Port;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Control {
    pub(super) vector: Arc<[u8]>,
    pub(super) unused: u8,
    pub(super) stage: u8,
    pub(super) bank: u8,
    pub(super) active: [bool; 2],
    pub(super) pending_register: [bool; 2],
}

impl Control {
    pub(super) fn new(vector: Vec<u8>, unused: u8) -> anyhow::Result<Self> {
        anyhow::ensure!(vector.len() == 256, "vector ROM span");
        anyhow::ensure!(
            unused & !0x7c == 0,
            "external readback overlaps defined fields"
        );
        Ok(Self {
            vector: vector.into(),
            unused,
            stage: 0,
            bank: 0,
            active: [false; 2],
            pending_register: [false; 2],
        })
    }
    fn enabled(&self) -> bool {
        self.stage != 0
    }
    pub(in crate::x32) fn released(&self) -> bool {
        self.stage == 3
    }
    pub(super) fn reset_boundary(&mut self) {
        self.stage = 0;
        self.bank = 0;
        self.active = [false; 2];
        self.pending_register = [false; 2];
    }
    fn upper(&self) -> u32 {
        u32::from(self.unused | if self.enabled() { 2 } else { 0 })
    }
    pub(in crate::x32) fn owns_register(&self, processor: usize) -> bool {
        self.pending_register[processor]
    }
    fn upper_request(request: Request) -> bool {
        request.address == 0x20004000
            && request.width == Width::Byte
            && request.kind == AccessKind::Data
            && request.write.is_none()
    }
    fn communication_long(request: Request) -> Option<usize> {
        (request.kind == AccessKind::Data
            && request.width == Width::Long
            && (0x20004020..=0x2000402c).contains(&request.address)
            && request.address.is_multiple_of(4))
        .then_some((request.address.wrapping_sub(0x20004020)) as usize)
    }
    fn register_request(request: Request) -> bool {
        Self::upper_request(request) || Self::communication_long(request).is_some()
    }
    pub(super) fn read_map(
        &self,
        rom: &[u8],
        address: u32,
        width: Width,
    ) -> Option<Result<u32, BusError>> {
        let count = width.bytes() as usize;
        if (0xa130ec..0xa130f0).contains(&address) {
            let offset = (address - 0xa130ec) as usize;
            return Some(
                b"MARS"
                    .get(offset..offset + count)
                    .map(|bytes| memory::read(bytes, 0, width))
                    .ok_or(BusError::UnmodeledAddress(address)),
            );
        }
        if !self.enabled() {
            return None;
        }
        let (bytes, offset) = match address {
            0..=0xff => (&self.vector[..], address as usize),
            0x100..=0x3fffff | 0x840000..=0x87ffff => {
                return Some(Err(BusError::UnmodeledAddress(address)));
            }
            0x880000..=0x9fffff => {
                let (offset, remaining) =
                    super::rom_window::main_rom_window(self.stage, self.bank, address)?;
                return Some(if count <= remaining {
                    rom.get(offset..offset + count)
                        .map(|bytes| memory::read(bytes, 0, width))
                        .ok_or(BusError::UnmodeledAddress(address))
                } else {
                    Err(BusError::UnmodeledAddress(address))
                });
            }
            _ => return None,
        };
        Some(
            bytes
                .get(offset..offset + count)
                .map(|data| memory::read(data, 0, width))
                .ok_or(BusError::UnmodeledAddress(address)),
        )
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(super) use tests::contract;
