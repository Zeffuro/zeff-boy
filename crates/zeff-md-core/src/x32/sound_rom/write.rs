use super::*;
use zeff_sh2::bus::{AccessKind, Request};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SoundWrite {
    Communication { offset: u8, value: u8 },
    Command { lane: u8, value: u8 },
}

impl SoundWrite {
    pub(crate) fn address(self) -> u32 {
        match self {
            Self::Communication { offset, .. } => 0xa15120 + u32::from(offset),
            Self::Command { lane, .. } => 0xa15102 + u32::from(lane),
        }
    }
    pub(crate) fn value(self) -> u8 {
        match self {
            Self::Communication { value, .. } | Self::Command { value, .. } => value,
        }
    }
    fn request(self) -> Request {
        Request {
            address: self.address(),
            width: Width::Byte,
            kind: AccessKind::Data,
            write: Some(u32::from(self.value())),
        }
    }
    pub(crate) fn write_state(self, writer: &mut StateWriter) {
        let (kind, lane, value) = match self {
            Self::Communication { offset, value } => (1, offset, value),
            Self::Command { lane, value } => (2, lane, value),
        };
        writer.write_u8(kind);
        writer.write_u8(lane);
        writer.write_u8(value);
    }
    pub(crate) fn read_state(reader: &mut StateReader<'_>) -> anyhow::Result<Self> {
        let kind = reader.read_u8()?;
        let lane = reader.read_u8()?;
        let value = reader.read_u8()?;
        Ok(match kind {
            1 if lane < 16 => Self::Communication {
                offset: lane,
                value,
            },
            2 if lane < 2 => Self::Command { lane, value },
            _ => anyhow::bail!("SOUND write target"),
        })
    }
}

impl SoundRomMap {
    pub(crate) fn capture_write(mut self) -> Self {
        self.readback = Readback::None;
        self
    }
    pub(crate) fn write_target(
        self,
        cartridge: &Cartridge,
        address: u32,
        value: u8,
    ) -> Option<SoundWrite> {
        if self.validate(cartridge).is_err() || self.stage != 3 || self.rv && self.save_kind != 0 {
            return None;
        }
        match address {
            0xa15120..=0xa1512f => Some(SoundWrite::Communication {
                offset: (address - 0xa15120) as u8,
                value,
            }),
            0xa15102..=0xa15103 => Some(SoundWrite::Command {
                lane: (address - 0xa15102) as u8,
                value,
            }),
            _ => None,
        }
    }
}

impl InstructionModel {
    pub(crate) fn preflight_sound_write(
        &self,
        cartridge: &Cartridge,
        write: SoundWrite,
    ) -> Result<(), BusError> {
        let map = self
            .sound_rom_map(cartridge)
            .ok_or(BusError::UnmodeledAddress(write.address()))?;
        if !self.processors_released()
            || map.write_target(cartridge, write.address(), write.value()) != Some(write)
        {
            return Err(BusError::UnmodeledAddress(write.address()));
        }
        match write {
            SoundWrite::Communication { .. } => {
                memory::communication_offset(write.address(), Width::Byte, 0xa15120).map(|_| ())
            }
            SoundWrite::Command { .. } => self.preflight_main_special(write.request()),
        }
    }
    pub(crate) fn publish_sound_write(
        &mut self,
        cartridge: &Cartridge,
        write: SoundWrite,
    ) -> Result<(), BusError> {
        self.preflight_sound_write(cartridge, write)?;
        match write {
            SoundWrite::Communication { .. } => self.write_main_communication(
                write.address(),
                Width::Byte,
                u32::from(write.value()),
            ),
            SoundWrite::Command { .. } => self.write_main_special(write.request()),
        }
    }
}
