use super::*;
use fifo::Fifo;
use zeff_emu_common::save_state::{StateReader, StateWriter};

mod fifo;

pub(in crate::x32) const DREQ_STATE_TAG: &[u8; 8] = b"X32DRQ01";
const TIMED_DREQ_TAG: &[u8; 8] = b"X32DRQ02";
pub(in crate::x32) const DREQ_STATE_BYTES: usize = DREQ_STATE_TAG.len() + 3 + Fifo::STATE_BYTES;
const CPU_WRITE: u32 = 4;
const DMA_FULL: u32 = 0x80;
// Sample at the next SH-2 clock and allow three clocks before the DMA grant.
const DREQ_START_CLOCKS: u8 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub source: u32,
    pub destination: u32,
    pub words: u16,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::x32) struct System {
    source: u32,
    destination: u32,
    words: u16,
    pub(in crate::x32) rv: bool,
    cpu_write: bool,
    fifo: Fifo,
    dreq_delay: u8,
}
impl System {
    const SH2_DREQ: u32 = 0x20004006;
    const SH2_DREQ_DEST_HIGH: u32 = 0x2000400c;
    const SH2_DREQ_DEST_LOW: u32 = 0x2000400e;
    const SH2_DREQ_LENGTH: u32 = 0x20004010;
    pub(in crate::x32) const SH2_DREQ_FIFO: u32 = 0x20004012;
    pub(in crate::x32) const MAIN_DREQ_LENGTH: u32 = 0xa15110;
    pub(in crate::x32) const MAIN_DREQ_FIFO: u32 = 0xa15112;

    pub(in crate::x32) fn new() -> Self {
        Self {
            source: 0,
            destination: 0,
            words: 0,
            rv: false,
            cpu_write: false,
            fifo: Fifo::default(),
            dreq_delay: 0,
        }
    }
    pub(in crate::x32) fn address(address: u32) -> bool {
        matches!(
            address,
            0xa15102
                | 0xa15104
                | 0xa15106
                | 0xa15108
                | 0xa1510a
                | 0xa1510c
                | 0xa1510e
                | 0xa15110
                | 0xa15112
        )
    }
    pub(in crate::x32) fn sh2_dreq_address(address: u32) -> bool {
        matches!(
            address,
            Self::SH2_DREQ
                | 0x20004007
                | Self::SH2_DREQ_DEST_HIGH
                | Self::SH2_DREQ_DEST_LOW
                | Self::SH2_DREQ_LENGTH
        )
    }
    pub(in crate::x32) fn read_sh2_dreq(
        &self,
        request: Request,
        rv: bool,
    ) -> Result<u32, BusError> {
        if request.kind != AccessKind::Data || request.write.is_some() {
            return Err(BusError::VideoUnavailable);
        }
        // Framebuffer writes commit on grant, so EMPTY is set. This profile reads undefined bits as zero.
        let value = 0x4000 | self.cpu_write_bit() | u32::from(rv);
        match (request.address, request.width) {
            (Self::SH2_DREQ, Width::Word) => Ok(value),
            (Self::SH2_DREQ, Width::Byte) => Ok(value >> 8),
            (0x20004007, Width::Byte) => Ok(value & 0xff),
            (Self::SH2_DREQ_DEST_HIGH, Width::Word) => Ok(self.destination >> 16),
            (Self::SH2_DREQ_DEST_LOW, Width::Word) => Ok(self.destination & 0xffff),
            (Self::SH2_DREQ_DEST_HIGH, Width::Long) => Ok(self.destination),
            (Self::SH2_DREQ_LENGTH, Width::Word) => Ok(self.read_dreq_length()),
            _ => Err(BusError::VideoUnavailable),
        }
    }
    fn cpu_write_bit(&self) -> u32 {
        u32::from(self.cpu_write) * CPU_WRITE
    }

    pub(in crate::x32) fn main_dreq_control(&self) -> u32 {
        (u32::from(self.fifo.full()) * DMA_FULL) | self.cpu_write_bit() | u32::from(self.rv)
    }

    pub(in crate::x32) fn preflight_dreq_control(
        &self,
        value: u32,
        adapter_enabled: bool,
    ) -> Result<(), BusError> {
        if value & !(DMA_FULL | CPU_WRITE | 1) != 0
            || value & CPU_WRITE != 0
                && (!adapter_enabled
                    || !self.cpu_write && (self.fifo.ready() || self.words & 3 != 0))
        {
            return Err(BusError::VideoUnavailable);
        }
        Ok(())
    }

    pub(in crate::x32) fn write_dreq_control(&mut self, value: u32) {
        self.rv = value & 1 != 0;
        self.cpu_write = value & CPU_WRITE != 0;
        if !self.cpu_write {
            self.fifo = Fifo::default();
            self.dreq_delay = 0;
        }
    }

    pub(in crate::x32) fn dreq_ready(&self) -> bool {
        self.fifo.ready()
    }

    pub(in crate::x32) fn pop_dreq_word(&mut self) -> Option<u16> {
        let word = self.fifo.pop()?;
        self.dreq_delay = if self.fifo.ready() {
            DREQ_START_CLOCKS
        } else {
            0
        };
        Some(word)
    }

    pub(in crate::x32) fn dma_read_dreq(&mut self) -> Option<u16> {
        if self.dreq_delay != 0 {
            return None;
        }
        self.pop_dreq_word()
    }

    pub(in crate::x32) fn advance_dreq(&mut self, clocks: u64) {
        self.dreq_delay = u64::from(self.dreq_delay).saturating_sub(clocks) as u8;
    }

    pub(in crate::x32) fn preflight(&self, request: Request, dreq: bool) -> Result<(), BusError> {
        if request.kind != AccessKind::Data || request.width != Width::Word {
            return Err(BusError::VideoUnavailable);
        }
        let Some(value) = request.write else {
            return if dreq && request.address == Self::MAIN_DREQ_LENGTH {
                Ok(())
            } else {
                Err(BusError::VideoUnavailable)
            };
        };
        let word = value <= u32::from(u16::MAX);
        let valid = match request.address {
            0xa15102 | 0xa15106 => value == 0,
            0xa15104 => value < 4,
            0xa1510a => word && value & 1 == 0,
            0xa15108 | 0xa1510c | 0xa1510e => word,
            Self::MAIN_DREQ_LENGTH => word && !self.cpu_write && !self.dreq_ready(),
            Self::MAIN_DREQ_FIFO => dreq && word,
            _ => false,
        };
        if valid {
            Ok(())
        } else {
            Err(BusError::VideoUnavailable)
        }
    }
    pub(in crate::x32) fn read_dreq_length(&self) -> u32 {
        u32::from(self.words)
    }
    pub(in crate::x32) fn access(&mut self, request: Request, dreq: bool) -> Result<(), BusError> {
        self.preflight(request, dreq)?;
        let value = request.write.ok_or(BusError::VideoUnavailable)?;
        match request.address {
            0xa15108 => self.source = (self.source & 0xffff) | (value & 0xff) << 16,
            0xa1510a => self.source = (self.source & 0xff0000) | value,
            0xa1510c => self.destination = (self.destination & 0xffff) | (value & 0xff) << 16,
            0xa1510e => self.destination = (self.destination & 0xff0000) | value,
            Self::MAIN_DREQ_LENGTH => self.words = value as u16 & 0xfffc,
            Self::MAIN_DREQ_FIFO => {
                let ready = self.fifo.ready();
                if self.cpu_write && self.fifo.push(value as u16) {
                    self.words = self.words.wrapping_sub(1);
                    self.cpu_write = self.words != 0;
                    if !ready && self.fifo.ready() {
                        self.dreq_delay = DREQ_START_CLOCKS;
                    }
                }
            }
            0xa15102 | 0xa15106 => {}
            _ => return Err(BusError::VideoUnavailable),
        }
        Ok(())
    }
    pub(in crate::x32) fn snapshot(&self) -> Snapshot {
        Snapshot {
            source: self.source,
            destination: self.destination,
            words: self.words,
        }
    }
    pub(in crate::x32) fn validate(&self) -> anyhow::Result<()> {
        let remaining = if self.cpu_write && self.words == 0 {
            0x10000
        } else {
            u32::from(self.words)
        };
        anyhow::ensure!(
            self.source & !0xfffffe == 0
                && self.destination & !0xffffff == 0
                && remaining + u32::from(self.fifo.retained_writes()) <= 0x10000,
            "unqualified DREQ programming state"
        );
        anyhow::ensure!(
            if self.cpu_write {
                ((self.words & 3) + self.fifo.written()) & 3 == 0
            } else {
                self.fifo.written() == 0 && (!self.dreq_ready() || self.words == 0)
            },
            "DREQ length or CPU-write state"
        );
        anyhow::ensure!(
            self.dreq_delay == 0 || self.fifo.ready() && self.dreq_delay <= DREQ_START_CLOCKS,
            "DREQ request phase"
        );
        Ok(())
    }
    pub(in crate::x32) fn write_state(&self, writer: &mut StateWriter) {
        writer.write_u32(self.source);
        writer.write_u32(self.destination);
        writer.write_u16(self.words & !3);
    }
    pub(in crate::x32) fn read_state(reader: &mut StateReader<'_>) -> anyhow::Result<Self> {
        let source = reader.read_u32()?;
        let destination = reader.read_u32()?;
        let words = reader.read_u16()?;
        anyhow::ensure!(words & 3 == 0, "legacy DREQ length");
        let result = Self {
            source,
            destination,
            words,
            ..Self::new()
        };
        result.validate()?;
        Ok(result)
    }
    pub(in crate::x32) fn has_dreq_state(&self) -> bool {
        self.cpu_write || self.dreq_ready() || self.words & 3 != 0
    }
    pub(in crate::x32) fn is_dreq_tag(tag: Option<&[u8]>) -> bool {
        tag == Some(DREQ_STATE_TAG) || tag == Some(TIMED_DREQ_TAG)
    }
    pub(in crate::x32) fn write_dreq_state(&self, writer: &mut StateWriter) {
        if self.has_dreq_state() {
            writer.write_bytes(if self.dreq_delay == 0 {
                DREQ_STATE_TAG
            } else {
                TIMED_DREQ_TAG
            });
            writer.write_bool(self.cpu_write);
            writer.write_u8((self.words & 3) as u8);
            self.fifo.write_state(writer);
            if self.dreq_delay != 0 {
                writer.write_u8(self.dreq_delay);
            }
        }
    }
    pub(in crate::x32) fn read_dreq_state(
        &mut self,
        reader: &mut StateReader<'_>,
    ) -> anyhow::Result<()> {
        let mut tag = [0; DREQ_STATE_TAG.len()];
        reader.read_exact(&mut tag)?;
        anyhow::ensure!(Self::is_dreq_tag(Some(&tag)), "DREQ state tag");
        self.cpu_write = reader.read_bool()?;
        let low_words = reader.read_u8()?;
        anyhow::ensure!(low_words < 4, "DREQ length low bits");
        self.words |= u16::from(low_words);
        self.fifo = Fifo::read_state(reader)?;
        if &tag == TIMED_DREQ_TAG {
            self.dreq_delay = reader.read_u8()?;
            anyhow::ensure!(self.dreq_delay != 0, "empty DREQ request phase");
        }
        anyhow::ensure!(self.has_dreq_state(), "empty DREQ extension");
        self.validate()
    }
}
