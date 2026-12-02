use super::*;
mod frame_byte;
mod palette;
use zeff_emu_common::time::MasterTicks;

pub(super) fn firmware_video(slave: bool) -> Vec<u8> {
    let (mut boot, _, old_loop) = firmware(slave, false);
    if slave {
        return boot;
    }
    let branch = 0xa000 | (((0x200_i32 - old_loop as i32 - 4) / 2) as u16 & 0xfff);
    boot[old_loop as usize..old_loop as usize + 2].copy_from_slice(&branch.to_be_bytes());
    let mut words = Vec::<u16>::new();
    for (register, value, after) in [
        (1, 0x24000000_u32, vec![]),
        (0, 0x11223344, vec![0x2102]),
        (1, 0x04000004, vec![]),
        (0, 0x55667788, vec![0x2102]),
        (1, 0x20004200, vec![0xe01f, 0x2101]),
        (1, 0x2000410b, vec![0xe001, 0x2100]),
        (1, 0x20004101, vec![0xe081, 0x2100]),
    ] {
        let slot = words.len();
        let address = 0x280 + slot * 4;
        let pc = 0x200 + slot * 2;
        words.push(0xd000 | register << 8 | ((address - ((pc + 4) & !3)) / 4) as u16);
        boot[address..address + 4].copy_from_slice(&value.to_be_bytes());
        words.extend(after);
    }
    words.extend([0xaffe, 9]);
    for (i, word) in words.into_iter().enumerate() {
        boot[0x200 + i * 2..0x202 + i * 2].copy_from_slice(&word.to_be_bytes());
    }
    boot
}
fn advance(m: &mut Emulator, ticks: u64) {
    ScheduledBus::new(&mut m.bus, &mut m.sound_cpu, &mut m.sound_schedule)
        .advance_machine(ticks)
        .unwrap();
}
fn palette_edges(source: &Emulator) {
    let mut source = source.clone();
    guest(&mut source, 0xa15100, ByteLanes::Upper, Some(0));
    for scheduled in [false, true] {
        for (phase, success) in [(810, true), (840, false), (3418, true)] {
            let mut m = source.clone();
            let delta = 896040 - m.bus.now.get() % 896040 + 2 * 3420 + phase;
            advance(&mut m, delta);
            let before = m.clone();
            let start = m.bus.cpu_clock;
            let access = BusAccess {
                logical_address: 0xa15200,
                bus_address: 0xa15200,
                kind: AccessKind::Data,
                function_code: FunctionCode::SupervisorData,
                lanes: ByteLanes::Both,
            };
            let cycle = if scheduled {
                ScheduledBus::new(&mut m.bus, &mut m.sound_cpu, &mut m.sound_schedule)
                    .read_cycle(access, start)
            } else {
                m.bus.read_cycle(access, start)
            };
            assert_eq!(cycle.result.is_ok(), success);
            assert_eq!(cycle.wait_clocks, 0);
            if success {
                assert_eq!(cycle.result.unwrap(), 0x1f);
                assert_eq!(m.bus.now.get(), before.bus.now.get() + 28);
            } else {
                assert_eq!(m, before);
            }
        }
    }
}
fn future(m: &Emulator, digest: &mut Sha256) {
    let bytes = m.encode_frontend_state().unwrap();
    let mut copy = fixture::fresh_active();
    copy.decode_frontend_state(&bytes).unwrap();
    assert_eq!(copy, *m);
    let mut expected = m.clone();
    for i in 0..8 {
        if copy.synthetic_x32().unwrap().processors_released() {
            assert_eq!(
                service(&mut copy, Processor::Master, i % 3 != 0),
                service(&mut expected, Processor::Master, i % 3 != 0)
            );
        } else {
            assert_eq!(
                copy.advance_synthetic_x32(Processor::Master, true),
                Err(ServiceError::ResetHeld)
            );
            assert_eq!(
                expected.advance_synthetic_x32(Processor::Master, true),
                Err(ServiceError::ResetHeld)
            );
        }
        assert_eq!(copy.step_instruction(), expected.step_instruction());
        assert_eq!(copy, expected);
        assert_eq!(copy.drain_audio_samples(), expected.drain_audio_samples());
    }
    digest.update(copy.encode_frontend_state().unwrap());
}
fn prime_rollback(source: &Emulator) {
    let mut m = source.clone();
    let delta = 3420 + 660 - m.bus.now.get() % 3420;
    advance(&mut m, delta);
    m.bus.cartridge.initial.pc = 0x83fffe;
    let before = m.clone();
    assert!(m.restart_cpu().is_err());
    assert_eq!(m, before);
}
fn clear_reads(source: &Emulator, digest: &mut Sha256) {
    let mut m = source.clone();
    let mut pending = None;
    for _ in 0..200 {
        if let Step::Waiting { request, .. } = service(&mut m, Processor::Master, false)
            && request.write.is_none()
            && request.width == Width::Word
            && matches!(
                request.address,
                0x20004014 | 0x20004016 | 0x20004018 | 0x2000401a | 0x2000401c
            )
        {
            pending = Some(request);
            break;
        }
        service(&mut m, Processor::Master, true);
    }
    let request = pending.expect("IRQ read did not wait");
    let before = snapshot(&m);
    service(&mut m, Processor::Master, false);
    assert_eq!(snapshot(&m), before);
    future(&m, digest);
    let mut read = false;
    for _ in 0..20 {
        if matches!(
            service(&mut m, Processor::Master, true),
            Step::Instruction { opcode: 0x6211, .. }
        ) {
            read = true;
            break;
        }
    }
    assert!(read);
    assert_eq!(snapshot(&m), before);
    assert_eq!(
        m.synthetic_x32().unwrap().registers(Processor::Master).r[2],
        0xffffa55a
    );
    future(&m, digest);
    let mut ack = false;
    for _ in 0..20 {
        if let Step::Waiting { request: write, .. } = service(&mut m, Processor::Master, false)
            && write.address == request.address
            && write.write == Some(0)
        {
            ack = true;
            break;
        }
        service(&mut m, Processor::Master, true);
    }
    assert!(ack);
    assert_eq!(snapshot(&m), before);
    future(&m, digest);
    service(&mut m, Processor::Master, true);
    let bit = match request.address {
        0x20004014 => 16,
        0x20004016 => 8,
        0x20004018 => 4,
        0x2000401a => 2,
        _ => 1,
    };
    assert_eq!(
        snapshot(&m).latched,
        [before.latched[0] & !bit, before.latched[1]]
    );
    assert_eq!(snapshot(&m).history, before.history);
    let mut rte = false;
    for _ in 0..40 {
        match service(&mut m, Processor::Master, true) {
            Step::Instruction { opcode: 0x002b, .. } => rte = true,
            Step::Instruction { opcode: 9, .. } if rte => {
                assert_eq!(
                    m.synthetic_x32().unwrap().registers(Processor::Master).pc,
                    0x21e
                );
                future(&m, digest);
                return;
            }
            _ => {}
        }
    }
    panic!("IRQ handler did not return");
}
fn long_transfer(m: &mut Emulator, address: u32, digest: &mut Sha256) {
    let mut seen = false;
    for _ in 0..200 {
        if let Step::Waiting { request, .. } = service(m, Processor::Master, false)
            && request.address == address
            && request.width == Width::Long
        {
            seen = true;
            break;
        }
        service(m, Processor::Master, true);
    }
    assert!(seen);
    future(m, digest);
    let before = m
        .synthetic_x32()
        .unwrap()
        .blank_video_snapshot()
        .unwrap()
        .framebuffer_hashes;
    service(m, Processor::Master, true);
    let partial = m
        .synthetic_x32()
        .unwrap()
        .blank_video_snapshot()
        .unwrap()
        .framebuffer_hashes;
    assert_ne!(before, partial);
    future(m, digest);
    service(m, Processor::Master, false);
    assert_eq!(
        partial,
        m.synthetic_x32()
            .unwrap()
            .blank_video_snapshot()
            .unwrap()
            .framebuffer_hashes
    );
    service(m, Processor::Master, true);
    assert_ne!(
        partial,
        m.synthetic_x32()
            .unwrap()
            .blank_video_snapshot()
            .unwrap()
            .framebuffer_hashes
    );
}
pub(super) fn contract() {
    let mut digest = Sha256::new();
    crate::x32::active_video_contract(&mut digest);
    crate::hardware::vdp::VdpMemory::composite_opacity_contract(&mut digest);
    let mut m = fixture::fresh_active();
    long_transfer(&mut m, 0x24000000, &mut digest);
    long_transfer(&mut m, 0x04000004, &mut digest);
    to_pc(&mut m, Processor::Master, 0x21e);
    assert_eq!(
        m.synthetic_x32()
            .unwrap()
            .blank_video_snapshot()
            .unwrap()
            .bitmap,
        0x81
    );
    future(&m, &mut digest);
    for word in [0x8004, 0x8104, 0x8700, 0x8c81] {
        guest(&mut m, 0xc00004, ByteLanes::Both, Some(word));
    }
    let (line, opaque) = m
        .bus
        .vdp
        .prepare_composite_line(0, Region::NtscUs, None)
        .unwrap();
    assert_eq!(line.colors().len(), 320);
    assert!(!opaque.iter().any(|p| *p));
    let begin = m.bus.now.get();
    advance(&mut m, 896040 - begin % 896040 + 224 * 3420);
    assert_eq!(m.framebuffer_dimensions(), (320, 224));
    assert!(m.framebuffer_available());
    assert!(m.frame_ready());
    for (i, pixel) in m.framebuffer().as_chunks::<4>().0.iter().enumerate() {
        assert_eq!(
            pixel,
            if i / 320 >= 4 && i % 320 < 8 {
                &[0, 0, 0, 255]
            } else {
                &[255, 0, 0, 255]
            }
        );
    }
    palette_edges(&m);
    prime_rollback(&m);
    clear_reads(&m, &mut digest);
    future(&m, &mut digest);
    let before = m.clone();
    let mut bad = m.encode_frontend_state().unwrap();
    let p = bad.windows(8).rposition(|b| b == b"X32ACT01").unwrap() + 12;
    bad[p] ^= 1;
    assert!(m.decode_frontend_state(&bad).is_err());
    assert_eq!(m, before);
    let old = fixture::fresh(false).encode_frontend_state().unwrap();
    assert!(m.decode_frontend_state(&old).is_err());
    assert_eq!(m, before);
    m.clear_frame_ready();
    assert!(!m.frame_ready());
    let now = m.bus.now;
    assert_eq!(
        m.synthetic_x32().unwrap().active_video_clock(),
        Some(now.get())
    );
    let mut skip = m.clone();
    let skip_ticks = 10 * 896040 + 5000 - skip.bus.now.get() % 896040;
    advance(&mut skip, skip_ticks);
    assert_eq!(
        skip.synthetic_x32().unwrap().active_video_clock(),
        Some(skip.bus.now.get())
    );
    assert!(!skip.framebuffer_available());
    let at = MasterTicks::new(skip.bus.now.get());
    assert_eq!(skip.bus.vdp.now(), at);
    future(&skip, &mut digest);
    let mut reset = m.clone();
    reset.reset();
    assert_eq!(
        reset.synthetic_x32().unwrap().active_video_clock(),
        Some(reset.bus.now.get())
    );
    future(&reset, &mut digest);
    let receipt = digest
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    #[cfg(not(target_arch = "wasm32"))]
    println!("X32_445_VIDEO={receipt}");
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_test::console_log!("X32_445_VIDEO={receipt}");
    palette::contract();
    frame_byte::contract();
}
