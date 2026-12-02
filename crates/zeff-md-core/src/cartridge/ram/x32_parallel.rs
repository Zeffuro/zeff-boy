use super::*;

const STATE_TAG: u32 = 0x5833_3250;

pub(super) fn geometry(rom: &[u8]) -> Option<OddSaveLayout> {
    if rom.get(0x100..0x110) != Some(b"SEGA 32X        ") {
        return None;
    }
    let declaration = rom.get(HEADER_START..HEADER_START + 12)?;
    if declaration[..4] != DECLARATION_PREFIX || declaration[4..8] != (SAVE_START + 1).to_be_bytes()
    {
        return None;
    }
    let end = u32::from_be_bytes(declaration[8..12].try_into().ok()?);
    let layout = match end {
        0x20_03ff => OddSaveLayout::X32Parallel512,
        0x20_ffff => OddSaveLayout::X32ParallelKiB32,
        _ => return None,
    };
    ((end as usize) < rom.len() && rom.len() <= SWITCHED_SAVE_END as usize).then_some(layout)
}

impl SaveMemory {
    pub(crate) fn new_x32_parallel(rom: &[u8]) -> Result<Self, LoadError> {
        let layout = geometry(rom).ok_or(LoadError::UnsupportedSaveHardware)?;
        Ok(Self {
            layout,
            start: SAVE_START,
            switched: true,
            initially_enabled: false,
            time_latch: false,
            enabled: false,
            write_protected: false,
            bytes: vec![0xff; layout.bytes()].into_boxed_slice(),
            serial: None,
        })
    }

    pub(super) fn x32_parallel(&self) -> bool {
        matches!(
            self.layout,
            OddSaveLayout::X32Parallel512 | OddSaveLayout::X32ParallelKiB32
        )
    }

    pub(crate) fn x32_parallel_geometry(&self) -> Option<(u32, usize)> {
        self.x32_parallel()
            .then_some((self.start, self.layout.bytes()))
    }

    pub(crate) fn x32_parallel_domain(&self, offset: u32) -> bool {
        self.x32_parallel()
            && (SAVE_START..SAVE_START + self.layout.bytes() as u32 * 2).contains(&offset)
    }

    pub(crate) fn x32_parallel_control(&mut self, value: u8) -> bool {
        if !self.x32_parallel() || value > 3 {
            return false;
        }
        self.enabled = value & 1 != 0;
        self.write_protected = self.enabled && value & 2 != 0;
        true
    }

    pub(crate) fn x32_parallel_byte(&self, offset: u32) -> Option<u8> {
        self.x32_parallel_cell(offset)
            .and_then(|cell| self.bytes.get(cell).copied())
    }

    pub(crate) fn x32_parallel_store(&mut self, offset: u32, value: u8) -> bool {
        let Some(cell) = self.x32_parallel_cell(offset).filter(|_| self.enabled) else {
            return false;
        };
        let Some(byte) = self.bytes.get_mut(cell) else {
            return false;
        };
        if !self.write_protected {
            *byte = value;
        }
        true
    }

    fn x32_parallel_cell(&self, offset: u32) -> Option<usize> {
        (self.x32_parallel_domain(offset) && offset & 1 != 0)
            .then(|| ((offset - SAVE_START) / 2) as usize)
    }

    pub(super) fn validate_x32_parallel(&self) -> Result<()> {
        ensure!(
            self.x32_parallel()
                && self.start == SAVE_START
                && self.switched
                && !self.initially_enabled
                && !self.time_latch
                && self.serial.is_none()
                && self.bytes.len() == self.layout.bytes()
                && (!self.write_protected || self.enabled),
            "invalid 32X parallel save mapping"
        );
        Ok(())
    }

    pub(super) fn validate_x32_parallel_rom(&self, rom: &[u8]) -> Result<()> {
        ensure!(
            geometry(rom) == Some(self.layout),
            "32X parallel save profile differs from ROM"
        );
        self.validate_x32_parallel()
    }

    pub(super) fn write_x32_parallel_tag(&self, writer: &mut StateWriter) {
        if self.x32_parallel() {
            writer.write_u32(STATE_TAG);
            writer.write_u32(self.start);
            writer.write_u32(self.layout.bytes() as u32);
        }
    }

    pub(super) fn read_x32_parallel_tag(&self, reader: &mut StateReader<'_>) -> Result<()> {
        if self.x32_parallel() {
            ensure!(
                reader.read_u32()? == STATE_TAG
                    && reader.read_u32()? == self.start
                    && reader.read_u32()? == self.layout.bytes() as u32,
                "32X parallel save state has no matching owner"
            );
        }
        Ok(())
    }
}
