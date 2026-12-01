use super::*;
mod cartridge;
mod hint;
mod interrupt;
mod main;
mod mapped_sound;
mod parallel;
mod post_instruction;
mod sdram_write;
mod serial;
mod video;
use crate::x32::{InstructionModel, Processor, ServiceError};
use anyhow::{Result, ensure};
use zeff_emu_common::save_state::{StateReader, StateWriter};

impl Emulator {
    // Communication-only composition; SH2 service remains explicitly caller-granted.
    pub fn new_synthetic_x32(
        rom: Vec<u8>,
        config: LoadConfig,
        model: InstructionModel,
    ) -> Result<Self> {
        ensure!(
            !config.concurrent_sound,
            "32X bridge requires inactive SOUND scheduling"
        );
        let mut machine = Self::new(rom, config).map_err(|error| anyhow::anyhow!("{error:?}"))?;
        machine.bus.x32 = Some(Box::new(model));
        machine.validate_x32_state()?;
        Ok(machine)
    }

    pub fn new_synthetic_x32_cartridge(
        rom: Vec<u8>,
        config: LoadConfig,
        model: InstructionModel,
    ) -> Result<Self> {
        let mut machine = Self::new_synthetic_x32(rom, config, model)?;
        machine
            .bus
            .x32
            .as_mut()
            .unwrap()
            .bind_cartridge(std::sync::Arc::clone(&machine.bus.cartridge.bytes))?;
        machine.validate_x32_state()?;
        Ok(machine)
    }

    pub fn new_synthetic_x32_cached(
        rom: Vec<u8>,
        config: LoadConfig,
        model: InstructionModel,
    ) -> Result<Self> {
        let mut machine = Self::new_synthetic_x32_cartridge(rom, config, model)?;
        machine.bus.x32.as_mut().unwrap().enable_cache()?;
        machine.validate_x32_state()?;
        Ok(machine)
    }

    pub fn new_synthetic_x32_initialization(
        rom: Vec<u8>,
        config: LoadConfig,
        model: InstructionModel,
    ) -> Result<Self> {
        let mut machine = Self::new_synthetic_x32_cached(rom, config, model)?;
        machine.bus.x32.as_mut().unwrap().enable_initialization()?;
        machine.validate_x32_state()?;
        Ok(machine)
    }
    // Post-readiness diagnostic boundary; undefined response bits are supplied externally.
    pub fn new_synthetic_x32_control_boundary(
        rom: Vec<u8>,
        config: LoadConfig,
        model: InstructionModel,
        vector: Vec<u8>,
        unused_sh2_upper: u8,
    ) -> Result<Self> {
        let mut machine = Self::new_synthetic_x32_initialization(rom, config, model)?;
        machine
            .bus
            .x32
            .as_mut()
            .unwrap()
            .enable_control_boundary(vector, unused_sh2_upper)?;
        machine.validate_x32_state()?;
        Ok(machine)
    }
    pub fn new_synthetic_x32_startup(
        rom: Vec<u8>,
        config: LoadConfig,
        model: InstructionModel,
        vector: Vec<u8>,
        unused_sh2_upper: u8,
        policy: crate::x32::StartupPolicy,
    ) -> Result<Self> {
        let mut machine =
            Self::new_synthetic_x32_control_boundary(rom, config, model, vector, unused_sh2_upper)?;
        machine
            .bus
            .x32
            .as_mut()
            .unwrap()
            .enable_startup_boundary(policy)?;
        machine.validate_x32_state()?;
        Ok(machine)
    }
    pub fn new_synthetic_x32_pwm(
        rom: Vec<u8>,
        config: LoadConfig,
        model: InstructionModel,
        vector: Vec<u8>,
        unused_sh2_upper: u8,
        policy: crate::x32::PwmStartupConfig,
    ) -> Result<Self> {
        let mut machine = Self::new_synthetic_x32_startup(
            rom,
            config,
            model,
            vector,
            unused_sh2_upper,
            policy.timers,
        )?;
        machine
            .bus
            .x32
            .as_mut()
            .unwrap()
            .enable_pwm_boundary(policy.pwm)?;
        machine.validate_x32_state()?;
        Ok(machine)
    }
    pub fn advance_synthetic_x32_clocks(&mut self, clocks: u64) -> Result<()> {
        self.bus
            .x32
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("32X owner absent"))?
            .advance_initialization_clocks(clocks)
    }
    pub fn synthetic_x32(&self) -> Option<&InstructionModel> {
        self.bus.x32.as_deref()
    }

    pub fn advance_synthetic_x32(
        &mut self,
        processor: Processor,
        granted: bool,
    ) -> Result<zeff_sh2::Step, ServiceError> {
        let model = self.bus.x32.as_mut().ok_or(ServiceError::Absent)?;
        let save = if model.parallel_owner().is_some() {
            self.bus.cartridge.save.as_mut()
        } else {
            None
        };
        let clock = model
            .parallel_owner()
            .and_then(|owner| owner.serial_clock(self.bus.now.get(), self.bus.region.master_hz()));
        model.advance_with_save(processor, granted, save, clock)
    }

    pub(super) fn validate_x32_state(&self) -> Result<()> {
        self.validate_post_instruction_clock()?;
        self.bus.validate_x32_composition()?;
        self.validate_x32_main_composition()?;
        Ok(())
    }

    pub(super) fn write_x32_state(&self, writer: &mut StateWriter) -> Result<()> {
        if let Some(model) = &self.bus.x32 {
            writer.write_bytes(b"ZMDX32C1");
            writer.write_vec(&model.encode_state()?);
        }
        Ok(())
    }

    pub(super) fn read_x32_state(&mut self, reader: &mut StateReader<'_>) -> Result<()> {
        if let Some(model) = &mut self.bus.x32 {
            let mut tag = [0; 8];
            reader.read_exact(&mut tag)?;
            ensure!(
                &tag == b"ZMDX32C1",
                "missing 32X communication bridge state"
            );
            model.decode_state(reader.read_slice(1024 * 1024)?)?;
        }
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod tests;
