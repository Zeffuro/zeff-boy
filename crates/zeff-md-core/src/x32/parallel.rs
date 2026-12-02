use super::*;
use zeff_sh2::bus::{AccessKind, Request};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParallelSaveConfig {
    pub unused_dreq: u16,
    pub time_readback: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParallelBootConfig {
    pub main: MainPostReadyConfig,
    pub video: BlankVideoConfig,
    pub save: ParallelSaveConfig,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Owner {
    pub config: ParallelSaveConfig,
    pub geometry: (u32, usize),
    pub serial: Option<SerialSaveConfig>,
    pub rv: bool,
}

impl InstructionModel {
    pub(crate) fn enable_parallel(
        &mut self,
        config: ParallelSaveConfig,
        geometry: (u32, usize),
    ) -> anyhow::Result<()> {
        self.validate_owner()?;
        anyhow::ensure!(
            self.parallel.is_none()
                && self.video.is_some()
                && self.control.as_ref().is_some_and(|c| c.stage == 0),
            "parallel save requires fresh blank MAIN profile"
        );
        anyhow::ensure!(
            config.unused_dreq & !0xffb8 == 0
                && geometry.0 == 0x200000
                && matches!(geometry.1, 512 | 32768),
            "parallel save inputs/geometry"
        );
        let mut digest = Sha256::new();
        digest.update(b"32X external parallel save, quiescent RV, ROM-visible epoch 1");
        digest.update(self.identity);
        digest.update(config.unused_dreq.to_le_bytes());
        digest.update([config.time_readback]);
        digest.update(geometry.0.to_le_bytes());
        digest.update((geometry.1 as u32).to_le_bytes());
        self.identity = digest.finalize().into();
        let binding = u64::from_le_bytes(self.identity[..8].try_into().unwrap()) & !1;
        self.bindings = [binding, binding | 1];
        self.parallel = Some(Owner {
            config,
            geometry,
            serial: None,
            rv: false,
        });
        Ok(())
    }
    pub(crate) fn parallel_owner(&self) -> Option<&Owner> {
        self.parallel.as_ref()
    }
    pub(crate) fn parallel_import_ready(&self) -> bool {
        self.parallel.is_none()
            || self
                .cache
                .as_ref()
                .is_some_and(|caches| caches.iter().all(|cache| !cache.cart_pending()))
    }
    pub(crate) fn validate_parallel_backing(
        &self,
        save: Option<&crate::cartridge::SaveMemory>,
    ) -> anyhow::Result<()> {
        let geometry = save.and_then(save_geometry);
        anyhow::ensure!(
            self.parallel.is_some() == save.is_some()
                && self.parallel.as_ref().map(|owner| owner.geometry) == geometry,
            "parallel save backing mismatch"
        );
        if let (Some(owner), Some(save)) = (&self.parallel, save) {
            anyhow::ensure!(
                owner.serial.is_some() == save.x32_serial_profile(),
                "save protocol differs"
            );
            anyhow::ensure!(
                self.control.as_ref().unwrap().stage != 0
                    || !owner.rv && !save.write_protected && save.enabled == owner.serial.is_some(),
                "initial parallel mapping differs"
            );
            for cache in self.cache.as_ref().unwrap().iter() {
                cache.validate_save_backing(save, owner.rv)?;
            }
        }
        Ok(())
    }
    pub(crate) fn parallel_main_offset(
        &self,
        address: u32,
        width: Width,
    ) -> Option<Result<u32, BusError>> {
        let owner = self.parallel.as_ref()?;
        let control = self.control.as_ref().unwrap();
        let result =
            match address {
                0..=0x3fffff if control.stage == 0 => Ok(address),
                0x100..=0x3fffff if owner.rv => {
                    if rom_window::rv_overlaps_system(address, width) {
                        Err(BusError::CartridgeSaveUnavailable(address))
                    } else {
                        Ok(address)
                    }
                }
                0x100..=0x3fffff => Err(BusError::UnmodeledAddress(address)),
                0x880000..=0x9fffff if control.stage != 0 && owner.rv => {
                    Err(BusError::CartridgeSaveUnavailable(address))
                }
                0x880000..=0x9fffff if control.stage != 0 => Ok(
                    super::rom_window::main_rom_window(control.stage, control.bank, address)?.0
                        as u32,
                ),
                _ => return None,
            };
        Some(result)
    }
    pub(crate) fn preflight_parallel_time(&self, request: Request) -> Result<(), BusError> {
        let owner = self
            .parallel
            .as_ref()
            .ok_or(BusError::CartridgeSaveUnavailable(request.address))?;
        if owner.serial.is_some()
            || request.address != 0xa130f1
            || request.width != Width::Byte
            || request.kind != AccessKind::Data
            || request.write.is_some_and(|value| value > 3 || !owner.rv)
        {
            return Err(BusError::CartridgeSaveUnavailable(request.address));
        }
        Ok(())
    }
    pub(super) fn preflight_parallel_rv(&self, request: Request) -> Option<Result<(), BusError>> {
        let owner = self.parallel.as_ref()?;
        if !matches!(request.address, 0xa15106 | 0xa15107) {
            return None;
        }
        Some((|| {
            let mask = match (request.address, request.width) {
                (0xa15106, Width::Word) => 0xffb8,
                (0xa15107, Width::Byte) => 0xb8,
                _ => return Err(BusError::CartridgeSaveUnavailable(request.address)),
            };
            if request.kind != AccessKind::Data {
                return Err(BusError::CartridgeSaveUnavailable(request.address));
            }
            if let Some(value) = request.write {
                let max = if request.width == Width::Word {
                    65535
                } else {
                    255
                };
                if value > max
                    || value & mask != u32::from(owner.config.unused_dreq) & mask
                    || value & 6 != 0
                {
                    return Err(BusError::CartridgeSaveUnavailable(request.address));
                }
                if value & 1 != 0
                    && !owner.rv
                    && (!self.control.as_ref().unwrap().released() || !self.parallel_import_ready())
                {
                    return Err(BusError::ControlBusy);
                }
            }
            Ok(())
        })())
    }
    pub(super) fn read_parallel_rv(&self, request: Request) -> Option<Result<u32, BusError>> {
        self.preflight_parallel_rv(request).map(|result| {
            result.map(|()| {
                let owner = self.parallel.as_ref().unwrap();
                let value = u32::from(owner.config.unused_dreq) | u32::from(owner.rv);
                if request.width == Width::Byte {
                    value & 255
                } else {
                    value
                }
            })
        })
    }
    pub(super) fn write_parallel_rv(&mut self, request: Request) -> Option<Result<(), BusError>> {
        self.preflight_parallel_rv(request).map(|result| {
            result.map(|()| {
                self.parallel.as_mut().unwrap().rv = request.write.unwrap() & 1 != 0;
            })
        })
    }
}
