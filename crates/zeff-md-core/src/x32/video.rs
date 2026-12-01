use super::BusError;
use sha2::{Digest, Sha256};
use std::sync::Arc;
use zeff_sh2::bus::{AccessKind, Request, Width};

pub(in crate::x32) mod active;
mod owner_state;
mod port;
mod state;
pub(super) mod system;
pub(super) use port::Port;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlankVideoPolicy {
    FunctionalSevenPlusThreeWordsNextAddress,
    FunctionalPeerIndependentSevenPlusThreeWordsNextAddress,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlankVideoConfig {
    pub policy: BlankVideoPolicy,
    pub unused_main_upper: u8,
    pub unused_bitmap_upper: u8,
    pub unused_frame_lower: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Main,
    Sh2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub fm: bool,
    pub pal: bool,
    pub bitmap: u16,
    pub shift: u16,
    pub fill_length: u8,
    pub fill_start: u16,
    pub fill_data: u16,
    pub displayed_bank: u8,
    pub draw_bank: u8,
    pub busy_remaining: u16,
    pub elapsed: u64,
    pub framebuffer_hashes: [[u8; 32]; 2],
    pub palette_hash: [u8; 32],
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Fill {
    bank: u8,
    start: u16,
    data: u16,
    count: u16,
    origin: u64,
    remaining: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::x32) struct Video {
    pub(in crate::x32) active: Option<Box<active::Active>>,
    config: BlankVideoConfig,
    pal: bool,
    fm: bool,
    bitmap: u16,
    shift: u16,
    length: u8,
    start: u16,
    data: u16,
    fs: u8,
    banks: [Arc<[u16]>; 2],
    palette: [u16; 256],
    fill: Option<Fill>,
    elapsed: u64,
    pub(in crate::x32) pending: [bool; 2],
}

#[derive(Clone, Copy)]
enum Target {
    BitmapUpper,
    Bitmap,
    Shift,
    Length,
    Start,
    Data,
    FrameLower,
    FrameWord,
    Palette(usize),
    Framebuffer(usize),
}

impl BlankVideoPolicy {
    pub(in crate::x32) fn tag(self) -> u8 {
        match self {
            Self::FunctionalSevenPlusThreeWordsNextAddress => 1,
            Self::FunctionalPeerIndependentSevenPlusThreeWordsNextAddress => 2,
        }
    }
}

impl BlankVideoConfig {
    fn validate(self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.unused_main_upper & !0x7f == 0
                && self.unused_bitmap_upper & !0x7f == 0
                && self.unused_frame_lower & !0xfc == 0,
            "invalid blank video undefined inputs"
        );
        Ok(())
    }
}

impl Video {
    pub(in crate::x32) fn new(config: BlankVideoConfig, pal: bool) -> anyhow::Result<Self> {
        config.validate()?;
        Ok(Self {
            active: None,
            config,
            pal,
            fm: false,
            bitmap: 0,
            shift: 0,
            length: 0,
            start: 0,
            data: 0,
            fs: 0,
            banks: [vec![0; 0x10000].into(), vec![0; 0x10000].into()],
            palette: [0; 256],
            fill: None,
            elapsed: 0,
            pending: [false; 2],
        })
    }

    pub(in crate::x32) fn config(&self) -> BlankVideoConfig {
        self.config
    }

    pub(in crate::x32) fn policy(&self) -> BlankVideoPolicy {
        self.config.policy
    }

    pub(in crate::x32) fn pal(&self) -> bool {
        self.pal
    }

    pub(in crate::x32) fn fm(&self) -> bool {
        self.fm
    }

    pub(in crate::x32) fn busy(&self) -> bool {
        self.fill.is_some()
    }

    pub(in crate::x32) fn set_fm(&mut self, fm: bool) -> Result<(), BusError> {
        if self.fm != fm {
            if self.busy() || self.pending.iter().any(|pending| *pending) {
                return Err(BusError::VideoBusy);
            }
            self.fm = fm;
        }
        Ok(())
    }

    fn authorized(&self, side: Side) -> bool {
        (side == Side::Sh2) == self.fm
    }

    fn target(side: Side, request: Request) -> Result<Target, BusError> {
        if request.kind != AccessKind::Data {
            return Err(BusError::VideoUnavailable);
        }
        let (registers, palette, framebuffer) = match side {
            Side::Main => (0xa15180, 0xa15200, 0x840000),
            Side::Sh2 => (0x20004100, 0x20004200, 0x24000000),
        };
        let address = request.address;
        let word = request.width == Width::Word && address & 1 == 0;
        let writing = request.write.is_some();
        let target = if address == registers && word && writing {
            Target::Bitmap
        } else if address == registers && request.width == Width::Byte && !writing {
            Target::BitmapUpper
        } else if word && writing && (registers + 2..=registers + 8).contains(&address) {
            match address - registers {
                2 => Target::Shift,
                4 => Target::Length,
                6 => Target::Start,
                8 => Target::Data,
                _ => unreachable!(),
            }
        } else if address == registers + 11 && request.width == Width::Byte {
            Target::FrameLower
        } else if address == registers + 10 && word && writing {
            Target::FrameWord
        } else if (palette..palette + 512).contains(&address) && word {
            Target::Palette(((address - palette) / 2) as usize)
        } else if (framebuffer..framebuffer + 0x20000).contains(&address) && word {
            Target::Framebuffer(((address - framebuffer) / 2) as usize)
        } else {
            return Err(BusError::VideoUnavailable);
        };
        Ok(target)
    }

    pub(in crate::x32) fn preflight(&self, side: Side, request: Request) -> Result<(), BusError> {
        if self.active.is_some() {
            return self.active_preflight(side, request);
        }
        let target = Self::target(side, request)?;
        if !self.authorized(side) {
            return if request.write.is_some() {
                Ok(())
            } else {
                Err(BusError::VideoUnavailable)
            };
        }
        if self.busy()
            && (request.write.is_some()
                || !matches!(target, Target::BitmapUpper | Target::FrameLower))
        {
            return Err(BusError::VideoBusy);
        }
        if let Some(value) = request.write {
            let valid = match target {
                Target::Bitmap => value & !0x80c0 == 0 && (self.pal || value & 0x40 == 0),
                Target::Shift => value <= 1,
                Target::Length => value <= 255,
                Target::FrameLower => value <= 255,
                Target::FrameWord => value <= 255,
                Target::Data => {
                    value <= 65535
                        && self
                            .elapsed
                            .checked_add(7 + 3 * (u64::from(self.length) + 1))
                            .is_some()
                }
                Target::Start | Target::Palette(_) | Target::Framebuffer(_) => value <= 65535,
                Target::BitmapUpper => false,
            };
            if !valid {
                return Err(BusError::VideoUnavailable);
            }
        }
        Ok(())
    }

    pub(in crate::x32) fn read(&self, side: Side, request: Request) -> Result<u32, BusError> {
        if self.active.is_some() {
            return self.active_read(side, request);
        }
        if request.write.is_some() {
            return Err(BusError::VideoUnavailable);
        }
        self.preflight(side, request)?;
        Ok(match Self::target(side, request)? {
            Target::BitmapUpper => {
                u32::from(self.config.unused_bitmap_upper | if self.pal { 0 } else { 0x80 })
            }
            Target::FrameLower => {
                u32::from(self.config.unused_frame_lower | (u8::from(self.busy()) << 1) | self.fs)
            }
            Target::Palette(index) => u32::from(self.palette[index]),
            Target::Framebuffer(index) => u32::from(self.banks[usize::from(1 - self.fs)][index]),
            _ => return Err(BusError::VideoUnavailable),
        })
    }

    pub(in crate::x32) fn access(&mut self, side: Side, request: Request) -> Result<u32, BusError> {
        if self.active.is_some() {
            return self.active_access(side, request);
        }
        self.preflight(side, request)?;
        let Some(value) = request.write else {
            return self.read(side, request);
        };
        if !self.authorized(side) {
            return Ok(0);
        }
        let value = value as u16;
        match Self::target(side, request)? {
            Target::Bitmap => self.bitmap = value & 0xc0,
            Target::Shift => self.shift = value,
            Target::Length => self.length = value as u8,
            Target::Start => self.start = value,
            Target::Data => {
                self.data = value;
                let count = u16::from(self.length) + 1;
                self.fill = Some(Fill {
                    bank: 1 - self.fs,
                    start: self.start,
                    data: value,
                    count,
                    origin: self.elapsed,
                    remaining: 7 + 3 * count,
                });
            }
            Target::FrameLower | Target::FrameWord => self.fs = (value & 1) as u8,
            Target::Palette(index) => self.palette[index] = value,
            Target::Framebuffer(index) => {
                Arc::make_mut(&mut self.banks[usize::from(1 - self.fs)])[index] = value;
            }
            Target::BitmapUpper => unreachable!(),
        }
        Ok(0)
    }

    pub(in crate::x32) fn preflight_clocks(&self, clocks: u64) -> Result<(), BusError> {
        self.elapsed
            .checked_add(clocks)
            .map(|_| ())
            .ok_or(BusError::VideoUnavailable)
    }

    pub(in crate::x32) fn advance(&mut self, clocks: u64) {
        self.elapsed = self
            .elapsed
            .checked_add(clocks)
            .expect("video clock preflight");
        let Some(fill) = &mut self.fill else {
            return;
        };
        if clocks < u64::from(fill.remaining) {
            fill.remaining -= clocks as u16;
            return;
        }
        let fill = self.fill.take().unwrap();
        let bank = Arc::make_mut(&mut self.banks[usize::from(fill.bank)]);
        for index in 0..fill.count {
            let address = (fill.start & 0xff00) | (fill.start.wrapping_add(index) & 255);
            bank[usize::from(address)] = fill.data;
        }
        self.start = (fill.start & 0xff00) | (fill.start.wrapping_add(fill.count) & 255);
    }

    pub(in crate::x32) fn elapsed(&self) -> u64 {
        self.elapsed
    }

    pub(in crate::x32) fn snapshot(&self) -> Snapshot {
        fn hash(words: &[u16]) -> [u8; 32] {
            let mut digest = Sha256::new();
            for value in words {
                digest.update(value.to_be_bytes());
            }
            digest.finalize().into()
        }
        Snapshot {
            fm: self.fm,
            pal: self.pal,
            bitmap: self.bitmap,
            shift: self.shift,
            fill_length: self.length,
            fill_start: self.start,
            fill_data: self.data,
            displayed_bank: self.fs,
            draw_bank: 1 - self.fs,
            busy_remaining: self.fill.as_ref().map_or(0, |fill| fill.remaining),
            elapsed: self.elapsed,
            framebuffer_hashes: [hash(&self.banks[0]), hash(&self.banks[1])],
            palette_hash: hash(&self.palette),
        }
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(in crate::x32) use tests::contract;

#[cfg(test)]
mod owner_tests;
#[cfg(test)]
pub(crate) use owner_tests::contract as owner_contract;

#[cfg(test)]
pub(in crate::x32) use owner_tests::handover_contract;

#[cfg(test)]
mod clock_tests;

#[cfg(test)]
pub(in crate::x32) use owner_tests::framebuffer_contract;

#[cfg(test)]
pub(in crate::x32) use owner_tests::write_contract;
