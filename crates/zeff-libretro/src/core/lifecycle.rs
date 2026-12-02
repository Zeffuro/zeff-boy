use super::{ActiveCore, CoreState, LIBRETRO_DEFAULT_OUTPUT_SAMPLE_RATE_HZ};
use zeff_emu_common::host_clock;
use zeff_gb_core::hardware::types::hardware_mode::HardwareModePreference;
use zeff_gba_core::hardware::cartridge::RtcDateTime;
use zeff_sega8_core::emulator::Sega8LoadConfig;
use zeff_sega8_core::hardware::cartridge::SystemHint;

impl CoreState {
    pub fn from_rom(data: &[u8], path: &str) -> anyhow::Result<Self> {
        let ext = std::path::Path::new(path)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();

        let sample_rate = LIBRETRO_DEFAULT_OUTPUT_SAMPLE_RATE_HZ;

        let core = match ext.as_str() {
            "md" | "gen" | "32x" => {
                ActiveCore::Md(Box::new(super::md::load(data, sample_rate, ext == "32x")?))
            }
            "smd" => anyhow::bail!("Unsupported Mega Drive media format"),
            "col" => anyhow::bail!("ColecoVision is not available in zeff-libretro"),
            "pce" => {
                let host = zeff_pce_core::hardware::PceHuCardHost::new(data.to_vec(), sample_rate)?;
                ActiveCore::Pce(Box::new(host))
            }
            "gba" => {
                let mut emu = zeff_gba_core::emulator::Emulator::new(data, sample_rate)?;
                if emu.has_rtc()
                    && let Some(date_time) = local_rtc_date_time()
                {
                    emu.set_rtc_date_time(date_time);
                }
                ActiveCore::Gba(Box::new(emu))
            }
            "nes" => {
                let emu = zeff_nes_core::emulator::Emulator::new(data, sample_rate as f64)?;
                ActiveCore::Nes(Box::new(emu))
            }
            "ws" | "wsc" => {
                let emu = zeff_ws_core::emulator::Emulator::new(data, sample_rate)?;
                ActiveCore::Ws(Box::new(emu))
            }
            ext if SystemHint::from_extension(ext).is_some() => {
                let config = Sega8LoadConfig::from_path(sample_rate, std::path::Path::new(path));
                let emu = zeff_sega8_core::emulator::Emulator::new_with_config(data, config)?;
                ActiveCore::Sega8(Box::new(emu))
            }
            _ => {
                let pref = HardwareModePreference::Auto;
                let mut emu = zeff_gb_core::emulator::Emulator::from_rom_data(data, pref)?;
                emu.set_sample_rate(sample_rate);
                emu.set_sgb_border_enabled(false);
                ActiveCore::Gb(Box::new(emu))
            }
        };

        let md_reported_av = if let ActiveCore::Md(emu) = &core {
            let (width, height) = emu.framebuffer_dimensions();
            Some((
                width as u32,
                height as u32,
                1_000_000_000.0 / emu.nominal_frame_duration_ns() as f64,
            ))
        } else {
            None
        };
        Ok(Self {
            core,
            rom_data: data.to_vec(),
            ram_cheats: Vec::new(),
            md_cheat_slots: Default::default(),
            gba_codebreaker_state: zeff_emu_common::cheats::GbaCodeBreakerState::default(),
            md_runtime_fault: None,
            md_reported_av,
            audio_buf: Vec::with_capacity(4096),
            audio_i16_buf: Vec::with_capacity(4096),
            sample_rate,
            xrgb_buf: Vec::new(),
            rgb565_buf: Vec::new(),
            last_presented_video: None,
            system_ram_buf: Vec::new(),
            video_ram_buf: Vec::new(),
            port_device: [crate::api::RETRO_DEVICE_JOYPAD; 2],
            pce_native_output_dimensions: None,
            pce_native_output_rejected: false,
        })
    }

    pub fn reset(&mut self) -> anyhow::Result<()> {
        if let ActiveCore::Md(emu) = &self.core {
            let mut candidate = emu.clone();
            zeff_emu_common::time::Reset::reset(candidate.as_mut());
            if candidate.synthetic_x32().is_some() {
                self.last_presented_video = None;
            }
            self.core = ActiveCore::Md(candidate);
            self.md_runtime_fault = None;
            return Ok(());
        }
        let battery_sram = self.battery_sram();
        match &mut self.core {
            ActiveCore::Gb(_) => {
                let pref = HardwareModePreference::Auto;
                let mut emu =
                    zeff_gb_core::emulator::Emulator::from_rom_data(&self.rom_data, pref)?;
                emu.set_sample_rate(self.sample_rate);
                emu.set_sgb_border_enabled(false);
                if let Some(bytes) = &battery_sram {
                    emu.load_battery_sram(bytes)?;
                }
                self.core = ActiveCore::Gb(Box::new(emu));
                return Ok(());
            }
            ActiveCore::Md(_) => unreachable!(),
            ActiveCore::Gba(emu) => emu.reset(),
            ActiveCore::Nes(emu) => emu.reset(),
            ActiveCore::Pce(host) => host.reset(),
            ActiveCore::Sega8(emu) => emu.reset(),
            ActiveCore::Ws(emu) => emu.reset(),
        }
        self.pce_native_output_dimensions = None;
        if let Some(bytes) = &battery_sram {
            self.load_battery_sram(bytes)?;
        }
        Ok(())
    }
}

fn local_rtc_date_time() -> Option<RtcDateTime> {
    let now = host_clock::now();
    RtcDateTime::new(
        u16::try_from(now.year()).ok()?,
        now.month() as u8,
        now.day() as u8,
        now.weekday().to_sunday_zero_offset() as u8,
        [now.hour() as u8, now.minute() as u8, now.second() as u8],
    )
    .ok()
}
