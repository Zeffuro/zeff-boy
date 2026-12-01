use std::collections::VecDeque;
use std::path::Path;
use std::time::Instant;

use zeff_gb_core::emulator::Emulator as GbEmulator;
use zeff_gb_core::hardware::types::hardware_mode::HardwareModePreference;
use zeff_gba_core::emulator::Emulator as GbaEmulator;
use zeff_gba_core::hardware::constants::CYCLES_PER_FRAME as GBA_CYCLES_PER_FRAME;
use zeff_nes_core::emulator::Emulator as NesEmulator;
use zeff_ws_core::emulator::Emulator as WsEmulator;

use crate::emu_backend::ActiveSystem;

use super::output::{
    TraceContext, format_headless_breakpoint, format_headless_serial, format_headless_summary,
    format_op_line, format_op_tail_line,
};
use super::trace_filters::{ime_short, mode_short, should_trace_op};
use super::types::{HeadlessBusTraceAccess, HeadlessOptions};
use audio::AudioStats;
use coleco::run_coleco_headless;
use debug_state::*;
use gb::run_gb_headless;
use gba::run_gba_headless;
use input::{
    InputMasks, input_for_frame, input_p2_for_frame, input_p3_for_frame, input_p4_for_frame,
    input_p5_for_frame,
};
use nes::run_nes_headless;
use pce::{run_pce_archive_headless, run_pce_headless};
use replay::run_replay_headless;
use screenshots::*;
use sega8::run_sega8_headless;
use state_artifacts::*;
use stuck::{
    StuckReport, StuckTracker, fail_on_stuck_if_needed, format_pc, framebuffer_fingerprint,
    observe_stuck,
};
use support::{
    ensure_no_reset_events, ensure_system_headless_options, flush_battery, load_headless_rom,
    print_memory_region_dumps, print_perf, read_headless_state_if_requested,
};
use trace::*;
use ws::run_ws_headless;

mod audio;
mod audio_dump;
mod audio_trace;
mod coleco;
mod debug_state;
mod gb;
mod gba;
mod input;
mod md;
mod nes;
mod pce;
mod replay;
mod screenshots;
mod sega8;
mod state_artifacts;
mod stuck;
mod support;
mod tas;
mod tas_project;
#[cfg(test)]
mod tests;
mod trace;
mod ws;

use tas::{check_tas_assertions, ensure_tas_completed, validate_tas_system};

pub(crate) use audio_trace::validate_options as validate_audio_trace_options;

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use replay::run_loaded_replay_for_verification;

pub(crate) fn run_headless(
    path: &Path,
    mode_preference: HardwareModePreference,
    firmware_search_dirs: Vec<std::path::PathBuf>,
    opts: &HeadlessOptions,
) -> anyhow::Result<()> {
    // ZIP members stay in memory; only the source file has a filesystem identity.
    audio_dump::validate_paths(path, opts)?;
    validate_audio_trace_options(opts)?;
    if opts.tas_project_path.is_some() {
        anyhow::ensure!(
            opts.md_timing.is_none(),
            "--md-timing requires Mega Drive media"
        );
        return tas_project::run_tas_project_headless(path, firmware_search_dirs, opts);
    }
    if crate::app::is_native_archive_path(path) {
        anyhow::ensure!(
            opts.audio_trace_path.is_none(),
            "--audio-trace requires raw or ZIP HuCard media; CD and native archives are unsupported"
        );
        audio_trace::validate_system("pce", opts)?;
        validate_tas_system(opts, "pce")?;
        if opts.replay_path.is_some() {
            anyhow::bail!("replay playback from archives is not supported in headless mode");
        }
        return run_pce_archive_headless(path, mode_preference, firmware_search_dirs, opts);
    }

    let (rom_path, preloaded_data, system) = crate::app::detect_and_extract_rom(path)?;
    anyhow::ensure!(
        system == ActiveSystem::Md
            || (opts.md_region.is_none()
                && opts.md_timing.is_none()
                && opts.md_controller.is_none()
                && opts.md_save_state_path.is_none()),
        "--md-region, --md-timing, --md-controller and --md-save-state-out require Mega Drive media"
    );
    audio_trace::validate_system(system.code(), opts)?;
    validate_tas_system(opts, system.code())?;
    if system == ActiveSystem::Pce {
        if opts.replay_path.is_some() {
            anyhow::bail!("PC Engine replay playback is not supported yet");
        }
        return run_pce_headless(
            path,
            &rom_path,
            preloaded_data,
            mode_preference,
            firmware_search_dirs,
            opts,
        );
    }
    if system == ActiveSystem::Md {
        return md::run_md_headless(path, &rom_path, preloaded_data, firmware_search_dirs, opts);
    }
    let rom_data = match preloaded_data {
        Some(data) => data,
        None => std::fs::read(path)?,
    };
    let capture = audio_trace::Capture::prepare(path, &rom_path, &rom_data, opts)?;

    if opts.replay_path.is_some() {
        return run_replay_headless(
            path,
            &rom_path,
            rom_data,
            system,
            firmware_search_dirs,
            opts,
        );
    }

    match system {
        ActiveSystem::GameBoy => {
            run_gb_headless(&rom_path, &rom_data, mode_preference, opts, capture)
        }
        ActiveSystem::GameBoyAdvance => run_gba_headless(&rom_path, &rom_data, opts, capture),
        ActiveSystem::Nes => {
            run_nes_headless(&rom_path, &rom_data, &firmware_search_dirs, opts, capture)
        }
        ActiveSystem::Coleco => {
            run_coleco_headless(&rom_path, &rom_data, &firmware_search_dirs, opts, capture)
        }
        ActiveSystem::Pce => unreachable!("PC Engine runs dispatch before raw ROM loading"),
        ActiveSystem::Md => unreachable!("Mega Drive dispatches before raw ROM loading"),
        ActiveSystem::WonderSwan => run_ws_headless(&rom_path, &rom_data, opts, capture),
        ActiveSystem::MasterSystem | ActiveSystem::GameGear | ActiveSystem::Sg1000 => {
            run_sega8_headless(&rom_path, &rom_data, system, opts, capture)
        }
    }
}
