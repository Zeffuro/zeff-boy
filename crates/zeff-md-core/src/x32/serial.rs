use super::*;
use crate::cartridge::SaveMemory;
use cartridge_save::SerialClock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SerialSavePolicy {
    FunctionalMainGpioSh2RomWriteEnabledFiveMsRetainedReset,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SerialSaveConfig {
    pub unused_dreq: u16,
    pub unused_sda: u8,
    pub policy: SerialSavePolicy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SerialBootConfig {
    pub main: MainPostReadyConfig,
    pub video: BlankVideoConfig,
    pub vector: HintVectorConfig,
    pub save: SerialSaveConfig,
}

impl parallel::Owner {
    pub(crate) fn backing_matches(&self, save: &SaveMemory) -> bool {
        save_geometry(save) == Some(self.geometry)
            && self.serial.is_some() == save.x32_serial_profile()
    }

    pub(crate) fn serial_clock(&self, now: u64, master_hz: u64) -> Option<SerialClock> {
        self.serial.map(|config| SerialClock {
            now,
            master_hz,
            unused_upper: config.unused_sda,
        })
    }
}

impl InstructionModel {
    pub(crate) fn enable_serial(&mut self, config: SerialSaveConfig) -> anyhow::Result<()> {
        self.validate_owner()?;
        anyhow::ensure!(
            self.parallel.is_none()
                && self.video.is_some()
                && self
                    .control
                    .as_ref()
                    .is_some_and(|control| control.stage == 0),
            "serial save requires fresh blank MAIN profile"
        );
        anyhow::ensure!(
            config.unused_dreq & !0xffb8 == 0 && config.unused_sda & 1 == 0,
            "serial save undefined inputs"
        );
        let mut digest = Sha256::new();
        digest.update(
            b"32X Microchip24LC02B MAIN GPIO, SH2 immutable ROM, functional write-enabled five-ms STOP commit, retained reset 1",
        );
        digest.update(self.identity);
        digest.update(config.unused_dreq.to_le_bytes());
        digest.update([config.unused_sda]);
        self.identity = digest.finalize().into();
        let binding = u64::from_le_bytes(self.identity[..8].try_into().unwrap()) & !1;
        self.bindings = [binding, binding | 1];
        self.parallel = Some(parallel::Owner {
            config: ParallelSaveConfig {
                unused_dreq: config.unused_dreq,
                time_readback: 0,
            },
            geometry: (0x200000, 256),
            serial: Some(config),
            rv: false,
        });
        Ok(())
    }

    pub(super) fn serial_clock_valid(
        &self,
        save: Option<&SaveMemory>,
        clock: Option<SerialClock>,
    ) -> anyhow::Result<()> {
        if let Some(config) = self.parallel.as_ref().and_then(|owner| owner.serial) {
            let clock = clock.ok_or_else(|| anyhow::anyhow!("serial clock absent"))?;
            anyhow::ensure!(
                clock.unused_upper == config.unused_sda,
                "serial read inputs differ"
            );
            save.ok_or_else(|| anyhow::anyhow!("serial save absent"))?
                .x32_serial_validate_time(clock.now, clock.master_hz)?;
        } else {
            anyhow::ensure!(clock.is_none(), "unexpected serial clock");
        }
        Ok(())
    }
}
