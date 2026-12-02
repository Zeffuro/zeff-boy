use super::BusError;
use zeff_sh2::{
    Interrupt,
    bus::{AccessKind, Request, Width},
};

pub(super) mod port;
mod state;
#[cfg(test)]
mod tests;
#[cfg(test)]
pub(in crate::x32) use tests::contract;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Policy {
    FunctionalLocalEnabledOccurrenceResetEpoch,
}

impl Policy {
    pub(in crate::x32) fn tag(self) -> u8 {
        match self {
            Self::FunctionalLocalEnabledOccurrenceResetEpoch => 1,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    pub policy: Policy,
    pub unused_sh2_mask: u8,
    pub unused_main_command: u16,
}
impl Config {
    pub(in crate::x32) fn validate(self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.unused_sh2_mask & !0x70 == 0 && self.unused_main_command & !0xfffc == 0,
            "interrupt undefined-input mask"
        );
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Horizontal,
    Vertical,
    Reset,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::x32) enum Source {
    Pwm,
    Command,
    Horizontal,
    Vertical,
    Reset,
}
impl Source {
    pub(in crate::x32) fn bit(self) -> u8 {
        match self {
            Self::Pwm => 1,
            Self::Command => 2,
            Self::Horizontal => 4,
            Self::Vertical => 8,
            Self::Reset => 16,
        }
    }
    pub(in crate::x32) fn interrupt(self) -> Interrupt {
        let (level, vector) = match self {
            Self::Pwm => (6, 67),
            Self::Command => (8, 68),
            Self::Horizontal => (10, 69),
            Self::Vertical => (12, 70),
            Self::Reset => (14, 71),
        };
        Interrupt::Irq { level, vector }
    }
    fn clear(request: Request) -> Option<Self> {
        if request.kind != AccessKind::Data
            || request.width != Width::Word
            || request
                .write
                .is_none_or(|value| value > u32::from(u16::MAX))
        {
            return None;
        }
        match request.address {
            0x20004014 => Some(Self::Reset),
            0x20004016 => Some(Self::Vertical),
            0x20004018 => Some(Self::Horizontal),
            0x2000401a => Some(Self::Command),
            0x2000401c => Some(Self::Pwm),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::x32) struct Controller {
    config: Config,
    masks: [u8; 2],
    latched: [u8; 2],
    history: u8,
    pub(in crate::x32) pending: [bool; 2],
    pub(in crate::x32) accepted: [Option<Source>; 2],
}

impl Controller {
    pub(in crate::x32) fn new(config: Config) -> anyhow::Result<Self> {
        config.validate()?;
        Ok(Self {
            config,
            masks: [0; 2],
            latched: [0; 2],
            history: 0,
            pending: [false; 2],
            accepted: [None; 2],
        })
    }
    pub(in crate::x32) fn config(&self) -> Config {
        self.config
    }
    pub(in crate::x32) fn history(&self) -> u8 {
        self.history
    }
    pub(in crate::x32) fn latched(&self, role: usize) -> Option<u8> {
        self.latched.get(role).copied()
    }
    pub(in crate::x32) fn reset(&mut self) {
        self.masks = [0; 2];
        self.latched = [0; 2];
        self.history = 0;
        self.pending = [false; 2];
        self.accepted = [None; 2];
    }
    pub(in crate::x32) fn owns_request(request: Request) -> bool {
        request.kind == AccessKind::Data
            && (request.address == 0x20004001 && request.width == Width::Byte
                || Source::clear(request).is_some())
    }
    pub(in crate::x32) fn preflight_mask(
        &self,
        role: usize,
        request: Request,
    ) -> Result<(), BusError> {
        if role >= 2
            || request.address != 0x20004001
            || request.width != Width::Byte
            || request.kind != AccessKind::Data
            || request.write.is_some_and(|value| {
                value > 255
                    || value & 0x80 != 0
                    || value as u8 & 0x70 != self.config.unused_sh2_mask
            })
        {
            return Err(BusError::InterruptUnavailable);
        }
        Ok(())
    }
    pub(in crate::x32) fn access_mask(
        &mut self,
        role: usize,
        request: Request,
    ) -> Result<u32, BusError> {
        self.preflight_mask(role, request)?;
        if let Some(value) = request.write {
            self.masks[role] = value as u8 & 15;
            Ok(0)
        } else {
            Ok(u32::from(self.masks[role] | self.config.unused_sh2_mask))
        }
    }
    pub(in crate::x32) fn preflight_clear(
        &self,
        role: usize,
        request: Request,
    ) -> Result<(), BusError> {
        if role >= 2 || Source::clear(request).is_none() {
            return Err(BusError::InterruptUnavailable);
        }
        Ok(())
    }
    pub(in crate::x32) fn access_clear(
        &mut self,
        role: usize,
        request: Request,
    ) -> Result<u32, BusError> {
        self.preflight_clear(role, request)?;
        self.latched[role] &= !Source::clear(request).unwrap().bit();
        Ok(0)
    }
    pub(in crate::x32) fn preflight_command(&self, request: Request) -> Result<(), BusError> {
        if request.kind != AccessKind::Data {
            return Err(BusError::InterruptUnavailable);
        }
        let maximum = match (request.address, request.width) {
            (0xa15102, Width::Word) => 0xffff,
            (0xa15102 | 0xa15103, Width::Byte) => 0xff,
            _ => return Err(BusError::InterruptUnavailable),
        };
        if request.write.is_some_and(|value| value > maximum) {
            return Err(BusError::InterruptUnavailable);
        }
        Ok(())
    }
    pub(in crate::x32) fn access_command(&mut self, request: Request) -> Result<u32, BusError> {
        self.preflight_command(request)?;
        if let Some(value) = request.write {
            let commands = if request.width == Width::Byte && request.address == 0xa15102 {
                0
            } else {
                value & 3
            };
            if commands != 0 {
                self.history |= Source::Command.bit();
            }
            for (role, latched) in self.latched.iter_mut().enumerate() {
                if commands & (1 << role) != 0 {
                    *latched |= Source::Command.bit();
                }
            }
            Ok(0)
        } else {
            let status = u16::from(self.latched[0] & Source::Command.bit() != 0)
                | (u16::from(self.latched[1] & Source::Command.bit() != 0) << 1);
            let value = u32::from(self.config.unused_main_command | status);
            Ok(match request.width {
                Width::Word => value,
                Width::Byte if request.address == 0xa15102 => value >> 8,
                _ => value & 255,
            })
        }
    }
    fn event(&mut self, source: Source) {
        self.history |= source.bit();
        for role in 0..2 {
            if source == Source::Reset || self.masks[role] & source.bit() != 0 {
                self.latched[role] |= source.bit();
            }
        }
    }
    pub(in crate::x32) fn occurrence(&mut self, event: Event) {
        self.event(match event {
            Event::Horizontal => Source::Horizontal,
            Event::Vertical => Source::Vertical,
            Event::Reset => Source::Reset,
        });
    }
    pub(in crate::x32) fn pwm_event(&mut self) {
        self.event(Source::Pwm);
    }
    pub(in crate::x32) fn highest(&self, role: usize) -> Option<(Source, Interrupt)> {
        let latched = *self.latched.get(role)?;
        for source in [
            Source::Reset,
            Source::Vertical,
            Source::Horizontal,
            Source::Command,
            Source::Pwm,
        ] {
            if latched & source.bit() != 0
                && (source != Source::Command || self.masks[role] & source.bit() != 0)
            {
                return Some((source, source.interrupt()));
            }
        }
        None
    }
}
