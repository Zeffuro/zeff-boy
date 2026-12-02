use super::*;
use crate::x32::*;

impl Emulator {
    pub fn new_x32_cartridge(rom: Vec<u8>, config: LoadConfig, firmware: Firmware) -> Result<Self> {
        ensure!(is_cartridge(&rom), "invalid 32X cartridge header");
        let model = InstructionModel::new(
            firmware.master,
            firmware.slave,
            vec![0; SDRAM_BYTES],
            [0; COMM_BYTES],
        )?;
        let main = MainPostReadyConfig {
            peripherals: PwmStartupConfig {
                timers: StartupPolicy::CompatibleActiveTimersQuiescentAdapter,
                pwm: PwmPolicy::FunctionalConsensusMonoWaitControlBytesRestartPhase {
                    status_unused: 0,
                    control_unused: 0,
                },
            },
            unused_sh2_upper: 0,
            unused_main_lower: 0,
        };
        let video = BlankVideoConfig {
            policy: BlankVideoPolicy::FunctionalPeerIndependentSevenPlusThreeWordsNextAddress,
            unused_main_upper: 0,
            unused_bitmap_upper: 0,
            unused_frame_lower: 0,
        };
        let vector = HintVectorConfig {
            policy: HintVectorPolicy::FunctionalRetainedSupervisorVectorReads,
            initial: 0,
        };
        let base = if rom.get(0x1b0..0x1b4) == Some(b"RA\xe8\x40") {
            InterruptBaseProfile::Serial(SerialBootConfig {
                main,
                video,
                vector,
                save: SerialSaveConfig {
                    unused_dreq: 0,
                    unused_sda: 0,
                    policy:
                        SerialSavePolicy::FunctionalMainGpioSh2RomWriteEnabledFiveMsRetainedReset,
                },
            })
        } else {
            let save =
                (rom.get(0x1b0..0x1b4) == Some(b"RA\xf8\x20")).then_some(ParallelSaveConfig {
                    unused_dreq: 0,
                    time_readback: 0,
                });
            InterruptBaseProfile::Hint(HintBootConfig {
                main,
                video,
                vector,
                save,
            })
        };
        let mut machine = Self::new_synthetic_x32_active_video_post_ready(
            rom,
            config,
            model,
            firmware.vector,
            InterruptBootConfig {
                base,
                interrupts: AdapterInterruptConfig {
                    policy: AdapterInterruptPolicy::FunctionalLocalEnabledOccurrenceResetEpoch,
                    unused_sh2_mask: 0,
                    unused_main_command: 0,
                },
            },
            ActiveVideoConfig {
                unused_bitmap_lower: 0,
                unused_frame_upper: 0,
                undefined_irq_clear_word: 0,
            },
        )?;
        machine.enable_synthetic_x32_sdram_write_through()?;
        machine.enable_synthetic_x32_mapped_sound_rom()?;
        machine.enable_synthetic_x32_post_instruction_clock(
            PostInstructionClockPolicy::FunctionalPostInstructionMinimumAndGrantStalls,
        )?;
        Ok(machine)
    }
}
