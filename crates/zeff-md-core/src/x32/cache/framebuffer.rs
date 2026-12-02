use super::*;
use crate::x32::{
    BusError,
    video::{Side, Video},
};
use zeff_emu_common::save_state::{StateReader, StateWriter};
use zeff_sh2::bus::Reply;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Read {
    request: Request,
    bank: Option<u8>,
    way: Option<u8>,
    count: u8,
    data: [u8; 16],
}

pub(super) fn line(base: u32) -> bool {
    base.is_multiple_of(16) && (0x04000000..0x04020000).contains(&base)
}

impl Read {
    fn words(self) -> u8 {
        if self.way.is_some() {
            8
        } else if self.request.width == Width::Long {
            2
        } else {
            1
        }
    }
    fn word(self, count: u8) -> usize {
        if self.way.is_some() {
            (((self.request.address as usize >> 2) + 1) * 2 + usize::from(count)) & 7
        } else {
            ((self.request.address as usize & 15) / 2) + usize::from(count)
        }
    }
}

impl Cache {
    pub(in crate::x32) fn framebuffer_read_request(request: Request) -> bool {
        request.kind == AccessKind::Data
            && request.write.is_none()
            && request.address.is_multiple_of(request.width.bytes())
            && (0x04000000..=0x04020000 - request.width.bytes()).contains(&request.address)
    }

    pub(in crate::x32) fn read_framebuffer(
        &mut self,
        video: &Video,
        request: Request,
        granted: &mut bool,
        continuing: bool,
    ) -> Reply<BusError> {
        if !Self::framebuffer_read_request(request) || video.active_config().is_none() {
            return Reply::Fault(BusError::VideoUnavailable);
        }
        if self.fill.is_some() || self.external.is_some() {
            return Reply::Fault(BusError::CacheLineUnavailable(request.address));
        }
        if continuing != self.framebuffer.is_some()
            || self.framebuffer.is_some_and(|read| read.request != request)
        {
            return Reply::Fault(BusError::InvalidContinuation);
        }
        let mut read = if let Some(read) = self.framebuffer {
            read
        } else {
            if self.enabled()
                && let Some(way) = self.hit(request.address)
            {
                let set = &mut self.sets[index(request.address)];
                let value = memory::read(
                    &set.lines[way].unwrap().data,
                    (request.address & 15) as usize,
                    request.width,
                );
                set.lru = touch(set.lru, way);
                return Reply::Ready(value);
            }
            let way = if self.enabled() && !self.no_allocate(request) {
                let Some(way) = self.replacement(request.address) else {
                    return Reply::Fault(BusError::InvalidContinuation);
                };
                Some(way as u8)
            } else {
                None
            };
            Read {
                request,
                bank: None,
                way,
                count: 0,
                data: [0; 16],
            }
        };
        if let Err(error) = video.preflight(Side::Sh2, request) {
            return Reply::Fault(error);
        }
        if !*granted {
            self.framebuffer = Some(read);
            return Reply::Pending {
                token: 1,
                wait_ticks: 0,
            };
        }
        let bank = read.bank.unwrap_or_else(|| video.frame_draw_bank());
        let offset = read.word(read.count) * 2;
        let address = (request.address & !15) + offset as u32;
        let word = match video.frame_read_word(bank, address) {
            Ok(word) => word,
            Err(error) => return Reply::Fault(error),
        };
        *granted = false;
        read.bank = Some(bank);
        read.data[offset..offset + 2].copy_from_slice(&word.to_be_bytes());
        read.count += 1;
        if read.count == read.words() {
            let value = memory::read(&read.data, (request.address & 15) as usize, request.width);
            if let Some(way) = read.way {
                let set = &mut self.sets[index(request.address)];
                let way = usize::from(way);
                set.lines[way] = Some(Line {
                    tag: tag(request.address),
                    data: read.data,
                });
                set.lru = touch(set.lru, way);
                self.sync_ram_line(way, index(request.address), read.data);
            }
            self.framebuffer = None;
            Reply::Ready(value)
        } else {
            self.framebuffer = Some(read);
            Reply::Pending {
                token: 1,
                wait_ticks: 0,
            }
        }
    }

    pub(in crate::x32) fn validate_framebuffer_owner(
        &self,
        video: Option<&Video>,
        processor: usize,
        pending: Option<Request>,
    ) -> anyhow::Result<()> {
        let active = video.is_some_and(|video| video.active_config().is_some());
        for set in self.sets.iter() {
            for cached in set.lines.iter().flatten() {
                anyhow::ensure!(
                    active || !(0x04000000..0x04040000).contains(&cached.tag),
                    "framebuffer cache without active video"
                );
            }
        }
        let owns = pending.is_some_and(Self::framebuffer_read_request)
            && video.is_some_and(|video| video.pending[processor]);
        anyhow::ensure!(
            self.framebuffer.is_some() == owns,
            "framebuffer read owner mismatch"
        );
        let Some(read) = self.framebuffer else {
            return Ok(());
        };
        anyhow::ensure!(
            active
                && pending == Some(read.request)
                && Self::framebuffer_read_request(read.request)
                && self.fill.is_none()
                && self.external.is_none(),
            "framebuffer read pending context"
        );
        anyhow::ensure!(
            read.count < read.words()
                && read.bank.is_some() == (read.count != 0)
                && read.bank.is_none_or(|bank| bank <= 1),
            "framebuffer read capture owner"
        );
        let hit = self.hit(read.request.address);
        if let Some(way) = read.way {
            anyhow::ensure!(
                self.enabled()
                    && !self.no_allocate(read.request)
                    && hit.is_none()
                    && way < 4
                    && self.replacement(read.request.address) == Some(usize::from(way)),
                "framebuffer read fill victim"
            );
        } else {
            anyhow::ensure!(
                !self.enabled() || self.no_allocate(read.request) && hit.is_none(),
                "framebuffer read bypass context"
            );
        }
        for word in 0..8 {
            if !(0..read.count).any(|count| read.word(count) == word) {
                anyhow::ensure!(
                    read.data[word * 2..word * 2 + 2] == [0; 2],
                    "unread framebuffer capture"
                );
            }
        }
        Ok(())
    }
}

pub(in crate::x32) fn write_framebuffer_state(caches: &[Cache; 2], w: &mut StateWriter) {
    let mask = caches.iter().enumerate().fold(0_u8, |mask, (i, cache)| {
        mask | (u8::from(cache.framebuffer.is_some()) << i)
    });
    if mask == 0 {
        return;
    }
    w.write_bytes(b"X32FBR01");
    w.write_u8(mask);
    for read in caches.iter().filter_map(|cache| cache.framebuffer) {
        w.write_u32(read.request.address);
        w.write_u8(match read.request.width {
            Width::Byte => 0,
            Width::Word => 1,
            Width::Long => 2,
        });
        w.write_u8(read.bank.map_or(0, |bank| bank + 1));
        w.write_u8(read.way.unwrap_or(255));
        w.write_u8(read.count);
        w.write_bytes(&read.data);
    }
}

pub(in crate::x32) fn read_framebuffer_state(
    caches: &mut [Cache; 2],
    r: &mut StateReader<'_>,
) -> anyhow::Result<()> {
    let mut marker = [0; 8];
    r.read_exact(&mut marker)?;
    anyhow::ensure!(&marker == b"X32FBR01", "framebuffer read state tag");
    let mask = r.read_u8()?;
    anyhow::ensure!((1..=3).contains(&mask), "framebuffer read state mask");
    for (i, cache) in caches.iter_mut().enumerate() {
        anyhow::ensure!(
            cache.framebuffer.is_none(),
            "duplicate framebuffer read state"
        );
        if mask & (1 << i) == 0 {
            continue;
        }
        let address = r.read_u32()?;
        let width = match r.read_u8()? {
            0 => Width::Byte,
            1 => Width::Word,
            2 => Width::Long,
            _ => anyhow::bail!("framebuffer read state width"),
        };
        let bank = match r.read_u8()? {
            0 => None,
            1 => Some(0),
            2 => Some(1),
            _ => anyhow::bail!("framebuffer read state bank"),
        };
        let way = match r.read_u8()? {
            way @ 0..=3 => Some(way),
            255 => None,
            _ => anyhow::bail!("framebuffer read state way"),
        };
        let count = r.read_u8()?;
        let mut data = [0; 16];
        r.read_exact(&mut data)?;
        cache.framebuffer = Some(Read {
            request: Request {
                address,
                width,
                kind: AccessKind::Data,
                write: None,
            },
            bank,
            way,
            count,
            data,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(in crate::x32) use tests::contract;

#[cfg(test)]
pub(in crate::x32) use tests::write_contract;

#[cfg(test)]
pub(in crate::x32) use tests::age_write_line;
