use super::*;
use crate::x32::memory;
use crate::x32::video::system::System;
use std::sync::Arc;

mod state;
pub(in crate::x32) use state::DMA_EXTENSION_BYTES;
#[cfg(test)]
mod tests;
#[cfg(test)]
pub(super) use tests::contract;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Channel {
    values: [Option<u32>; 4],
    control: u16,
    request: u8,
    observed_end: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Dmac {
    channels: [Channel; 2],
    operation: u8,
    cpu_turn: bool,
    accepted: Option<usize>,
}
#[derive(Clone, Copy)]
enum Target {
    Value(usize, usize),
    Control(usize),
    Request(usize),
    Operation,
}
const MASKS: [u32; 4] = [u32::MAX, u32::MAX, 0x00ffffff, 0xff];
const SDRAM: u32 = 0x26000000;
const SDRAM_END: u32 = SDRAM + crate::x32::SDRAM_BYTES as u32;
const ENABLE: u16 = 1;
const END: u16 = 2;
const IRQ: u16 = 4;
const AUTO_LONG_INC: u16 = 0x5a00;
const DREQ_WORD_INC: u16 = 0x44e0;

fn sdram_span(address: u32, count: u32, width: u32) -> bool {
    (SDRAM..SDRAM_END).contains(&address)
        && address.is_multiple_of(width)
        && (1..=(SDRAM_END - address) / width).contains(&count)
}

impl Channel {
    fn ended(&self) -> bool {
        self.control & END != 0
    }

    fn vector(&self) -> Option<u8> {
        let value = self.values[3]?;
        (value <= 0x7f).then_some(value as u8)
    }

    fn irq_vector(&self) -> Option<u8> {
        if self.control & (END | IRQ) == END | IRQ {
            self.vector()
        } else {
            None
        }
    }

    fn dreq_source(&self) -> bool {
        self.values[0] == Some(System::SH2_DREQ_FIFO)
    }

    fn supports_transfer(&self, id: usize) -> bool {
        let [Some(source), Some(destination), Some(count), _] = self.values else {
            return false;
        };
        let valid = match self.control & !(ENABLE | END | IRQ) {
            AUTO_LONG_INC => sdram_span(source, count, 4) && sdram_span(destination, count, 4),
            DREQ_WORD_INC => {
                id == 0
                    && self.request == 0
                    && self.dreq_source()
                    && sdram_span(destination, count, 2)
            }
            _ => false,
        };
        valid && (self.control & IRQ == 0 || self.vector().is_some())
    }

    fn valid_completion(&self, id: usize) -> bool {
        if !self.ended() {
            return !self.observed_end;
        }
        let [Some(source), Some(destination), Some(0), _] = self.values else {
            return false;
        };
        let completed = |address, width| {
            (SDRAM + width..=SDRAM_END).contains(&address) && address.is_multiple_of(width)
        };
        let valid = if self.dreq_source() {
            id == 0 && self.request == 0 && completed(destination, 2)
        } else {
            completed(source, 4) && completed(destination, 4)
        };
        valid && (self.control & IRQ == 0 || self.vector().is_some())
    }
}
fn target(address: u32) -> Option<Target> {
    if let Some(index) = [0xfffffe71, 0xfffffe72].iter().position(|a| *a == address) {
        return Some(Target::Request(index));
    }
    let aligned = address & !3;
    if (0xffffff80..0xffffffa0).contains(&aligned) {
        let channel = ((aligned - 0xffffff80) / 16) as usize;
        let slot = ((aligned & 15) / 4) as usize;
        return Some(if slot == 3 {
            Target::Control(channel)
        } else {
            Target::Value(channel, slot)
        });
    }
    match aligned {
        0xffffffa0 => Some(Target::Value(0, 3)),
        0xffffffa8 => Some(Target::Value(1, 3)),
        0xffffffb0 => Some(Target::Operation),
        _ => None,
    }
}
pub(super) fn owns(address: u32) -> bool {
    target(address).is_some()
}
impl Dmac {
    pub(super) fn uses_dreq(&self) -> bool {
        self.channels
            .iter()
            .any(|channel| (self.active(channel) || channel.ended()) && channel.dreq_source())
    }

    fn active(&self, channel: &Channel) -> bool {
        self.operation & 1 != 0 && channel.control & (ENABLE | END) == ENABLE
    }

    fn active_channel(&self) -> Option<usize> {
        self.channels
            .iter()
            .position(|channel| self.active(channel))
    }

    fn needs_extension(&self) -> bool {
        self.cpu_turn
            || self.accepted.is_some()
            || self.active_channel().is_some()
            || self
                .channels
                .iter()
                .any(|channel| channel.ended() || channel.observed_end)
    }

    pub(super) fn irq(&self) -> Option<(usize, u8)> {
        self.channels
            .iter()
            .enumerate()
            .find_map(|(id, channel)| channel.irq_vector().map(|vector| (id, vector)))
    }

    pub(super) fn accepted_channel(&self) -> Option<usize> {
        self.accepted
    }

    pub(super) fn set_accepted_channel(&mut self, channel: Option<usize>) {
        self.accepted = channel;
    }

    pub(super) fn accepted_vector(&self) -> Option<u8> {
        self.channels.get(self.accepted?)?.irq_vector()
    }

    pub(super) fn service(
        &mut self,
        granted: bool,
        sdram: &mut Arc<[u8]>,
        system: Option<&mut System>,
    ) -> bool {
        if !granted || self.operation & 1 == 0 {
            return granted;
        }
        let Some(id) = self.active_channel() else {
            return true;
        };
        if std::mem::take(&mut self.cpu_turn) {
            return true;
        }
        // A logical DMA grant covers the complete read/write unit.
        let channel = &mut self.channels[id];
        let [Some(source), Some(destination), Some(count), _] = channel.values else {
            unreachable!("validated active DMA operands");
        };
        let (value, source, width) = if channel.dreq_source() {
            let Some(word) = system.and_then(System::dma_read_dreq) else {
                return true;
            };
            (u32::from(word), source, Width::Word)
        } else {
            (
                memory::read(sdram, (source - SDRAM) as usize, Width::Long),
                source + 4,
                Width::Long,
            )
        };
        memory::write(
            Arc::make_mut(sdram),
            (destination - SDRAM) as usize,
            width,
            value,
        );
        channel.values[..3].copy_from_slice(&[
            Some(source),
            Some(destination + width.bytes()),
            Some(count - 1),
        ]);
        if count == 1 {
            channel.control |= END;
        } else {
            self.cpu_turn = true;
        }
        false
    }

    #[cfg(test)]
    fn access(
        &mut self,
        request: Request,
        sdram_ready: bool,
        peer_active: bool,
    ) -> Result<u32, BusError> {
        self.access_on_board(request, sdram_ready, peer_active, false)
    }

    fn access_on_board(
        &mut self,
        request: Request,
        sdram_ready: bool,
        peer_active: bool,
        dreq_available: bool,
    ) -> Result<u32, BusError> {
        let target = target(request.address).unwrap();
        let byte = matches!(target, Target::Request(_));
        if request.kind != AccessKind::Data
            || request.width != if byte { Width::Byte } else { Width::Long }
            || !byte && request.address & 3 != 0
        {
            return Err(BusError::DmacWidthUnavailable);
        }
        let Some(value) = request.write else {
            return match target {
                Target::Value(id, slot) => self.channels[id].values[slot]
                    .ok_or(BusError::DmacUninitialized(request.address)),
                Target::Control(id) => {
                    let channel = &mut self.channels[id];
                    channel.observed_end = channel.observed_end || channel.ended();
                    Ok(u32::from(channel.control))
                }
                Target::Request(id) => Ok(u32::from(self.channels[id].request)),
                Target::Operation => Ok(u32::from(self.operation)),
            };
        };
        let invalid = || BusError::DmacConfigurationUnavailable {
            address: request.address,
            value,
        };
        let previous_active = self.active_channel();
        let mut next = self.clone();
        let unavailable = BusError::DmacTransferUnavailable;
        match target {
            Target::Value(id, slot) => {
                if value & !MASKS[slot] != 0 {
                    return Err(invalid());
                }
                let channel = &mut next.channels[id];
                if (previous_active == Some(id) || slot != 3 && channel.ended())
                    && channel.values[slot] != Some(value)
                {
                    return Err(unavailable);
                }
                channel.values[slot] = Some(value);
            }
            Target::Control(id) => {
                if value & !0xfffd != 0 || (value >> 12) & 3 == 3 || (value >> 14) & 3 == 3 {
                    return Err(invalid());
                }
                let channel = &mut next.channels[id];
                let control = value as u16;
                if previous_active == Some(id)
                    && control & ENABLE != 0
                    && control != channel.control
                {
                    return Err(unavailable);
                }
                let retained_end = if std::mem::take(&mut channel.observed_end) {
                    0
                } else {
                    channel.control & END
                };
                channel.control = control | retained_end;
            }
            Target::Request(id) => {
                if value > 2
                    || self.channels[id].control & 1 != 0
                        && value != u32::from(self.channels[id].request)
                {
                    return Err(invalid());
                }
                next.channels[id].request = value as u8;
            }
            Target::Operation => {
                if value & !9 != 0 {
                    return Err(invalid());
                }
                next.operation = value as u8;
            }
        }
        if next.active_channel() != previous_active {
            next.cpu_turn = false;
        }
        if !next.valid_runtime(sdram_ready)
            || peer_active && next.active_channel().is_some()
            || next.uses_dreq() && !dreq_available
        {
            return Err(unavailable);
        }
        *self = next;
        Ok(0)
    }

    fn valid_runtime(&self, sdram_ready: bool) -> bool {
        let mut active = self
            .channels
            .iter()
            .enumerate()
            .filter(|(_, channel)| self.active(channel));
        if let Some((id, channel)) = active.next() {
            if !sdram_ready || !channel.supports_transfer(id) || active.next().is_some() {
                return false;
            }
        } else if self.cpu_turn {
            return false;
        }
        (!self.needs_extension() || sdram_ready)
            && self
                .channels
                .iter()
                .enumerate()
                .all(|(id, channel)| channel.valid_completion(id))
            && (self.accepted.is_none() || self.accepted_vector().is_some())
    }

    fn validate(&self, sdram_ready: bool) -> anyhow::Result<()> {
        anyhow::ensure!(self.operation & !9 == 0, "DMAC operation");
        for channel in &self.channels {
            let control = u32::from(channel.control);
            anyhow::ensure!(
                (control >> 12) & 3 != 3 && (control >> 14) & 3 != 3 && channel.request <= 2,
                "DMAC control/request"
            );
            for (value, mask) in channel.values.iter().zip(MASKS) {
                anyhow::ensure!(value.is_none_or(|v| v & !mask == 0), "DMAC operand bits");
            }
        }
        anyhow::ensure!(self.valid_runtime(sdram_ready), "DMAC transfer state");
        Ok(())
    }
}

impl Controller {
    #[cfg(test)]
    pub(super) fn dmac_access(
        &mut self,
        processor: usize,
        request: Request,
    ) -> Result<u32, BusError> {
        self.dmac_access_on_board(processor, request, false)
    }

    pub(super) fn dmac_access_on_board(
        &mut self,
        processor: usize,
        request: Request,
        dreq_available: bool,
    ) -> Result<u32, BusError> {
        let ready = self.dmac_sdram_ready(processor);
        let peer_active = self.dmac[processor ^ 1].active_channel().is_some();
        self.dmac[processor].access_on_board(request, ready, peer_active, dreq_available)
    }
}
