use super::*;

const STATE_TAG: u32 = 0x5833_3253;
const DECLARATION: &[u8; 12] = b"RA\xe8\x40\x00\x20\x00\x00\x00\x20\x00\x01";

pub(super) fn detect(rom: &[u8]) -> bool {
    matches!(rom.len(), 0x30_0000 | 0x40_0000)
        && rom.get(0x100..0x110) == Some(b"SEGA 32X        ")
        && rom.get(HEADER_START..HEADER_START + 12) == Some(DECLARATION.as_slice())
}

impl SaveMemory {
    pub(crate) fn new_x32_serial(rom: &[u8]) -> Result<Self, LoadError> {
        if !detect(rom) {
            return Err(LoadError::UnsupportedSaveHardware);
        }
        Ok(Self {
            layout: OddSaveLayout::X32SerialMicrochip24Lc02B,
            start: SAVE_START,
            switched: false,
            initially_enabled: true,
            time_latch: false,
            enabled: true,
            write_protected: false,
            bytes: vec![0xff; 256].into_boxed_slice(),
            serial: Some(Eeprom::new_split_lines()),
        })
    }

    pub(crate) fn x32_serial_profile(&self) -> bool {
        self.layout == OddSaveLayout::X32SerialMicrochip24Lc02B
    }

    pub(crate) fn x32_save_owner(&self) -> bool {
        self.x32_parallel() || self.x32_serial_profile()
    }

    pub(crate) fn x32_save_domain(&self, offset: u32) -> Option<bool> {
        if self.x32_serial_profile() {
            Some(matches!(offset, SAVE_START | 0x20_0001))
        } else if self.x32_parallel() {
            Some(self.x32_parallel_domain(offset))
        } else {
            None
        }
    }

    fn validate_x32_serial(&self) -> Result<()> {
        ensure!(
            self.x32_serial_profile()
                && self.start == SAVE_START
                && !self.switched
                && self.initially_enabled
                && !self.time_latch
                && self.enabled
                && !self.write_protected
                && self.bytes.len() == 256,
            "invalid 32X serial save mapping"
        );
        let serial = self
            .serial
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("32X EEPROM absent"))?;
        ensure!(
            serial.chip_profile() == ChipProfile::Split256,
            "32X EEPROM profile"
        );
        serial.validate_x32_storage(&self.bytes)
    }

    pub(super) fn validate_x32_save(&self) -> Option<Result<()>> {
        if self.x32_serial_profile() {
            Some(self.validate_x32_serial())
        } else if self.x32_parallel() {
            Some(self.validate_x32_parallel())
        } else {
            None
        }
    }

    pub(super) fn validate_x32_save_rom(&self, rom: &[u8]) -> Option<Result<()>> {
        if self.x32_serial_profile() {
            Some(if detect(rom) {
                self.validate_x32_serial()
            } else {
                Err(anyhow::anyhow!("32X serial save profile differs from ROM"))
            })
        } else if self.x32_parallel() {
            Some(self.validate_x32_parallel_rom(rom))
        } else if detect(rom) || x32_parallel::geometry(rom).is_some() {
            Some(Err(anyhow::anyhow!("32X save owner missing")))
        } else {
            None
        }
    }

    pub(crate) fn x32_serial_validate_time(&self, now: u64, master_hz: u64) -> Result<()> {
        self.validate_x32_serial()?;
        ensure!(master_hz != 0, "32X EEPROM clock rate absent");
        self.serial
            .as_ref()
            .unwrap()
            .validate_x32_time(now, master_hz)
    }

    pub(crate) fn x32_serial_preflight_read(
        &self,
        now: u64,
        master_hz: u64,
        unused_upper: u8,
    ) -> Result<()> {
        self.x32_serial_validate_time(now, master_hz)?;
        ensure!(unused_upper & 1 == 0, "32X EEPROM unused read bits");
        Ok(())
    }

    pub(crate) fn x32_serial_read(&self, now: u64, master_hz: u64, unused_upper: u8) -> Result<u8> {
        self.x32_serial_preflight_read(now, master_hz, unused_upper)?;
        Ok(unused_upper | self.serial.as_ref().unwrap().output())
    }

    pub(crate) fn x32_serial_preflight(
        &self,
        offset: u32,
        value: u8,
        now: u64,
        master_hz: u64,
    ) -> Result<()> {
        self.x32_serial_validate_time(now, master_hz)?;
        ensure!(
            matches!(offset, SAVE_START | 0x20_0001),
            "32X EEPROM GPIO address"
        );
        ensure!(
            now.checked_add(master_hz.div_ceil(200)).is_some(),
            "32X EEPROM programming clock overflow"
        );
        let mut serial = self.serial.as_ref().unwrap().clone();
        let mut bytes = self.bytes.clone();
        serial.write_line(value, offset == SAVE_START, now, master_hz, &mut bytes);
        serial.validate_x32_storage(&bytes)?;
        serial.validate_x32_time(now, master_hz)
    }

    pub(crate) fn x32_serial_write(
        &mut self,
        offset: u32,
        value: u8,
        now: u64,
        master_hz: u64,
    ) -> Result<()> {
        self.x32_serial_preflight(offset, value, now, master_hz)?;
        self.serial.as_mut().unwrap().write_line(
            value,
            offset == SAVE_START,
            now,
            master_hz,
            &mut self.bytes,
        );
        Ok(())
    }

    pub(crate) fn x32_serial_preflight_word_zero(
        &self,
        offset: u32,
        value: u16,
        now: u64,
        master_hz: u64,
    ) -> Result<()> {
        self.x32_serial_validate_time(now, master_hz)?;
        ensure!(
            offset == SAVE_START && value == 0,
            "32X EEPROM unsupported Word GPIO"
        );
        let serial = self.serial.as_ref().unwrap();
        ensure!(
            serial.protocol_idle(),
            "32X EEPROM Word GPIO during transaction"
        );
        let mut candidate = serial.clone();
        let mut bytes = self.bytes.clone();
        candidate.write(0, now, master_hz, &mut bytes);
        ensure!(
            candidate.protocol_idle() && bytes == self.bytes,
            "32X EEPROM simultaneous lines leave idle"
        );
        candidate.validate_x32_storage(&bytes)?;
        candidate.validate_x32_time(now, master_hz)
    }

    pub(crate) fn x32_serial_word_zero(
        &mut self,
        offset: u32,
        value: u16,
        now: u64,
        master_hz: u64,
    ) -> Result<()> {
        self.x32_serial_preflight_word_zero(offset, value, now, master_hz)?;
        // The admitted idle update is one simultaneous line transaction.
        self.serial
            .as_mut()
            .unwrap()
            .write(0, now, master_hz, &mut self.bytes);
        Ok(())
    }

    pub(crate) fn x32_serial_import_ready(&self, now: u64) -> bool {
        self.validate_x32_serial().is_ok()
            && self
                .serial
                .as_ref()
                .is_some_and(|serial| serial.protocol_idle() && serial.busy_finished(now))
    }

    pub(super) fn write_x32_serial_tag(&self, writer: &mut StateWriter) {
        if self.x32_serial_profile() {
            writer.write_u32(STATE_TAG);
            writer.write_u32(SAVE_START);
            writer.write_u16(256);
        }
    }

    pub(super) fn read_x32_serial_tag(&self, reader: &mut StateReader<'_>) -> Result<()> {
        if self.x32_serial_profile() {
            ensure!(
                reader.read_u32()? == STATE_TAG
                    && reader.read_u32()? == SAVE_START
                    && reader.read_u16()? == 256,
                "32X serial save state has no matching owner"
            );
        }
        Ok(())
    }
}
