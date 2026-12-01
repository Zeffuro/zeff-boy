use super::*;

impl Bus {
    pub(crate) fn x32_sound_rom_map(&self) -> Option<crate::x32::SoundRomMap> {
        self.x32.as_ref()?.sound_rom_map(&self.cartridge)
    }
}
