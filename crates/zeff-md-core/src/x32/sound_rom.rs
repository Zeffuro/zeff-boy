use super::*;
mod readback;
pub(super) mod write;
use crate::cartridge::Cartridge;
use readback::Readback;
use zeff_emu_common::save_state::{StateReader, StateWriter};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SoundRomMap {
    pub stage: u8,
    pub bank: u8,
    pub rv: bool,
    pub save_kind: u8,
    pub save_enabled: bool,
    pub readback: Readback,
}

impl SoundRomMap {
    fn save_shape(cartridge: &Cartridge) -> Option<(u8, bool)> {
        match &cartridge.save {
            None => Some((0, false)),
            Some(save) if save.x32_serial_profile() => Some((3, true)),
            Some(save) => match save.x32_parallel_geometry() {
                Some((0x200000, 512)) => Some((1, save.enabled)),
                Some((0x200000, 32768)) => Some((2, save.enabled)),
                _ => None,
            },
        }
    }
    pub(crate) fn validate(self, cartridge: &Cartridge) -> anyhow::Result<()> {
        anyhow::ensure!(
            matches!(self.stage, 0 | 1 | 3) && self.bank < 4,
            "SOUND MAIN selectors"
        );
        let (kind, _) = Self::save_shape(cartridge)
            .ok_or_else(|| anyhow::anyhow!("SOUND cartridge protocol"))?;
        anyhow::ensure!(self.save_kind == kind, "SOUND save profile differs");
        anyhow::ensure!(
            match kind {
                0 => !self.save_enabled && (!self.rv || self.stage != 0),
                1 | 2 => true,
                3 => self.save_enabled,
                _ => false,
            },
            "SOUND save selection"
        );
        Ok(())
    }
    pub(crate) fn read(self, cartridge: &Cartridge, address: u32) -> Result<u8, BusError> {
        self.validate(cartridge)
            .map_err(|_| BusError::CartridgeSaveUnavailable(address))?;
        if self.rv && self.save_kind != 0 {
            return Err(BusError::CartridgeSaveUnavailable(address));
        }
        if let Some(value) = self.readback.read(self.stage, address) {
            return value;
        }
        if self.rv {
            return Err(BusError::CartridgeSaveUnavailable(address));
        }
        let (offset, _) = rom_window::main_rom_window(self.stage, self.bank, address)
            .ok_or(BusError::UnmodeledAddress(address))?;
        if self.save_enabled && matches!(self.save_kind, 1 | 2) && offset >= 0x200000
            || self.save_kind == 3 && matches!(offset, 0x200000 | 0x200001)
        {
            return Err(BusError::CartridgeSaveUnavailable(address));
        }
        cartridge
            .bytes
            .get(offset)
            .copied()
            .ok_or(BusError::UnmodeledAddress(address))
    }
    pub(crate) fn write_state(self, writer: &mut StateWriter) {
        writer.write_u8(self.stage);
        writer.write_u8(self.bank);
        writer.write_bool(self.rv);
        writer.write_u8(self.save_kind);
        writer.write_bool(self.save_enabled);
    }
    pub(crate) fn read_state(reader: &mut StateReader<'_>) -> anyhow::Result<Self> {
        Ok(Self {
            stage: reader.read_u8()?,
            bank: reader.read_u8()?,
            rv: reader.read_bool()?,
            save_kind: reader.read_u8()?,
            save_enabled: reader.read_bool()?,
            readback: Readback::None,
        })
    }
}

impl InstructionModel {
    pub(crate) fn enable_mapped_sound_rom(&mut self) -> anyhow::Result<()> {
        self.validate_owner()?;
        let mut reset = Cpu::default();
        reset.begin_reset(ResetKind::PowerOn).unwrap();
        anyhow::ensure!(
            !self.mapped_sound_rom
                && self.main.is_some()
                && self
                    .control
                    .as_ref()
                    .is_some_and(|control| control.stage == 0)
                && self.cpus == [reset.clone(), reset]
                && self.pending == [None; 2]
                && self.cache.as_ref().is_some_and(|caches| caches
                    .iter()
                    .all(|cache| cache == &cache::Cache::default())),
            "mapped SOUND requires fresh held MAIN/cache owners"
        );
        let mut digest = Sha256::new();
        digest.update(b"32X FUNCTIONAL mapped MAIN immutable ROM SOUND, local single3T read, captured selectors and deadline resampling 1");
        digest.update(self.identity);
        self.identity = digest.finalize().into();
        let binding = u64::from_le_bytes(self.identity[..8].try_into().unwrap()) & !1;
        self.bindings = [binding, binding | 1];
        self.mapped_sound_rom = true;
        Ok(())
    }
    pub(crate) fn has_mapped_sound_rom(&self) -> bool {
        self.mapped_sound_rom
    }
    pub(crate) fn sound_rom_map(&self, cartridge: &Cartridge) -> Option<SoundRomMap> {
        if !self.mapped_sound_rom {
            return None;
        }
        let control = self.control.as_ref()?;
        let (save_kind, save_enabled) = SoundRomMap::save_shape(cartridge)?;
        Some(SoundRomMap {
            stage: control.stage,
            bank: control.bank,
            rv: self.rom_rv() || self.parallel.as_ref().is_some_and(|owner| owner.rv),
            save_kind,
            save_enabled,
            readback: Readback::Source {
                boot: control.vector.as_ref().try_into().ok()?,
                command: self.interrupts.as_ref().and_then(|controller| {
                    let mut reader = (**controller).clone();
                    reader
                        .access_command(zeff_sh2::bus::Request {
                            address: 0xa15102,
                            width: Width::Word,
                            kind: zeff_sh2::bus::AccessKind::Data,
                            write: None,
                        })
                        .ok()
                        .map(|value| value as u16)
                }),
            },
        })
    }
}
