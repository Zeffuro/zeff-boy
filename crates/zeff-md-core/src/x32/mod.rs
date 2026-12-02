use sha2::{Digest, Sha256};
use std::convert::Infallible;
use std::sync::Arc;
use zeff_sh2::{Cpu, Fault, Interrupt, Registers, ResetKind, Step};

mod active_video_owner;
mod cache;
mod cache_owner;
mod cartridge;
pub(crate) mod cartridge_save;
mod control;
mod control_owner;
mod firmware;
pub use firmware::{Firmware, is_cartridge};
mod hint;
mod interrupt;
mod interrupt_owner;
pub use interrupt::{
    Config as AdapterInterruptConfig, Event as AdapterInterruptEvent,
    Policy as AdapterInterruptPolicy,
};
pub use interrupt_owner::{AdapterInterruptSnapshot, InterruptBaseProfile, InterruptBootConfig};
mod initialization;
mod initialization_owner;
mod main;
pub(crate) use hint::overlaps as hint_overlap;
pub use hint::{HintBootConfig, HintVectorConfig, HintVectorPolicy};
mod rom_window;
mod rv;
pub(crate) use rom_window::rv_rom_bytes;
mod sdram_write;
mod sound_rom;
pub(crate) use sound_rom::{SoundRomMap, write::SoundWrite};
mod serial;
use cartridge_save::geometry as save_geometry;
pub use serial::{SerialBootConfig, SerialSaveConfig, SerialSavePolicy};
mod post_instruction;
pub use post_instruction::{
    ClockError as PostInstructionClockError, ClockFault as PostInstructionClockFault,
    FaultKind as PostInstructionFaultKind, Policy as PostInstructionClockPolicy,
    Snapshot as PostInstructionClockSnapshot,
};
mod parallel;
pub use parallel::{ParallelBootConfig, ParallelSaveConfig};
mod memory;
pub use main::MainPostReadyConfig;
mod startup;
mod state;
mod video;
mod video_owner;
pub use memory::{BusError, COMM_BYTES, SDRAM_BYTES};
pub use startup::Policy as StartupPolicy;
#[cfg(test)]
pub(crate) use startup::pwm::signal::Signal as PwmSignal;
pub(crate) use startup::pwm::signal::Trace as PwmTrace;
pub use startup::pwm::{Policy as PwmPolicy, Snapshot as PwmSnapshot};
pub use video::active::{Config as ActiveVideoConfig, PresentationError as ActiveVideoError};
pub use video::system::Snapshot as BootstrapSystemSnapshot;
pub use video::{BlankVideoConfig, BlankVideoPolicy, Snapshot as BlankVideoSnapshot};
pub use zeff_sh2::bus::Width;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PwmStartupConfig {
    pub timers: StartupPolicy,
    pub pwm: PwmPolicy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Processor {
    Master,
    Slave,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResetError {
    Cpu(Fault<Infallible>),
    InitializationControllerUnavailable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServiceError {
    Absent,
    ClockOwned,
    CartridgeSaveUnavailable,
    ResetHeld,
    Cpu(Fault<BusError>),
    Interrupt(Fault<Infallible>),
}

impl Processor {
    fn index(self) -> usize {
        match self {
            Self::Master => 0,
            Self::Slave => 1,
        }
    }
}

// Explicit external grants and logical clocks; physical arbitration remains unmodeled.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstructionModel {
    cpus: [Cpu; 2],
    post_instruction: Option<post_instruction::Clock>,
    cache: Option<Box<[cache::Cache; 2]>>,
    sdram_write_through: bool,
    mapped_sound_rom: bool,
    initialization: Option<Box<initialization::Controller>>,
    control: Option<Box<control::Control>>,
    startup: Option<Box<startup::Startup>>,
    main: Option<main::Main>,
    hint: Option<hint::Owner>,
    interrupts: Option<Box<interrupt::Controller>>,
    parallel: Option<parallel::Owner>,
    video: Option<Box<video::Video>>,
    system: Option<video::system::System>,
    boot: [Arc<[u8]>; 2],
    cartridge: Option<Arc<[u8]>>,
    identity: [u8; 32],
    bindings: [u64; 2],
    sdram: Arc<[u8]>,
    communication: [u8; COMM_BYTES],
    pending: [Option<zeff_sh2::bus::Request>; 2],
}

impl InstructionModel {
    pub fn new(
        master_boot: Vec<u8>,
        slave_boot: Vec<u8>,
        initial_sdram: Vec<u8>,
        initial_communication: [u8; COMM_BYTES],
    ) -> anyhow::Result<Self> {
        anyhow::ensure!(
            (16..=0x4000).contains(&master_boot.len()),
            "master boot ROM span"
        );
        anyhow::ensure!(
            (16..=0x4000).contains(&slave_boot.len()),
            "slave boot ROM span"
        );
        anyhow::ensure!(initial_sdram.len() == SDRAM_BYTES, "SDRAM size");
        let mut digest = Sha256::new();
        digest.update(b"32X disabled-cache instruction owner 1");
        digest.update((master_boot.len() as u32).to_le_bytes());
        digest.update(&master_boot);
        digest.update((slave_boot.len() as u32).to_le_bytes());
        digest.update(&slave_boot);
        let identity: [u8; 32] = digest.finalize().into();
        let binding = u64::from_le_bytes(identity[..8].try_into().unwrap()) & !1;
        let mut cpus = [Cpu::default(), Cpu::default()];
        for cpu in &mut cpus {
            cpu.begin_reset(ResetKind::PowerOn).unwrap();
        }
        Ok(Self {
            cpus,
            post_instruction: None,
            cache: None,
            sdram_write_through: false,
            mapped_sound_rom: false,
            initialization: None,
            control: None,
            startup: None,
            main: None,
            hint: None,
            interrupts: None,
            parallel: None,
            video: None,
            system: None,
            boot: [master_boot.into(), slave_boot.into()],
            cartridge: None,
            identity,
            bindings: [binding, binding | 1],
            sdram: initial_sdram.into(),
            communication: initial_communication,
            pending: [None; 2],
        })
    }

    // Functional host reset replaces CPU continuations, retaining supplied memory.
    pub(crate) fn reset_synthetic(&mut self) {
        self.restart_owners();
        if let Some(clock) = &mut self.post_instruction {
            clock.rebase(0);
        }
        if let Some(hint) = &mut self.hint {
            hint.value = hint.config.initial;
        }
        if let Some(parallel) = &mut self.parallel {
            parallel.rv = false;
        }
        if let Some(video) = &mut self.video {
            let active = video.active_config();
            **video = video::Video::new(video.config(), video.pal()).unwrap();
            if let Some(config) = active {
                video.enable_active(config).unwrap();
            }
            self.system = Some(video::system::System::new());
        }
        if let Some(control) = &mut self.control {
            control.reset_boundary();
        }
    }
    fn restart_owners(&mut self) {
        if let Some(clock) = &mut self.post_instruction {
            clock.restart();
        }
        if let Some(video) = &mut self.video {
            video.reset_active_irq_epoch();
        }
        if let Some(interrupts) = &mut self.interrupts {
            interrupts.reset();
        }
        self.cpus = [Cpu::default(), Cpu::default()];
        self.pending = [None; 2];
        if self.initialization.is_some() {
            self.initialization = Some(Box::default());
        }
        if let Some(caches) = &mut self.cache {
            for cache in caches.iter_mut() {
                *cache = cache::Cache::default();
            }
        }
        if let Some(startup) = &mut self.startup {
            startup.reset();
        }
        for cpu in &mut self.cpus {
            cpu.begin_reset(ResetKind::PowerOn).unwrap();
        }
    }

    pub fn registers(&self, processor: Processor) -> Registers {
        self.cpus[processor.index()].registers
    }

    pub fn reset(&mut self, processor: Processor, kind: ResetKind) -> Result<(), ResetError> {
        if self.initialization.is_some() {
            return Err(ResetError::InitializationControllerUnavailable);
        }
        let index = processor.index();
        self.cpus[index]
            .begin_reset(kind)
            .map_err(ResetError::Cpu)?;
        if let Some(caches) = &mut self.cache {
            caches[index] = cache::Cache::default();
        }
        Ok(())
    }

    // A true grant permits one transfer; another transfer suspends without consuming time.
    pub fn advance(&mut self, processor: Processor, granted: bool) -> Result<Step, ServiceError> {
        if self.post_instruction.is_some() {
            return Err(ServiceError::ClockOwned);
        }
        if self.parallel.is_some() {
            return Err(ServiceError::CartridgeSaveUnavailable);
        }
        self.advance_with_save(processor, granted, None, None)
    }
    pub(crate) fn advance_with_save(
        &mut self,
        processor: Processor,
        granted: bool,
        save: Option<&mut crate::cartridge::SaveMemory>,
        clock: Option<cartridge_save::SerialClock>,
    ) -> Result<Step, ServiceError> {
        if self.post_instruction.is_some() {
            return Err(ServiceError::ClockOwned);
        }
        self.service_clocked(processor, granted, save, clock)
    }
    fn service_clocked(
        &mut self,
        processor: Processor,
        granted: bool,
        save: Option<&mut crate::cartridge::SaveMemory>,
        clock: Option<cartridge_save::SerialClock>,
    ) -> Result<Step, ServiceError> {
        let step = self.service_once(processor, granted, save, clock)?;
        self.finish_division_step(processor.index(), step);
        Ok(step)
    }
    fn service_once(
        &mut self,
        processor: Processor,
        granted: bool,
        save: Option<&mut crate::cartridge::SaveMemory>,
        clock: Option<cartridge_save::SerialClock>,
    ) -> Result<Step, ServiceError> {
        if self.parallel.is_some() != save.is_some()
            || self.parallel.as_ref().map(|owner| owner.geometry)
                != save.as_deref().and_then(save_geometry)
        {
            return Err(ServiceError::CartridgeSaveUnavailable);
        }
        if self.serial_clock_valid(save.as_deref(), clock).is_err() {
            return Err(ServiceError::CartridgeSaveUnavailable);
        }
        let save = save.map(|save| cartridge_save::SaveView {
            rv: self.parallel.as_ref().unwrap().rv,
            save,
        });
        if self
            .control
            .as_ref()
            .is_some_and(|control| !control.released())
        {
            return Err(ServiceError::ResetHeld);
        }
        let index = processor.index();
        let handover = self.video_handover_available(Some(index));
        let rom_rv = self.rom_rv();
        let dreq_available = self.has_rom_rv();
        let upper = self.control.as_ref().map_or(0, |control| {
            control.unused | if control.stage != 0 { 2 } else { 0 }
        });
        if let Some(controller) = &mut self.initialization {
            let granted = controller.service(granted);
            let granted = controller.service_board_dmac(
                index,
                granted,
                &mut self.sdram,
                self.system.as_mut(),
            );
            let onchip = controller.onchip_irq(index);
            let mut onchip_accepted = controller.accepted_onchip_source(index);
            let cpu = &mut self.cpus[index];
            let mut inner = initialization::Port {
                inner: cache::Port {
                    sdram_write_through: self.sdram_write_through,
                    boot: &self.boot[index],
                    cartridge: self.cartridge.as_deref().unwrap_or_default(),
                    save,
                    rom_rv,
                    binding: self.bindings[index],
                    sdram: &mut self.sdram,
                    communication: &mut self.communication,
                    pending: &mut self.pending[index],
                    cache: &mut self.cache.as_mut().unwrap()[index],
                    granted,
                },
                controller,
                processor: index,
            };
            let result = if let Some(control) = &mut self.control {
                let mut port = control::Port {
                    inner,
                    control,
                    processor: index,
                };
                if let Some(startup) = &mut self.startup {
                    let mut port = startup::Port {
                        inner: port,
                        startup,
                        processor: index,
                    };
                    if let Some(video) = &mut self.video {
                        let mut port = video::Port {
                            inner: port,
                            video,
                            system: self.system.as_ref().unwrap(),
                            processor: index,
                            upper,
                            handover,
                            dreq_available,
                        };
                        if let Some(controller) = &mut self.interrupts {
                            let mut port = interrupt::port::Port {
                                inner: port,
                                controller,
                                processor: index,
                            };
                            let adapter = port.controller.highest(index);
                            let priority = interrupt_owner::irq_priority;
                            let onchip_first = onchip.is_some_and(|(_, event)| {
                                priority(event) > adapter.map_or(0, |(_, event)| priority(event))
                            });
                            let result = if onchip_first {
                                Self::step_with_onchip_irq(
                                    cpu,
                                    &mut port,
                                    onchip,
                                    &mut onchip_accepted,
                                )
                            } else {
                                if let Some((source, event)) = adapter
                                    && cpu
                                        .begin_interrupt(&port, event)
                                        .map_err(ServiceError::Interrupt)?
                                {
                                    port.controller.accepted[index] = Some(source);
                                }
                                cpu.step(&mut port).map_err(ServiceError::Cpu)
                            };
                            if cpu.accepted_interrupt().is_none() {
                                port.controller.accepted[index] = None;
                            }
                            result
                        } else {
                            Self::step_with_onchip_irq(cpu, &mut port, onchip, &mut onchip_accepted)
                        }
                    } else {
                        Self::step_with_onchip_irq(cpu, &mut port, onchip, &mut onchip_accepted)
                    }
                } else {
                    Self::step_with_onchip_irq(cpu, &mut port, onchip, &mut onchip_accepted)
                }
            } else {
                Self::step_with_onchip_irq(cpu, &mut inner, onchip, &mut onchip_accepted)
            };
            if onchip_accepted.is_some() {
                controller.set_accepted_onchip_source(
                    index,
                    onchip_accepted.filter(|_| cpu.accepted_interrupt().is_some()),
                );
            }
            return result;
        }
        if let Some(caches) = &mut self.cache {
            return self.cpus[index]
                .step(&mut cache::Port {
                    rom_rv,
                    sdram_write_through: self.sdram_write_through,
                    boot: &self.boot[index],
                    cartridge: self.cartridge.as_deref().unwrap_or_default(),
                    save,
                    binding: self.bindings[index],
                    sdram: &mut self.sdram,
                    communication: &mut self.communication,
                    pending: &mut self.pending[index],
                    cache: &mut caches[index],
                    granted,
                })
                .map_err(ServiceError::Cpu);
        }
        self.cpus[index]
            .step(&mut memory::Port {
                boot: &self.boot[index],
                cartridge: self.cartridge.as_deref().unwrap_or_default(),
                binding: self.bindings[index],
                sdram: &mut self.sdram,
                communication: &mut self.communication,
                pending: &mut self.pending[index],
                granted,
            })
            .map_err(ServiceError::Cpu)
    }

    pub fn read_main_communication(&self, address: u32, width: Width) -> Result<u32, BusError> {
        let offset = memory::communication_offset(address, width, 0xa15120)?;
        Ok(memory::read(&self.communication, offset, width))
    }

    pub fn write_main_communication(
        &mut self,
        address: u32,
        width: Width,
        value: u32,
    ) -> Result<(), BusError> {
        let offset = memory::communication_offset(address, width, 0xa15120)?;
        memory::write(&mut self.communication, offset, width, value);
        Ok(())
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) use video::owner_contract as video_owner_contract;
#[cfg(test)]
pub(crate) fn video_contract(digest: &mut Sha256) {
    video::contract(digest);
}

#[cfg(test)]
pub(crate) fn serial_cache_contract(digest: &mut Sha256) {
    cache::serial_contract(digest);
}

#[cfg(test)]
pub(crate) fn parallel_cache_contract(digest: &mut Sha256) {
    cache::parallel_contract(digest);
}

#[cfg(test)]
pub(crate) fn interrupt_contract(digest: &mut Sha256) {
    interrupt::contract(digest);
}

#[cfg(test)]
pub(crate) fn shared_control_contract(digest: &mut Sha256) {
    cache::runtime_contract(digest);
    video::handover_contract(digest);
}

#[cfg(test)]
pub(crate) fn active_video_contract(digest: &mut Sha256) {
    let mut writes = Sha256::new();
    cache::write_contract(&mut writes);
    video::write_contract(&mut writes);
    let receipt = writes
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    #[cfg(not(target_arch = "wasm32"))]
    println!("X32_453_FRAME_WRITE={receipt}");
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_test::console_log!("X32_453_FRAME_WRITE={receipt}");
    let mut frame = Sha256::new();
    framebuffer_read_contract(&mut frame);
    let receipt = frame
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    #[cfg(not(target_arch = "wasm32"))]
    println!("X32_452_FRAME_READ={receipt}");
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_test::console_log!("X32_452_FRAME_READ={receipt}");
    video::active::contract(digest);
}

#[cfg(test)]
pub(crate) fn sdram_write_contract(digest: &mut Sha256) {
    cache::sdram_write_contract(digest);
}

#[cfg(test)]
pub(crate) fn active_palette_contract(digest: &mut Sha256) {
    video::active::palette_contract(digest);
}

#[cfg(test)]
pub(crate) fn framebuffer_read_contract(digest: &mut Sha256) {
    cache::framebuffer_contract(digest);
    video::framebuffer_contract(digest);
}
