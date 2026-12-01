use super::*;
fn fresh(pwm: bool) -> Emulator {
    let config = LoadConfig {
        region: Region::NtscUs,
        concurrent_sound: false,
    };
    let startup = crate::x32::StartupPolicy::CompatibleActiveTimersQuiescentAdapter;
    if pwm {
        Emulator::new_synthetic_x32_pwm(
            image(false).0,
            config,
            model(false),
            vector(),
            0x24,
            crate::x32::PwmStartupConfig {
                timers: startup,
                pwm: crate::x32::PwmPolicy::RestartPhaseOnProgramming {
                    status_unused: 0x1234,
                },
            },
        )
        .unwrap()
    } else {
        Emulator::new_synthetic_x32_startup(
            image(false).0,
            config,
            model(false),
            vector(),
            0x24,
            startup,
        )
        .unwrap()
    }
}
pub(super) fn contract() {
    for pwm in [false, true] {
        let mut machine = fresh(pwm);
        for released in [false, true] {
            if released {
                main_to(&mut machine, HOLD_PC);
                machine.advance_synthetic_x32_clocks(17).unwrap();
            }
            let bytes = machine.encode_frontend_state().unwrap();
            let mut copy = fresh(pwm);
            copy.decode_frontend_state(&bytes).unwrap();
            let mut expected = machine.clone();
            for i in 0..8 {
                if released {
                    copy.advance_synthetic_x32_clocks(1).unwrap();
                    expected.advance_synthetic_x32_clocks(1).unwrap();
                    let id = if i & 1 == 0 {
                        Processor::Master
                    } else {
                        Processor::Slave
                    };
                    assert_eq!(
                        copy.advance_synthetic_x32(id, i % 3 != 1),
                        expected.advance_synthetic_x32(id, i % 3 != 1)
                    );
                } else {
                    assert_eq!(copy.step_instruction(), expected.step_instruction());
                }
                assert_eq!(copy, expected);
                assert_eq!(copy.drain_audio_samples(), expected.drain_audio_samples());
            }
        }
    }
}
