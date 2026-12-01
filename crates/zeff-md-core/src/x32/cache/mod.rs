use super::{cartridge_save, memory};
use zeff_sh2::bus::{AccessKind, Request, Width};

mod framebuffer;
mod port;
mod ram;
mod state;
#[cfg(test)]
mod tests;
pub(in crate::x32) use framebuffer::{read_framebuffer_state, write_framebuffer_state};
pub(super) use port::Port;
pub(in crate::x32) use ram::{read_ram_state, write_ram_state};
#[cfg(test)]
pub(super) use tests::contract;
pub(super) const CCR: u32 = 0xfffffe92;

fn sdram_write_allowed(request: Request, enabled: bool) -> bool {
    enabled
        && request.kind == AccessKind::Data
        && request.write.is_some()
        && request.address.is_multiple_of(request.width.bytes())
        && (0x26000000..=0x26040000 - request.width.bytes()).contains(&request.address)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Line {
    tag: u32,
    data: [u8; 16],
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Set {
    lines: [Option<Line>; 4],
    lru: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Fill {
    request: Request,
    way: u8,
    count: u8,
    data: [u8; 16],
}

impl Fill {
    fn next(self) -> Request {
        let word = ((self.request.address >> 2) + 1 + u32::from(self.count)) & 3;
        Request {
            address: (self.request.address & !15) + word * 4,
            width: Width::Long,
            kind: self.request.kind,
            write: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Cache {
    ccr: u8,
    known: bool,
    sets: Box<[Set]>,
    fill: Option<Fill>,
    external: Option<Request>,
    framebuffer: Option<framebuffer::Read>,
    ram: Option<std::sync::Arc<ram::Ram>>,
}

impl Default for Cache {
    fn default() -> Self {
        Self {
            ccr: 0,
            known: false,
            sets: vec![Set::default(); 64].into_boxed_slice(),
            fill: None,
            external: None,
            framebuffer: None,
            ram: None,
        }
    }
}

pub(super) const fn touch(lru: u8, way: usize) -> u8 {
    match way {
        0 => lru & 7,
        1 => (lru & 0x19) | 0x20,
        2 => (lru & 0x2a) | 0x14,
        3 => (lru & 0x34) | 0x0b,
        _ => unreachable!(),
    }
}

const fn reachable_mask() -> u64 {
    let mut mask = 1_u64;
    loop {
        let old = mask;
        let mut value = 0;
        while value < 64 {
            if mask & (1_u64 << value) != 0 {
                let mut way = 0;
                while way < 4 {
                    mask |= 1_u64 << touch(value, way);
                    way += 1;
                }
            }
            value += 1;
        }
        if old == mask {
            return mask;
        }
    }
}
const REACHABLE: u64 = reachable_mask();
fn reachable(lru: u8) -> bool {
    lru < 64 && REACHABLE & (1_u64 << lru) != 0
}

fn victim(lru: u8) -> Option<usize> {
    if lru & 0x38 == 0x38 {
        Some(0)
    } else if lru & 0x26 == 0x06 {
        Some(1)
    } else if lru & 0x15 == 0x01 {
        Some(2)
    } else if lru & 0x0b == 0 {
        Some(3)
    } else {
        None
    }
}

fn index(address: u32) -> usize {
    ((address >> 4) & 63) as usize
}
fn tag(address: u32) -> u32 {
    address & 0x1ffffc00
}

impl Cache {
    pub(in crate::x32) fn preflight_video_write(
        &self,
        request: Request,
    ) -> Result<(), crate::x32::BusError> {
        if request.write.is_none()
            || self.fill.is_some()
            || self.external.is_some()
            || self.framebuffer.is_some()
            || self.enabled()
                && self.hit(request.address).is_some()
                && !framebuffer::line(request.address & 0x1fff_fff0)
        {
            return Err(crate::x32::BusError::CacheLineUnavailable(request.address));
        }
        Ok(())
    }
    pub(in crate::x32) fn complete_video_write(&mut self, request: Request) {
        if !self.enabled() || request.write.is_none() {
            return;
        }
        let Some(way) = self.hit(request.address) else {
            return;
        };
        let set = &mut self.sets[index(request.address)];
        if request.address < 0x20000000 {
            memory::write(
                &mut set.lines[way].as_mut().unwrap().data,
                (request.address & 15) as usize,
                request.width,
                request.write.unwrap(),
            );
        }
        set.lru = touch(set.lru, way);
        if request.address < 0x20000000 {
            let data = set.lines[way].unwrap().data;
            self.sync_ram_line(way, index(request.address), data);
        }
    }
    pub(in crate::x32) fn cart_pending(&self) -> bool {
        self.fill
            .is_some_and(|fill| cartridge_save::cart_offset(fill.request).is_some())
            || self
                .external
                .is_some_and(|request| cartridge_save::cart_offset(request).is_some())
    }

    pub(in crate::x32) fn validate_rom_rv(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.fill.is_none_or(
                |fill| fill.count == 0 || cartridge_save::cart_offset(fill.request).is_none()
            ),
            "RV held with captured cartridge refill"
        );
        Ok(())
    }

    pub(in crate::x32) fn validate_save_backing(
        &self,
        save: &crate::cartridge::SaveMemory,
        rv: bool,
    ) -> anyhow::Result<()> {
        save.validate_state()?;
        let (start, _) = cartridge_save::geometry(save)
            .ok_or_else(|| anyhow::anyhow!("cache save backing owner"))?;
        if let Some(fill) = self.fill
            && let Some(offset) = cartridge_save::cart_offset(fill.request)
        {
            anyhow::ensure!(
                !rv || fill.count == 0,
                "RV held with captured cartridge refill"
            );
            let base = offset & !15;
            if !save.x32_serial_profile() && fill.count > 0 && base + 16 > start {
                anyhow::ensure!(
                    !rv && !save.enabled,
                    "selected save overlaps partial ROM refill"
                );
            }
        }
        Ok(())
    }

    fn enabled(&self) -> bool {
        self.ccr & 1 != 0
    }
    fn hit(&self, address: u32) -> Option<usize> {
        self.sets[index(address)]
            .lines
            .iter()
            .position(|line| line.is_some_and(|line| line.tag == tag(address)))
    }
    fn replacement(&self, address: u32) -> Option<usize> {
        let lru = self.sets[index(address)].lru;
        if self.ccr & 8 != 0 {
            Some(if lru & 1 == 0 { 3 } else { 2 })
        } else {
            victim(lru)
        }
    }
    fn no_allocate(&self, request: Request) -> bool {
        self.ccr
            & if request.kind == AccessKind::Fetch {
                2
            } else {
                4
            }
            != 0
    }
    fn preflight_control(&self, value: u8) -> Result<(), super::BusError> {
        use super::BusError;
        if self.fill.is_some() || self.external.is_some() || self.framebuffer.is_some() {
            return Err(BusError::InvalidContinuation);
        }
        if value & 0x20 != 0 {
            return Err(BusError::CacheControlUnavailable);
        }
        let configuration = value & !0x10;
        if self.enabled()
            && configuration != self.ccr
            && configuration != self.ccr & !1
            && !(self.ccr == 0x09 && value == 0)
            && !(value & 0x10 != 0 && configuration ^ self.ccr == 8)
        {
            return Err(BusError::CacheControlUnavailable);
        }
        if value & 1 != 0 && !self.known && value & 0x10 == 0 {
            return Err(BusError::CacheNeedsPurge);
        }
        Ok(())
    }
    fn control(&mut self, value: u8) -> Result<(), super::BusError> {
        self.preflight_control(value)?;
        if value & 0x10 != 0 {
            self.known = true;
            self.sets.fill(Set::default());
        }
        self.ccr = value & 0xcf;
        Ok(())
    }
    fn validate_line(boot: &[u8], rom: &[u8], base: u32) -> anyhow::Result<()> {
        anyhow::ensure!(
            base < 0x20000000 && base.is_multiple_of(16),
            "cache line address"
        );
        anyhow::ensure!(
            !(0x4000..0x1000000).contains(&base),
            "cached device line unavailable"
        );
        if framebuffer::line(base) {
            return Ok(());
        }
        for address in [base, base + 12] {
            memory::validate_request(
                boot.len(),
                rom.len(),
                Request {
                    address,
                    width: Width::Long,
                    kind: AccessKind::Data,
                    write: None,
                },
            )
            .map_err(|error| anyhow::anyhow!("cache backing: {error:?}"))?;
        }
        Ok(())
    }
    fn immutable<'a>(boot: &'a [u8], rom: &'a [u8], base: u32) -> Option<&'a [u8]> {
        if (base as usize) < boot.len() {
            boot.get(base as usize..base as usize + 16)
        } else {
            base.checked_sub(0x02000000)
                .and_then(|offset| rom.get(offset as usize..offset as usize + 16))
        }
    }
}

#[cfg(test)]
mod parallel_tests;
#[cfg(test)]
pub(in crate::x32) use parallel_tests::contract as parallel_contract;
#[cfg(test)]
mod serial_tests;
#[cfg(test)]
pub(in crate::x32) use serial_tests::contract as serial_contract;

#[cfg(test)]
mod runtime_tests;
#[cfg(test)]
pub(in crate::x32) use runtime_tests::contract as runtime_contract;

#[cfg(test)]
mod sdram_write_tests;
#[cfg(test)]
pub(in crate::x32) use sdram_write_tests::contract as sdram_write_contract;

#[cfg(test)]
pub(in crate::x32) use framebuffer::contract as framebuffer_contract;

#[cfg(test)]
pub(in crate::x32) use framebuffer::write_contract;

#[cfg(test)]
pub(in crate::x32) use framebuffer::age_write_line;
