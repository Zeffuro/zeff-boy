use super::*;
use crate::hardware::bus::ownership::{Requester, Reservation};
use crate::hardware::bus::scheduled::ScheduledBus;
use crate::hardware::sound::SoundFault;
use sha2::{Digest, Sha256};

fn machine(code: &[u8], active: bool) -> Emulator {
    let mut m = fixture::fresh_mapped_sound(active);
    m.bus.sound.ram[..256].fill(0x76);
    m.bus.sound.ram[..code.len()].copy_from_slice(code);
    m.bus.sound.bank = 0x142;
    m.bus.sound.request(false);
    m.bus.sound.set_reset(false);
    m.sound_schedule.reset_cpu(
        &mut m.sound_cpu,
        &mut m.bus.sound,
        &mut crate::sound_trace::NoSoundCapture,
    );
    m
}
fn advance(m: &mut Emulator, ticks: u64) {
    ScheduledBus::new(&mut m.bus, &mut m.sound_cpu, &mut m.sound_schedule)
        .advance_machine(ticks)
        .unwrap();
}
fn good(m: &mut Emulator, ticks: u64) {
    advance(m, ticks);
    assert_eq!(m.sound_schedule.fault, None);
}
fn communication(m: &Emulator) -> [u8; 16] {
    std::array::from_fn(|i| {
        m.synthetic_x32()
            .unwrap()
            .read_main_communication(0xa15120 + i as u32, Width::Byte)
            .unwrap() as u8
    })
}
fn pending(m: &mut Emulator) -> u64 {
    for _ in 0..1000 {
        good(m, 1);
        if let Some(p) = &m.sound_schedule.pending
            && p.bank_access
                .is_some_and(|a| a.direction == zeff_m68k::bus::Direction::Write)
        {
            return p.deadline;
        }
    }
    panic!("mapped SOUND write phase");
}
fn until(m: &mut Emulator, deadline: u64) {
    good(m, deadline - m.bus.now.get());
}
fn copy(m: &Emulator, active: bool) -> Emulator {
    let bytes = m.encode_frontend_state().unwrap();
    let mut copy = fixture::fresh_mapped_sound(active);
    copy.decode_frontend_state(&bytes).unwrap();
    assert_eq!(copy, *m);
    copy
}
fn future(m: &Emulator, active: bool) {
    let mut expected = m.clone();
    let mut restored = copy(m, active);
    for ticks in [1, 7, 43, 59, 300, 997] {
        good(&mut expected, ticks);
        good(&mut restored, ticks);
        assert_eq!(restored, expected);
        assert_eq!(
            restored.drain_audio_samples(),
            expected.drain_audio_samples()
        );
    }
}
fn delayed_lane(lane: u8, active: bool, digest: &mut Sha256) {
    let mut m = machine(&[0x3e, 0x69, 0x32, 0x20 + lane, 0xd1, 0x76], active);
    for index in 0..16 {
        m.bus
            .x32
            .as_mut()
            .unwrap()
            .write_main_communication(0xa15120 + index, Width::Byte, 0xa0 + index)
            .unwrap();
    }
    let before = communication(&m);
    let irq = snapshot(&m);
    pending(&mut m);
    let now = m.bus.now.get();
    m.sound_schedule
        .pending
        .as_mut()
        .unwrap()
        .reserve_after(&[Reservation {
            requester: Requester::MAIN,
            ticks: now..now + 1003,
        }])
        .unwrap();
    let deadline = m.sound_schedule.pending.as_ref().unwrap().deadline;
    let saved_cpu = m.sound_cpu.clone();
    until(&mut m, deadline - 1);
    assert_eq!(communication(&m), before);
    assert_eq!(m.sound_cpu, saved_cpu);
    future(&m, active);
    digest.update(m.encode_state().unwrap());
    let raw = m.encode_state().unwrap();
    let tag = raw.windows(8).position(|b| b == b"X32SWR01").unwrap();
    for offset in [0, 8, 9, 10, 11] {
        let mut bad = raw.clone();
        bad[tag + offset] ^= 0x40;
        let mut target = fixture::fresh_mapped_sound(active);
        let pristine = target.clone();
        assert!(target.decode_state(&bad).is_err());
        assert_eq!(target, pristine);
    }
    until(&mut m, deadline);
    let mut expected = before;
    expected[usize::from(lane)] = 0x69;
    assert_eq!(communication(&m), expected);
    assert_eq!(
        snapshot(&m).latched.map(|bits| bits & 2),
        irq.latched.map(|bits| bits & 2)
    );
    assert_eq!(snapshot(&m).history & 2, irq.history & 2);
    digest.update(m.encode_state().unwrap());
}
fn word_and_readback(active: bool, digest: &mut Sha256) {
    let mut m = machine(
        &[0x21, 0x02, 0x02, 0x22, 0x02, 0xd1, 0x3a, 0x03, 0xd1, 0x76],
        active,
    );
    let deadline = pending(&mut m);
    let first = m.sound_schedule.pending.as_ref().unwrap();
    assert_eq!(first.instruction.cycles, 3);
    assert!(first.state.pending());
    future(&m, active);
    until(&mut m, deadline);
    assert_eq!(snapshot(&m).latched, [0, 0]);
    assert!(m.sound_schedule.state.pending());
    future(&m, active);
    good(&mut m, 1000);
    assert_eq!(m.sound_cpu.regs().a, 2);
    assert_eq!(snapshot(&m).latched, [0, 2]);
    assert_eq!(snapshot(&m).history & 2, 2);
    digest.update(m.encode_state().unwrap());

    let mut both = machine(&[0x21, 0x12, 0x34, 0x22, 0x2e, 0xd1, 0x76], active);
    let first = pending(&mut both);
    until(&mut both, first);
    assert_eq!(&communication(&both)[14..], &[0x12, 0]);
    digest.update(both.encode_state().unwrap());
    future(&both, active);
    good(&mut both, 45);
    assert_eq!(&communication(&both)[14..], &[0x12, 0x34]);
}
fn prefix_and_rejection() {
    for prefix in [0xdd, 0xfd] {
        let mut m = machine(
            &[prefix, 0x21, 0x34, 0x12, prefix, 0x22, 0x2e, 0xd1, 0x76],
            false,
        );
        pending(&mut m);
        future(&m, false);
        good(&mut m, 1000);
        assert_eq!(&communication(&m)[14..], &[0x34, 0x12]);
    }
    let mut prefix = machine(&[0x21, 0x34, 0x12, 0x22, 0x2f, 0xd1, 0x76], false);
    let first = pending(&mut prefix);
    until(&mut prefix, first);
    let cpu = prefix.sound_cpu.clone();
    assert_eq!(communication(&prefix)[15], 0x34);
    advance(&mut prefix, 100);
    assert!(prefix.sound_schedule.fault.is_some());
    assert_eq!(prefix.sound_cpu, cpu);
    assert_eq!(communication(&prefix)[15], 0x34);

    for code in [
        vec![0x21, 0x2e, 0xd1, 0x34],
        vec![0x21, 0x2e, 0xd1, 0xcb, 0xc6],
        vec![0x32, 0x00, 0xd1],
        vec![0x32, 0x30, 0xd1],
        vec![0xc3, 0x2e, 0xd1],
    ] {
        let mut m = machine(&code, false);
        let owner = m.bus.x32.clone();
        let ram = m.bus.ram.clone();
        advance(&mut m, 1000);
        assert!(m.sound_schedule.fault.is_some());
        assert_eq!(m.bus.x32, owner);
        assert_eq!(m.bus.ram, ram);
    }
}
fn owner_and_prime(active: bool) {
    let mut m = machine(&[0x3e, 0x69, 0x32, 0x2e, 0xd1, 0x76], active);
    let deadline = pending(&mut m);
    until(&mut m, deadline - 1);
    let mut committed = m.clone();
    good(&mut committed, 1);
    assert_eq!(communication(&committed)[14], 0x69);
    m.bus.cartridge.initial.pc = 0x83fffe;
    let before = m.clone();
    assert!(m.restart_cpu().is_err());
    assert_eq!(m, before);

    if !active {
        let mut held = before.clone();
        held.bus
            .x32
            .as_mut()
            .unwrap()
            .write_main_control(0xa15101, 1)
            .unwrap();
        let owner = held.bus.x32.clone();
        let cpu = held.sound_cpu.clone();
        advance(&mut held, 1);
        assert_eq!(
            held.sound_schedule.fault,
            Some(SoundFault::ExpansionUnavailable)
        );
        assert_eq!(held.bus.x32, owner);
        assert_eq!(held.sound_cpu, cpu);
        assert_eq!(communication(&held)[14], 0);

        let mut absent = before;
        absent.bus.x32 = None;
        let cpu = absent.sound_cpu.clone();
        advance(&mut absent, 1);
        assert_eq!(
            absent.sound_schedule.fault,
            Some(SoundFault::ExpansionUnavailable)
        );
        assert_eq!(absent.sound_cpu, cpu);
    }
}
fn rmw_abort() {
    use zeff_m68k::bus::{AccessKind, BusAccess, BusResponse, FunctionCode};
    use zeff_m68k::timing::ClockedBus;
    let mut m = machine(&[0x32, 0x2e, 0xd1, 0x76], false);
    m.bus
        .x32
        .as_mut()
        .unwrap()
        .write_main_communication(0xa1512e, Width::Byte, 0x69)
        .unwrap();
    for _ in 0..1000 {
        good(&mut m, 1);
        if m.sound_cpu.regs().pc == 3 && m.sound_schedule.pending.is_none() {
            break;
        }
    }
    assert_eq!(m.sound_cpu.regs().pc, 3);
    assert!(m.sound_schedule.pending.is_none());
    let access = BusAccess {
        logical_address: 0xff0300,
        bus_address: 0xff0300,
        kind: AccessKind::Data,
        function_code: FunctionCode::SupervisorData,
        lanes: ByteLanes::Upper,
    };
    let mut bus = ScheduledBus::new(&mut m.bus, &mut m.sound_cpu, &mut m.sound_schedule);
    let start = bus.bus.cpu_clock;
    assert_eq!(
        bus.begin_rmw(access, start).unwrap(),
        BusResponse::Complete(())
    );
    bus.read_cycle(access, start).result.unwrap();
    assert!(bus.schedule.rmw_checkpoint.is_some());
    let excluded = bus.schedule.pending.as_ref().unwrap().deadline;
    assert_eq!(
        bus.bus
            .x32
            .as_ref()
            .unwrap()
            .read_main_communication(0xa1512e, Width::Byte),
        Ok(0x69)
    );
    bus.end_rmw(bus.bus.cpu_clock);
    assert!(bus.schedule.rmw_checkpoint.is_none());
    assert!(bus.schedule.pending.as_ref().unwrap().deadline < excluded);
    good(&mut m, 200);
    assert_eq!(communication(&m)[14], 0);
}
pub(super) fn contract() {
    let mut digest = Sha256::new();
    for active in [false, true] {
        for lane in [0, 1, 14, 15] {
            delayed_lane(lane, active, &mut digest);
        }
        word_and_readback(active, &mut digest);
        owner_and_prime(active);
    }
    prefix_and_rejection();
    rmw_abort();
    let receipt = digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    #[cfg(not(target_arch = "wasm32"))]
    println!("X32_452_SOUND_WRITE={receipt}");
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_test::console_log!("X32_452_SOUND_WRITE={receipt}");
}
