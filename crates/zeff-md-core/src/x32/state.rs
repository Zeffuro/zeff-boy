use super::*;
use zeff_emu_common::save_state::{StateReader, StateWriter};
use zeff_sh2::PendingTransfer;

const MAGIC: &[u8; 8] = b"ZMD32X01";
const ROM_RV: &[u8; 8] = b"X32RV001";
const MAX_BYTES: usize = SDRAM_BYTES
    + 2 * zeff_sh2::MAX_STATE_BYTES
    + 128
    + 16 * 1024
    + 256
    + 0x40200
    + 256
    + 320 * 240 * 4
    + 8192
    + 2 * (2048 + 256)
    + 9
    + initialization::INTC_STATE_BYTES
    + initialization::WDT_STATE_BYTES
    + initialization::DMA_EXTENSION_BYTES
    + video::system::DREQ_STATE_BYTES
    + ROM_RV.len();

impl InstructionModel {
    pub fn encode_state(&self) -> anyhow::Result<Vec<u8>> {
        self.validate_owner()?;
        let mut writer = StateWriter::new();
        writer.write_bytes(MAGIC);
        writer.write_u32(1);
        writer.write_bytes(&self.identity);
        for cpu in &self.cpus {
            writer.write_vec(
                &cpu.encode_state()
                    .map_err(|error| anyhow::anyhow!("{error:?}"))?,
            );
        }
        writer.write_bytes(&self.communication);
        writer.write_bytes(&self.sdram);
        if let Some(caches) = &self.cache {
            writer.write_bytes(b"X32CACH1");
            for cache in caches.iter() {
                cache.write_state(&mut writer);
            }
        }
        if let Some(controller) = &self.initialization {
            writer.write_bytes(b"X32BSC01");
            controller.write_state(&mut writer);
        }
        if let Some(control) = &self.control {
            writer.write_bytes(b"X32CTL01");
            control.write_state(&mut writer);
        }
        if let Some(startup) = &self.startup {
            writer.write_bytes(b"X32STP01");
            startup.write_state(&mut writer);
        }
        if let Some(main) = &self.main {
            writer.write_bytes(b"X32MAIN1");
            main.write_state(&mut writer);
        }
        if let Some(video) = &self.video {
            writer.write_bytes(b"X32VID01");
            video.write_state(&mut writer);
            let system = self.system.as_ref().unwrap();
            system.write_state(&mut writer);
            if self.rom_rv() {
                writer.write_bytes(ROM_RV);
            }
            if system.has_dreq_state() {
                system.write_dreq_state(&mut writer);
            }
        }
        if let Some(parallel) = &self.parallel {
            writer.write_bytes(if parallel.serial.is_some() {
                b"X32SER01"
            } else {
                b"X32PAR01"
            });
            writer.write_bool(parallel.rv);
        }
        if let Some(hint) = &self.hint {
            writer.write_bytes(b"X32HNT01");
            writer.write_u32(hint.value);
        }
        if let Some(interrupts) = &self.interrupts {
            writer.write_bytes(b"X32IRQ01");
            interrupts.write_state(&mut writer);
        }
        if let Some(active) = self.video.as_ref().and_then(|v| v.active.as_ref()) {
            active.write_state(&mut writer);
        }
        if let Some(clock) = &self.post_instruction {
            clock.write_state(&mut writer);
        }
        if let Some(caches) = &self.cache {
            cache::write_framebuffer_state(caches, &mut writer);
            cache::write_ram_state(caches, &mut writer);
        }
        if let Some(controller) = &self.initialization {
            controller.write_ubc_state(&mut writer);
            controller.write_barb_state(&mut writer);
            controller.write_sci_state(&mut writer);
            controller.write_dmac_state(&mut writer);
            controller.write_intc_state(&mut writer);
            controller.write_watchdog_state(&mut writer);
            controller.write_division_state(&mut writer);
        }
        Ok(writer.into_bytes())
    }

    pub fn decode_state(&mut self, bytes: &[u8]) -> anyhow::Result<()> {
        anyhow::ensure!(bytes.len() <= MAX_BYTES, "32X component state size");
        let mut reader = StateReader::new(bytes);
        let mut magic = [0; 8];
        reader.read_exact(&mut magic)?;
        anyhow::ensure!(
            &magic == MAGIC && reader.read_u32()? == 1,
            "32X state format"
        );
        let mut identity = [0; 32];
        reader.read_exact(&mut identity)?;
        anyhow::ensure!(identity == self.identity, "32X firmware/media identity");
        let mut candidate = self.clone();
        for cpu in &mut candidate.cpus {
            cpu.decode_state(reader.read_slice(zeff_sh2::MAX_STATE_BYTES)?)
                .map_err(|error| anyhow::anyhow!("{error:?}"))?;
        }
        reader.read_exact(&mut candidate.communication)?;
        let mut sdram = vec![0; SDRAM_BYTES];
        reader.read_exact(&mut sdram)?;
        candidate.sdram = sdram.into();
        if let Some(caches) = &mut candidate.cache {
            let mut tag = [0; 8];
            reader.read_exact(&mut tag)?;
            anyhow::ensure!(&tag == b"X32CACH1", "missing cache owner state");
            for cache in caches.iter_mut() {
                *cache = cache::Cache::read_state(&mut reader)?;
            }
        }
        if let Some(controller) = &mut candidate.initialization {
            let mut tag = [0; 8];
            reader.read_exact(&mut tag)?;
            anyhow::ensure!(&tag == b"X32BSC01", "missing initialization controller");
            **controller = initialization::Controller::read_state(&mut reader)?;
        }
        if let Some(control) = &mut candidate.control {
            let mut tag = [0; 8];
            reader.read_exact(&mut tag)?;
            anyhow::ensure!(&tag == b"X32CTL01", "missing adapter boundary state");
            control.read_state(&mut reader)?;
        }
        if let Some(startup) = &mut candidate.startup {
            let mut tag = [0; 8];
            reader.read_exact(&mut tag)?;
            anyhow::ensure!(&tag == b"X32STP01", "missing startup owner state");
            startup.read_state(&mut reader)?;
        }
        if let Some(main) = &candidate.main {
            let mut tag = [0; 8];
            reader.read_exact(&mut tag)?;
            anyhow::ensure!(&tag == b"X32MAIN1", "missing MAIN boundary state");
            main.read_state(&mut reader)?;
        }
        if let Some(video) = &mut candidate.video {
            let mut tag = [0; 8];
            reader.read_exact(&mut tag)?;
            anyhow::ensure!(&tag == b"X32VID01", "missing blank video owner");
            **video = if let Some(active) = video.active_config() {
                video::Video::read_state_with_active(
                    &mut reader,
                    video.config(),
                    video.pal(),
                    Some(active),
                )?
            } else {
                video::Video::read_state(&mut reader, video.config(), video.pal())?
            };
            let mut system = video::system::System::read_state(&mut reader)?;
            if bytes.get(reader.position()..reader.position() + ROM_RV.len()) == Some(ROM_RV) {
                let mut tag = [0; ROM_RV.len()];
                reader.read_exact(&mut tag)?;
                system.rv = true;
            }
            let tag = video::system::DREQ_STATE_TAG;
            if video::system::System::is_dreq_tag(
                bytes.get(reader.position()..reader.position() + tag.len()),
            ) {
                system.read_dreq_state(&mut reader)?;
            }
            candidate.system = Some(system);
        }
        if let Some(parallel) = &mut candidate.parallel {
            let mut tag = [0; 8];
            reader.read_exact(&mut tag)?;
            anyhow::ensure!(
                &tag == if parallel.serial.is_some() {
                    b"X32SER01"
                } else {
                    b"X32PAR01"
                },
                "missing external save owner"
            );
            parallel.rv = reader.read_bool()?;
        }
        if let Some(hint) = &mut candidate.hint {
            let mut tag = [0; 8];
            reader.read_exact(&mut tag)?;
            anyhow::ensure!(&tag == b"X32HNT01", "missing vector owner");
            hint.value = reader.read_u32()?;
        }
        if let Some(interrupts) = &mut candidate.interrupts {
            let mut tag = [0; 8];
            reader.read_exact(&mut tag)?;
            anyhow::ensure!(&tag == b"X32IRQ01", "missing interrupt owner");
            **interrupts = interrupt::Controller::read_state(&mut reader, interrupts.config())?;
        }
        if let Some(video) = &mut candidate.video
            && let Some(config) = video.active_config()
        {
            video.active = Some(Box::new(video::active::Active::read_state(
                &mut reader,
                config,
                video.pal(),
            )?));
        }
        if let Some(clock) = &mut candidate.post_instruction {
            clock.read_state(&mut reader)?;
        }
        if bytes
            .get(reader.position()..reader.position() + 8)
            .is_some_and(|tag| tag == b"X32FBR01")
        {
            cache::read_framebuffer_state(
                candidate
                    .cache
                    .as_mut()
                    .ok_or_else(|| anyhow::anyhow!("framebuffer read without cache"))?,
                &mut reader,
            )?;
        }
        if bytes
            .get(reader.position()..reader.position() + 8)
            .is_some_and(|tag| tag == b"X32RAM01")
        {
            cache::read_ram_state(
                candidate
                    .cache
                    .as_mut()
                    .ok_or_else(|| anyhow::anyhow!("RAM without cache owner"))?,
                &mut reader,
            )?;
        }
        if bytes
            .get(reader.position()..reader.position() + 8)
            .is_some_and(|tag| tag == b"X32UBC01")
        {
            candidate
                .initialization
                .as_mut()
                .ok_or_else(|| anyhow::anyhow!("UBC data without on-chip owner"))?
                .read_ubc_state(&mut reader)?;
        }
        if bytes
            .get(reader.position()..reader.position() + 8)
            .is_some_and(|tag| tag == b"X32UBB01")
        {
            candidate
                .initialization
                .as_mut()
                .ok_or_else(|| anyhow::anyhow!("BARB data without on-chip owner"))?
                .read_barb_state(&mut reader)?;
        }
        if bytes
            .get(reader.position()..reader.position() + 8)
            .is_some_and(|tag| tag == b"X32SCI01")
        {
            candidate
                .initialization
                .as_mut()
                .ok_or_else(|| anyhow::anyhow!("SCI without on-chip owner"))?
                .read_sci_state(&mut reader)?;
        }
        let dmac_tag = bytes.get(reader.position()..reader.position() + 8);
        if initialization::Controller::has_dmac_state(dmac_tag) {
            candidate
                .initialization
                .as_mut()
                .ok_or_else(|| anyhow::anyhow!("DMAC without on-chip owner"))?
                .read_dmac_state(&mut reader)?;
        }
        if bytes.get(reader.position()..reader.position() + initialization::INTC_STATE.len())
            == Some(initialization::INTC_STATE)
        {
            candidate
                .initialization
                .as_mut()
                .ok_or_else(|| anyhow::anyhow!("interrupt registers without on-chip owner"))?
                .read_intc_state(&mut reader)?;
        }
        let watchdog_tag =
            bytes.get(reader.position()..reader.position() + initialization::WDT_STATE.len());
        if initialization::Controller::has_watchdog_state(watchdog_tag) {
            candidate
                .initialization
                .as_mut()
                .ok_or_else(|| anyhow::anyhow!("watchdog counter without on-chip owner"))?
                .read_watchdog_state(&mut reader)?;
        }
        if !reader.is_exhausted() {
            candidate
                .initialization
                .as_mut()
                .ok_or_else(|| anyhow::anyhow!("DIVU without on-chip owner"))?
                .read_division_state(&mut reader)?;
        }
        anyhow::ensure!(reader.is_exhausted(), "trailing 32X state");
        for (index, cpu) in candidate.cpus.iter().enumerate() {
            candidate.pending[index] = match cpu.pending_transfer() {
                Some(PendingTransfer::Access { request, token: 1 }) => Some(request),
                None => None,
                _ => anyhow::bail!("unowned 32X transfer"),
            };
        }
        candidate.validate_owner()?;
        *self = candidate;
        Ok(())
    }

    pub(crate) fn validate_owner(&self) -> anyhow::Result<()> {
        self.validate_post_instruction()?;
        anyhow::ensure!(
            !self.mapped_sound_rom
                || self.main.is_some() && self.control.is_some() && self.cache.is_some(),
            "mapped SOUND without MAIN/cache owners"
        );
        anyhow::ensure!(
            !self.sdram_write_through || self.cache.is_some(),
            "SDRAM write-through without cache owner"
        );
        self.validate_video_owner()?;
        self.validate_hint()?;
        self.validate_interrupts()?;
        let dreq_available = self.has_rom_rv()
            && self
                .control
                .as_ref()
                .is_some_and(|control| control.stage != 0);
        anyhow::ensure!(
            dreq_available
                || !self
                    .system
                    .as_ref()
                    .is_some_and(video::system::System::has_dreq_state)
                    && !self
                        .initialization
                        .as_deref()
                        .is_some_and(initialization::Controller::uses_dreq_dma),
            "DREQ FIFO or DMA without board ownership"
        );
        if self.rom_rv() {
            anyhow::ensure!(
                self.has_rom_rv()
                    && self
                        .control
                        .as_ref()
                        .is_some_and(|control| control.stage != 0),
                "unowned RV state"
            );
            for cache in self
                .cache
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("RV without cache"))?
                .iter()
            {
                cache.validate_rom_rv()?;
            }
        }
        anyhow::ensure!(
            self.parallel.as_ref().is_none_or(|owner| self
                .control
                .as_ref()
                .is_some_and(|control| control.stage != 0 || !owner.rv)),
            "initial RV asserted"
        );
        anyhow::ensure!(
            self.parallel.is_none() || self.video.is_some(),
            "external save without blank MAIN owner"
        );
        if let Some(main) = &self.main {
            main.validate(self)?;
        }
        if let Some(control) = &self.control {
            control.validate(self)?;
        }
        if let Some(startup) = &self.startup {
            startup.validate(self)?;
        }
        if let Some(controller) = &self.initialization {
            anyhow::ensure!(self.cache.is_some(), "initialization cache owner absent");
            controller.validate(self.pending)?;
            controller.validate_division_flights(&self.cpus)?;
        }
        for (index, cpu) in self.cpus.iter().enumerate() {
            anyhow::ensure!(!cpu.sleeping(), "unmodeled 32X power owner");
            anyhow::ensure!(
                cpu.bus_binding()
                    .is_none_or(|binding| binding == self.bindings[index]),
                "32X processor binding"
            );
            let request = match cpu.pending_transfer() {
                Some(PendingTransfer::Access { request, token: 1 }) => Some(request),
                None => None,
                _ => anyhow::bail!("unowned 32X transfer"),
            };
            anyhow::ensure!(self.pending[index] == request, "32X pending owner differs");
            if let Some(caches) = &self.cache {
                let dreq = self.system.as_ref().zip(request).filter(|(_, request)| {
                    video::system::System::sh2_dreq_address(request.address)
                });
                if let Some((system, request)) = dreq {
                    system.read_sh2_dreq(request, false).map_err(|error| {
                        anyhow::anyhow!("invalid SH2 DREQ transaction: {error:?}")
                    })?;
                }
                let cache_request = if dreq.is_some()
                    || self.irq_pending(index)
                    || self
                        .initialization
                        .as_ref()
                        .is_some_and(|owner| owner.owns_register(index))
                    || self
                        .control
                        .as_ref()
                        .is_some_and(|owner| owner.owns_register(index))
                    || self
                        .startup
                        .as_ref()
                        .is_some_and(|owner| owner.owns_register(index))
                    || self
                        .video
                        .as_ref()
                        .is_some_and(|owner| owner.pending[index])
                {
                    None
                } else {
                    request
                };
                if self.sdram_write_through {
                    caches[index].validate_with_policy(
                        &self.boot[index],
                        self.cartridge.as_deref().unwrap_or_default(),
                        cache_request,
                        self.parallel.as_ref().map(|owner| owner.geometry),
                        true,
                    )?;
                } else if let Some(owner) = &self.parallel {
                    caches[index].validate_with_overlay(
                        &self.boot[index],
                        self.cartridge.as_deref().unwrap_or_default(),
                        cache_request,
                        Some(owner.geometry),
                    )?;
                } else {
                    caches[index].validate(
                        &self.boot[index],
                        self.cartridge.as_deref().unwrap_or_default(),
                        cache_request,
                    )?;
                }
                if let Some(controller) = &self.initialization {
                    caches[index].validate_initialization(controller, index)?;
                }
            } else if let Some(request) = request {
                memory::validate_request(
                    self.boot[index].len(),
                    self.cartridge.as_ref().map_or(0, |rom| rom.len()),
                    request,
                )
                .map_err(|error| anyhow::anyhow!("unmodeled pending 32X request: {error:?}"))?;
            }
        }
        Ok(())
    }
}
