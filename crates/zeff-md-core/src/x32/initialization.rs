use super::{BusError, Interrupt, interrupt_owner::irq_priority};
use std::sync::Arc;
use zeff_sh2::bus::{AccessKind, Request, Width};

mod disabled_ubc;
mod division;
mod dmac;
mod intc;
mod port;
mod sci;
mod state;
mod timer;
mod watchdog;
use super::video::system::System;
pub(super) use dmac::DMA_EXTENSION_BYTES;
pub(super) use intc::{INTC_STATE, INTC_STATE_BYTES};
pub(super) use port::Port;
pub(super) use watchdog::{WDT_STATE, WDT_STATE_BYTES};
#[cfg(test)]
mod tests;
#[cfg(test)]
pub(super) use tests::contract;

const PROFILE: [u16; 4] = [1, 0xa8, 0x55, 0xab8];
const RESET: [u16; 4] = [0x3f0, 0xfc, 0xaaff, 0];
const MODE: u32 = 0xffff8446;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Local {
    configured: u8,
    running: bool,
    counter: u8,
    compare: u8,
    cmf: bool,
    observed: bool,
    phase: u8,
}

// Stable powered memory, logical transfers and caller-supplied elapsed clocks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Controller {
    local: [Local; 2],
    division: [division::Division; 2],
    ubc: [[u32; 2]; 2],
    barb: [u32; 2],
    sci: [sci::Serial; 2],
    dmac: [dmac::Dmac; 2],
    intc: [intc::Registers; 2],
    watchdog: [watchdog::Watchdog; 2],
    mode: bool,
    pending_mode: [bool; 2],
    refresh: bool,
    clocks: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum OnChipSource {
    Dma(usize),
    Watchdog,
}

impl Controller {
    pub(in crate::x32) fn elapsed_clocks(&self) -> u64 {
        self.clocks
    }

    fn dmac_sdram_ready(&self, processor: usize) -> bool {
        self.mode && self.local[processor].configured()
    }

    #[cfg(test)]
    pub(super) fn service_dmac(
        &mut self,
        processor: usize,
        granted: bool,
        sdram: &mut Arc<[u8]>,
    ) -> bool {
        self.service_board_dmac(processor, granted, sdram, None)
    }

    pub(super) fn service_board_dmac(
        &mut self,
        processor: usize,
        granted: bool,
        sdram: &mut Arc<[u8]>,
        system: Option<&mut System>,
    ) -> bool {
        self.dmac[processor].service(granted, sdram, system)
    }

    pub(super) fn uses_dreq_dma(&self) -> bool {
        self.dmac.iter().any(dmac::Dmac::uses_dreq)
    }

    pub(super) fn onchip_irq(&self, processor: usize) -> Option<(OnChipSource, Interrupt)> {
        let watchdog = self
            .watchdog_irq(processor)
            .map(|event| (OnChipSource::Watchdog, event));
        let level = self.intc[processor].dmac_priority();
        if level != 0
            && let Some((id, vector)) = self.dmac[processor].irq()
            && watchdog.is_none_or(|(_, event)| irq_priority(event) <= level)
        {
            return Some((OnChipSource::Dma(id), Interrupt::Irq { level, vector }));
        }
        watchdog
    }

    pub(super) fn accepted_onchip_source(&self, processor: usize) -> Option<OnChipSource> {
        self.dmac[processor]
            .accepted_channel()
            .map(OnChipSource::Dma)
            .or_else(|| {
                self.watchdog_accepted(processor)
                    .then_some(OnChipSource::Watchdog)
            })
    }

    pub(super) fn set_accepted_onchip_source(
        &mut self,
        processor: usize,
        source: Option<OnChipSource>,
    ) {
        self.set_watchdog_accepted(processor, source == Some(OnChipSource::Watchdog));
        self.dmac[processor].set_accepted_channel(match source {
            Some(OnChipSource::Dma(id)) => Some(id),
            _ => None,
        });
    }

    pub(super) fn accepted_onchip_irq(
        &self,
        processor: usize,
    ) -> anyhow::Result<Option<Interrupt>> {
        let dmac = &self.dmac[processor];
        let interrupt = match self.accepted_onchip_source(processor) {
            Some(OnChipSource::Watchdog) => self.accepted_watchdog_irq(processor),
            Some(OnChipSource::Dma(_)) => {
                anyhow::ensure!(
                    !self.watchdog_accepted(processor),
                    "multiple on-chip IRQ owners"
                );
                let level = self.intc[processor].dmac_priority();
                dmac.accepted_vector()
                    .filter(|_| level != 0)
                    .map(|vector| Interrupt::Irq { level, vector })
            }
            None => return Ok(None),
        };
        Ok(Some(interrupt.ok_or_else(|| {
            anyhow::anyhow!("invalid accepted on-chip IRQ")
        })?))
    }
}

impl Local {
    fn configured(&self) -> bool {
        self.configured == 0x7f
    }
    fn read(&mut self, slot: usize, processor: usize) -> u16 {
        match slot {
            0..=3 => {
                let mut value = if self.configured & (1 << slot) != 0 {
                    PROFILE[slot]
                } else {
                    RESET[slot]
                };
                if slot == 0 {
                    value |= (processor as u16) << 15;
                }
                if slot == 3 && processor == 1 {
                    value &= !8;
                }
                value
            }
            4 => {
                self.observed |= self.cmf;
                (u16::from(self.running) * 8) | (u16::from(self.cmf) * 0x80)
            }
            5 => u16::from(self.counter),
            6 => u16::from(self.compare),
            _ => unreachable!(),
        }
    }
    fn write(&mut self, slot: usize, value: u16) -> Result<(), BusError> {
        if slot < 4 {
            if value != PROFILE[slot] {
                return Err(BusError::ControllerProfileUnavailable {
                    register: slot as u8,
                    value,
                });
            }
        } else if slot == 4 {
            if value & 0x40 != 0 {
                return Err(BusError::RefreshInterruptUnavailable);
            }
            if value & !0x88 != 0 {
                return Err(BusError::ControllerProfileUnavailable { register: 4, value });
            }
            let running = value & 8 != 0;
            if running != self.running {
                self.phase = 0;
            }
            self.running = running;
            if value & 0x80 == 0 && self.observed {
                self.cmf = false;
                self.observed = false;
            }
        } else {
            if value > 0xff {
                return Err(BusError::ControllerProfileUnavailable {
                    register: slot as u8,
                    value,
                });
            }
            if slot == 5 {
                self.counter = value as u8;
            } else {
                self.compare = value as u8;
            }
        }
        self.configured |= 1 << slot;
        Ok(())
    }
}

impl Controller {
    fn register(&mut self, processor: usize, request: Request) -> Result<u32, BusError> {
        let offset = request.address - 0xffffffe0;
        let slot = (offset / 4) as usize;
        let valid_width = match request.write {
            Some(_) => request.width == Width::Long && offset.is_multiple_of(4),
            None => {
                request.width == Width::Long && offset.is_multiple_of(4)
                    || request.width == Width::Word && offset % 4 == 2
            }
        };
        if slot > 6 || !valid_width || request.kind != AccessKind::Data {
            return Err(BusError::ControllerWidthUnavailable);
        }
        if let Some(value) = request.write {
            if value >> 16 == 0xa55a {
                self.local[processor].write(slot, value as u16)?;
            }
            Ok(0)
        } else {
            Ok(u32::from(self.local[processor].read(slot, processor)))
        }
    }

    pub(in crate::x32) fn gate(&self, processor: usize, address: u32) -> Result<(), BusError> {
        if address >= 0x40000000 {
            return Ok(());
        }
        let physical = address & !0x20000000;
        if (0x02000000..0x02400000).contains(&physical)
            || (0x06000000..0x06040000).contains(&physical)
        {
            if !self.local[processor].configured() {
                return Err(BusError::ControllerUninitialized);
            }
            if physical >= 0x06000000 && !self.mode {
                return Err(BusError::SdramUninitialized);
            }
        }
        Ok(())
    }

    fn mode_request(&self, processor: usize, request: Request) -> Result<(), BusError> {
        if request.address != MODE
            || request.width != Width::Word
            || request.kind != AccessKind::Data
            || request.write.is_none()
        {
            return Err(BusError::SdramModeUnavailable);
        }
        if processor != 0 {
            return Err(BusError::SdramMasterRequired);
        }
        if !self.local[0].configured() {
            return Err(BusError::ControllerUninitialized);
        }
        if self.mode {
            return Err(BusError::SdramModeUnavailable);
        }
        Ok(())
    }

    pub(in crate::x32) fn service(&mut self, granted: bool) -> bool {
        if granted && self.refresh {
            self.refresh = false;
            false
        } else {
            granted
        }
    }
}
