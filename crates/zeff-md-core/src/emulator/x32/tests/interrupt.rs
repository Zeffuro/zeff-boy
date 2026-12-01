use super::*;
use zeff_emu_common::time::Reset;
use zeff_sh2::{Interrupt, Step};
mod fixture;
mod sound_write;
use fixture::{combined_wait, firmware, fresh, future, guest, ready, service, to_pc};

fn snapshot(m: &Emulator) -> crate::x32::AdapterInterruptSnapshot {
    m.synthetic_x32()
        .unwrap()
        .adapter_interrupt_snapshot()
        .unwrap()
}
fn corruption(m: &Emulator, change: impl FnOnce(&mut [u8])) {
    let mut bytes = m.encode_state().unwrap();
    change(&mut bytes);
    let mut copy = m.clone();
    assert!(copy.decode_state(&bytes).is_err());
    assert_eq!(copy, *m);
}
fn tail(bytes: &[u8], tag: &[u8]) -> usize {
    let p = bytes.windows(tag.len()).rposition(|b| b == tag).unwrap();
    p + tag.len()
}
fn command_contract(digest: &mut Sha256) {
    let mut m = ready(false);
    guest(&mut m, 0xa15102, ByteLanes::Both, Some(3));
    assert_eq!(guest(&mut m, 0xa15103, ByteLanes::Lower, None) & 3, 3);
    guest(&mut m, 0xa15102, ByteLanes::Both, Some(0));
    assert_eq!(snapshot(&m).latched, [2, 2]);
    future(&m, false, digest);
    assert!(matches!(
        service(&mut m, Processor::Master, false),
        Step::Waiting { .. }
    ));
    assert_eq!(
        snapshot(&m).accepted[0],
        Some(Interrupt::Irq {
            level: 8,
            vector: 68
        })
    );
    future(&m, false, digest);
    for _ in 0..2 {
        service(&mut m, Processor::Master, true);
        future(&m, false, digest);
    }
    corruption(&m, |bytes| {
        let p = tail(bytes, b"X32IRQ01");
        bytes[p + 8] |= 8;
        bytes[p + 11] = 8;
    });
    corruption(&m, |bytes| {
        let p = tail(bytes, b"X32IRQ01");
        bytes[p + 9] = 1;
    });
    let mut counts = [0; 2];
    for _ in 0..120 {
        for (i, role) in [Processor::Master, Processor::Slave]
            .into_iter()
            .enumerate()
        {
            if matches!(
                service(&mut m, role, true),
                Step::Interrupt {
                    interrupt: Interrupt::Irq {
                        level: 8,
                        vector: 68
                    },
                    ..
                }
            ) {
                counts[i] += 1;
            }
        }
        if snapshot(&m).latched == [0; 2] && counts[1] != 0 {
            break;
        }
    }
    assert!(counts[1] != 0);
    assert_eq!(snapshot(&m).latched, [0; 2]);
    assert_eq!(guest(&mut m, 0xa15103, ByteLanes::Lower, None) & 3, 0);
    future(&m, false, digest);
    to_pc(&mut m, Processor::Master, firmware(false, false).2);
    to_pc(&mut m, Processor::Slave, firmware(true, false).2);
    let mut reset = m.clone();
    reset.reset();
    assert_eq!(snapshot(&reset).masks, [0; 2]);
    assert_eq!(snapshot(&reset).history, 0);
    guest(&mut m, 0xa15101, ByteLanes::Lower, Some(1));
    assert_eq!(snapshot(&m).history, 0);
    assert_eq!(snapshot(&m).accepted, [None; 2]);
}
fn event_contract(digest: &mut Sha256) {
    for (event, level, vector, bit) in [
        (crate::x32::AdapterInterruptEvent::Horizontal, 10, 69, 4),
        (crate::x32::AdapterInterruptEvent::Vertical, 12, 70, 8),
        (crate::x32::AdapterInterruptEvent::Reset, 14, 71, 16),
    ] {
        let mut m = ready(false);
        m.signal_synthetic_x32_interrupt(event).unwrap();
        assert_eq!(snapshot(&m).latched, [bit; 2]);
        future(&m, false, digest);
        let mut seen = [false; 2];
        for _ in 0..100 {
            for (i, role) in [Processor::Master, Processor::Slave]
                .into_iter()
                .enumerate()
            {
                if service(&mut m, role, true)
                    == (Step::Interrupt {
                        interrupt: Interrupt::Irq { level, vector },
                        minimum_cycles: 9,
                    })
                {
                    seen[i] = true;
                }
            }
            if snapshot(&m).latched == [0; 2] && seen == [true; 2] {
                break;
            }
        }
        assert_eq!(seen, [true; 2]);
        assert_eq!(snapshot(&m).latched, [0; 2]);
        future(&m, false, digest);
    }
    let mut pwm = ready(true);
    let unchanged = pwm.synthetic_x32().unwrap().pwm_snapshot().unwrap();
    for value in [0x0015, 0xf0f5] {
        guest(&mut pwm, 0xa15130, ByteLanes::Both, Some(value));
        assert_eq!(
            pwm.synthetic_x32().unwrap().pwm_snapshot().unwrap(),
            unchanged
        );
    }
    pwm.advance_synthetic_x32_clocks(1023).unwrap();
    assert_eq!(snapshot(&pwm).latched, [1; 2]);
    let mut seen = false;
    for _ in 0..100 {
        if matches!(
            service(&mut pwm, Processor::Master, true),
            Step::Interrupt {
                interrupt: Interrupt::Irq {
                    level: 6,
                    vector: 67
                },
                ..
            }
        ) {
            seen = true;
        }
        if seen && snapshot(&pwm).latched[0] == 0 {
            break;
        }
    }
    assert!(seen);
    assert_eq!(snapshot(&pwm).latched, [0, 1]);
    future(&pwm, true, digest);
    pwm.advance_synthetic_x32_clocks(1023).unwrap();
    assert_eq!(snapshot(&pwm).latched, [1; 2]);
    future(&pwm, true, digest);
}
fn combined_contract(digest: &mut Sha256) {
    let mut m = fresh(false);
    let pc = firmware(false, false).1;
    combined_wait(&mut m, pc);
    let before = snapshot(&m);
    assert_eq!(snapshot(&m), before);
    assert!(
        !m.synthetic_x32()
            .unwrap()
            .blank_video_snapshot()
            .unwrap()
            .fm
    );
    future(&m, false, digest);
    corruption(&m, |bytes| {
        let p = tail(bytes, b"X32IRQ01");
        bytes[p + 9] = 0;
    });
    for _ in 0..20 {
        if matches!(
            service(&mut m, Processor::Master, true),
            Step::Instruction { opcode: 0x2101, .. }
        ) {
            break;
        }
    }
    assert_eq!(snapshot(&m).masks[0], 2);
    assert!(
        m.synthetic_x32()
            .unwrap()
            .blank_video_snapshot()
            .unwrap()
            .fm
    );
    let mut busy = fresh(false);
    to_pc(&mut busy, Processor::Master, pc);
    service(&mut busy, Processor::Slave, false);
    let before = snapshot(&busy);
    let mut failed = false;
    for _ in 0..10 {
        busy.advance_synthetic_x32_clocks(1).unwrap();
        if busy.advance_synthetic_x32(Processor::Master, true).is_err() {
            failed = true;
            break;
        }
    }
    assert!(failed);
    assert_eq!(snapshot(&busy), before);
    assert!(
        !busy
            .synthetic_x32()
            .unwrap()
            .blank_video_snapshot()
            .unwrap()
            .fm
    );
    let mut m = ready(false);
    let before = m.clone();
    let start = m.bus.cpu_clock;
    let access = BusAccess {
        logical_address: 0xa15103,
        bus_address: 0xa15102,
        kind: AccessKind::Data,
        function_code: FunctionCode::CpuSpace,
        lanes: ByteLanes::Lower,
    };
    assert!(
        ScheduledBus::new(&mut m.bus, &mut m.sound_cpu, &mut m.sound_schedule)
            .write_cycle(access, 3, start)
            .result
            .is_err()
    );
    assert_eq!(m, before);
}
pub(super) fn contract() {
    sound_write::contract();
    let mut digest = Sha256::new();
    crate::x32::interrupt_contract(&mut digest);
    command_contract(&mut digest);
    event_contract(&mut digest);
    combined_contract(&mut digest);
    let receipt = digest
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    #[cfg(not(target_arch = "wasm32"))]
    println!("X32_443_IRQ={receipt}");
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_test::console_log!("X32_443_IRQ={receipt}");
}

mod active;
pub(super) fn active_contract() {
    active::contract();
}
