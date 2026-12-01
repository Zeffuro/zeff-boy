use super::*;
use zeff_emu_common::save_state::{StateReader, StateWriter};

fn write_request(w: &mut StateWriter, request: Request) {
    w.write_u32(request.address);
    w.write_u8(match request.width {
        Width::Byte => 0,
        Width::Word => 1,
        Width::Long => 2,
    });
    w.write_u8(match request.kind {
        AccessKind::Fetch => 0,
        AccessKind::Data => 1,
        AccessKind::Stack => 2,
        AccessKind::Vector => 3,
        AccessKind::ResetVector => 4,
    });
    w.write_bool(request.write.is_some());
    if let Some(value) = request.write {
        w.write_u32(value);
    }
}

fn read_request(r: &mut StateReader<'_>) -> anyhow::Result<Request> {
    let address = r.read_u32()?;
    let width = match r.read_u8()? {
        0 => Width::Byte,
        1 => Width::Word,
        2 => Width::Long,
        _ => anyhow::bail!("cache transfer width"),
    };
    let kind = match r.read_u8()? {
        0 => AccessKind::Fetch,
        1 => AccessKind::Data,
        2 => AccessKind::Stack,
        3 => AccessKind::Vector,
        4 => AccessKind::ResetVector,
        _ => anyhow::bail!("cache transfer kind"),
    };
    let write = if r.read_bool()? {
        Some(r.read_u32()?)
    } else {
        None
    };
    Ok(Request {
        address,
        width,
        kind,
        write,
    })
}

impl Cache {
    pub(in crate::x32) fn validate_active(&self, active: bool) -> anyhow::Result<()> {
        anyhow::ensure!(
            active
                || !self.enabled()
                    && self
                        .sets
                        .iter()
                        .all(|set| set.lines.iter().all(Option::is_none))
                    && self.fill.is_none(),
            "cache without known active modules"
        );
        Ok(())
    }
    pub(in crate::x32) fn validate_initialization(
        &self,
        controller: &crate::x32::initialization::Controller,
        processor: usize,
    ) -> anyhow::Result<()> {
        for (index, set) in self.sets.iter().enumerate() {
            for line in set.lines.iter().flatten() {
                controller
                    .gate(processor, line.tag | ((index as u32) << 4))
                    .map_err(|error| anyhow::anyhow!("cached controller admission: {error:?}"))?;
            }
        }
        Ok(())
    }
    pub(in crate::x32) fn write_state(&self, w: &mut StateWriter) {
        w.write_u8(self.ccr);
        w.write_bool(self.known);
        if self.known {
            for set in self.sets.iter() {
                w.write_u8(set.lru);
                let mask = set.lines.iter().enumerate().fold(0, |mask, (way, line)| {
                    mask | (u8::from(line.is_some()) << way)
                });
                w.write_u8(mask);
                for line in set.lines.iter().flatten() {
                    w.write_u32(line.tag);
                    w.write_bytes(&line.data);
                }
            }
        }
        w.write_bool(self.fill.is_some());
        if let Some(fill) = self.fill {
            write_request(w, fill.request);
            w.write_u8(fill.way);
            w.write_u8(fill.count);
            w.write_bytes(&fill.data);
        }
        w.write_bool(self.external.is_some());
        if let Some(request) = self.external {
            write_request(w, request);
        }
    }

    pub(in crate::x32) fn read_state(r: &mut StateReader<'_>) -> anyhow::Result<Self> {
        let mut cache = Self {
            ccr: r.read_u8()?,
            known: r.read_bool()?,
            ..Self::default()
        };
        if cache.known {
            for set in cache.sets.iter_mut() {
                set.lru = r.read_u8()?;
                let mask = r.read_u8()?;
                anyhow::ensure!(mask <= 15, "cache valid mask");
                for (way, line) in set.lines.iter_mut().enumerate() {
                    if mask & (1 << way) != 0 {
                        let tag = r.read_u32()?;
                        let mut data = [0; 16];
                        r.read_exact(&mut data)?;
                        *line = Some(Line { tag, data });
                    }
                }
            }
        }
        if r.read_bool()? {
            let request = read_request(r)?;
            let way = r.read_u8()?;
            let count = r.read_u8()?;
            let mut data = [0; 16];
            r.read_exact(&mut data)?;
            cache.fill = Some(Fill {
                request,
                way,
                count,
                data,
            });
        }
        if r.read_bool()? {
            cache.external = Some(read_request(r)?);
        }
        Ok(cache)
    }

    pub(in crate::x32) fn validate(
        &self,
        boot: &[u8],
        rom: &[u8],
        pending: Option<Request>,
    ) -> anyhow::Result<()> {
        self.validate_with_overlay(boot, rom, pending, None)
    }

    pub(in crate::x32) fn validate_with_overlay(
        &self,
        boot: &[u8],
        rom: &[u8],
        pending: Option<Request>,
        overlay: Option<(u32, usize)>,
    ) -> anyhow::Result<()> {
        self.validate_with_policy(boot, rom, pending, overlay, false)
    }

    pub(in crate::x32) fn validate_with_policy(
        &self,
        boot: &[u8],
        rom: &[u8],
        pending: Option<Request>,
        overlay: Option<(u32, usize)>,
        sdram_write_through: bool,
    ) -> anyhow::Result<()> {
        self.validate_ram()?;
        if let Some((start, cells)) = overlay {
            anyhow::ensure!(
                start == 0x200000
                    && matches!(cells, 256 | 512 | 32768)
                    && start as usize + (if cells == 256 { 2 } else { cells * 2 }) <= rom.len(),
                "cache overlay geometry"
            );
        }
        anyhow::ensure!(
            self.ccr & !0xcf == 0 && (!self.enabled() || self.known),
            "cache control/initialization state"
        );
        anyhow::ensure!(self.sets.len() == 64, "cache set count");
        for (index, set) in self.sets.iter().enumerate() {
            anyhow::ensure!(reachable(set.lru), "cache replacement state");
            if !self.known {
                anyhow::ensure!(set == &Set::default(), "unknown cache metadata");
            }
            for (way, line) in set.lines.iter().enumerate() {
                if let Some(line) = line {
                    anyhow::ensure!(line.tag == tag(line.tag), "cache tag bits");
                    let base = line.tag | ((index as u32) << 4);
                    Self::validate_line(boot, rom, base)?;
                    anyhow::ensure!(
                        !set.lines[..way]
                            .iter()
                            .flatten()
                            .any(|other| other.tag == line.tag),
                        "duplicate cache tags"
                    );
                    if let Some(bytes) = Self::immutable(boot, rom, base) {
                        anyhow::ensure!(
                            line.data.iter().zip(bytes).enumerate().all(
                                |(index, (actual, expected))| {
                                    actual == expected
                                        || overlay.is_some_and(|geometry| {
                                            (base + index as u32)
                                                .checked_sub(0x02000000)
                                                .is_some_and(|offset| {
                                                    cartridge_save::odd_cell(geometry, offset)
                                                })
                                        })
                                }
                            ),
                            "immutable cache data differs"
                        );
                    }
                }
            }
        }
        let Some(request) = pending else {
            anyhow::ensure!(
                self.fill.is_none() && self.external.is_none(),
                "unowned cache transaction"
            );
            return Ok(());
        };
        let backing = if let Some(geometry) = overlay
            && let Some(offset) = cartridge_save::cart_offset(request)
        {
            cartridge_save::preflight_geometry(
                geometry,
                rom,
                Request {
                    address: offset,
                    ..request
                },
            )
        } else {
            memory::validate_request(boot.len(), rom.len(), request)
        };
        backing.map_err(|error| anyhow::anyhow!("pending cache backing: {error:?}"))?;
        if let Some(fill) = self.fill {
            anyhow::ensure!(
                self.enabled()
                    && request.address < 0x20000000
                    && request.write.is_none()
                    && !self.no_allocate(request)
                    && self.hit(request.address).is_none()
                    && fill.request == request
                    && fill.count < 4
                    && fill.way < 4,
                "cache fill context"
            );
            let base = request.address & !15;
            Self::validate_line(boot, rom, base)?;
            anyhow::ensure!(
                self.replacement(request.address) == Some(usize::from(fill.way)),
                "cache fill victim"
            );
            anyhow::ensure!(
                self.external == Some(fill.next()),
                "cache fill pending word"
            );
            for count in 0..4 {
                let word = ((request.address >> 2) + 1 + count) & 3;
                let offset = word as usize * 4;
                if count >= u32::from(fill.count) {
                    anyhow::ensure!(
                        fill.data[offset..offset + 4] == [0; 4],
                        "unread cache capture"
                    );
                } else if let Some(bytes) = Self::immutable(boot, rom, base) {
                    anyhow::ensure!(
                        fill.data[offset..offset + 4] == bytes[offset..offset + 4],
                        "immutable cache capture differs"
                    );
                }
            }
        } else {
            anyhow::ensure!(self.external == Some(request), "cache bypass pending owner");
            if self.enabled() {
                if request.address >= 0x20000000 {
                    anyhow::ensure!(
                        request.write.is_none()
                            || self.hit(request.address).is_none()
                            || sdram_write_allowed(request, sdram_write_through)
                            || memory::boot_write_ignored(boot.len(), request),
                        "unsupported cache-through write hit"
                    );
                } else {
                    anyhow::ensure!(
                        !(0x4000..0x1000000).contains(&request.address),
                        "cached pending device access"
                    );
                    anyhow::ensure!(
                        request.write.is_some()
                            || self.no_allocate(request) && self.hit(request.address).is_none(),
                        "pending cache hit/allocation"
                    );
                }
            }
        }
        Ok(())
    }
}
