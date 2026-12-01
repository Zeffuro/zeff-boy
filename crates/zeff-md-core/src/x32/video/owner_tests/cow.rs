use super::*;
use crate::x32::PostInstructionClockPolicy;

fn shared(a: &Video, b: &Video, expected: [bool; 2]) {
    for (bank, expected) in expected.into_iter().enumerate() {
        assert_eq!(Arc::ptr_eq(&a.banks[bank], &b.banks[bank]), expected);
    }
}

fn store(video: &mut Video, side: Side, address: u32, value: u32) {
    video
        .access(side, request(address, Width::Word, Some(value)))
        .unwrap();
}

fn storage() {
    for bank in [0_u8, 1] {
        let mut blank = Video::new(config(), false).unwrap();
        blank.fs = 1 - bank;
        let before = blank.clone();
        let nested = before.clone();
        blank
            .read(Side::Main, request(0x840000, Width::Word, None))
            .unwrap();
        store(&mut blank, Side::Sh2, 0x24000000, 1);
        shared(&blank, &before, [true; 2]);
        store(&mut blank, Side::Main, 0x840000, 0x1234);
        shared(&blank, &before, [bank != 0, bank != 1]);
        assert_eq!(before.banks[usize::from(bank)][0], 0);
        shared(&before, &nested, [true; 2]);

        let mut fill = before.clone();
        store(&mut fill, Side::Main, 0xa15184, 1);
        store(&mut fill, Side::Main, 0xa15186, 0x20ff);
        store(&mut fill, Side::Main, 0xa15188, 0x55aa);
        shared(&fill, &before, [true; 2]);
        fill.advance(12);
        shared(&fill, &before, [true; 2]);
        fill.advance(1);
        shared(&fill, &before, [bank != 0, bank != 1]);
        assert_eq!(fill.banks[usize::from(bank)][0x20ff], 0x55aa);
        assert_eq!(fill.banks[usize::from(bank)][0x2000], 0x55aa);
        assert_eq!(before.banks[usize::from(bank)][0x20ff], 0);

        for processor in 0..2 {
            let mut active = Video::new(config(), false).unwrap();
            active
                .enable_active(crate::x32::ActiveVideoConfig {
                    unused_bitmap_lower: 0,
                    unused_frame_upper: 0,
                    undefined_irq_clear_word: 0,
                })
                .unwrap();
            active.set_fm(true).unwrap();
            store(&mut active, Side::Sh2, 0x2000410a, u32::from(1 - bank));
            assert_eq!(active.frame_draw_bank(), bank);
            let before = active.clone();
            assert_eq!(
                active.access(Side::Sh2, request(0x24000001, Width::Word, Some(1))),
                Err(BusError::VideoUnavailable)
            );
            shared(&active, &before, [true; 2]);
            for width in [Width::Byte, Width::Word] {
                let mut word = active.clone();
                word.access(Side::Sh2, request(0x24000000, width, Some(0)))
                    .unwrap();
                shared(&word, &before, [bank != 0, bank != 1]);
                assert_eq!(word, active);
            }
            let read = request(0x24000000, Width::Long, None);
            assert_eq!(active.active_beat(processor, read), Ok(None));
            shared(&active, &before, [true; 2]);
            assert_eq!(active.active_beat(processor, read), Ok(Some(0)));
            shared(&active, &before, [true; 2]);
            let write = request(0x24000000, Width::Long, Some(0x12345678));
            assert_eq!(active.active_beat(processor, write), Ok(None));
            shared(&active, &before, [bank != 0, bank != 1]);
            let partial = active.clone();
            assert_eq!(&partial.banks[usize::from(bank)][..2], &[0x1234, 0]);
            assert_eq!(
                active.active_beat(
                    processor,
                    Request {
                        write: Some(0),
                        ..write
                    },
                ),
                Err(BusError::InvalidContinuation)
            );
            assert_eq!(active, partial);
            shared(&active, &partial, [true; 2]);
            assert_eq!(active.active_beat(processor, write), Ok(Some(0)));
            assert_eq!(&active.banks[usize::from(bank)][..2], &[0x1234, 0x5678]);
            assert_eq!(&partial.banks[usize::from(bank)][..2], &[0x1234, 0]);
            assert_eq!(&before.banks[usize::from(bank)][..2], &[0, 0]);
        }
    }
}

fn codec() {
    let operation = request(0x24000000, Width::Word, Some(0x1234));
    let mut model = fresh(operation, true);
    let original = model.clone();
    let nested = original.clone();
    let bytes = model.encode_state().unwrap();
    let mut trailing = bytes.clone();
    trailing.push(0xff);
    for bad in [&bytes[..bytes.len() - 1], trailing.as_slice()] {
        assert!(model.decode_state(bad).is_err());
        assert_eq!(model, original);
        assert!(Arc::ptr_eq(&model.sdram, &original.sdram));
        shared(
            model.video.as_ref().unwrap(),
            original.video.as_ref().unwrap(),
            [true; 2],
        );
    }
    model.decode_state(&bytes).unwrap();
    assert_eq!(model.encode_state().unwrap(), bytes);
    assert!(!Arc::ptr_eq(&model.sdram, &original.sdram));
    shared(
        model.video.as_ref().unwrap(),
        original.video.as_ref().unwrap(),
        [false; 2],
    );
    main_write(&mut model, 0x840000, Width::Word, 0x1234);
    let mut changed = original.clone();
    main_write(&mut changed, 0x840000, Width::Word, 0x5678);
    Arc::make_mut(&mut changed.sdram)[0] = 0x99;
    assert_eq!(model.sdram[0], 0);
    assert_eq!(model.video.as_ref().unwrap().banks[1][0], 0x1234);
    assert_eq!(original, nested);
    assert_eq!(original.video.as_ref().unwrap().banks[1][0], 0);
}

fn firmware(slave: bool) -> Vec<u8> {
    let mut boot = vec![0; 0x180];
    for (offset, value) in [
        (0, 0x100_u32),
        (4, 0x2603fff0),
        (0x140, 0x26000000),
        (0x144, 0x24000000),
    ] {
        boot[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
    }
    let program: &[u16] = if slave {
        &[0xaffe, 9]
    } else {
        &[0xd10f, 0xd210, 0xe055, 0x2102, 0x2201, 0x001b]
    };
    for (index, opcode) in program.iter().enumerate() {
        boot[0x100 + index * 2..0x102 + index * 2].copy_from_slice(&opcode.to_be_bytes());
    }
    boot
}

fn clocked() -> InstructionModel {
    let mut model = InstructionModel::new(
        firmware(false),
        firmware(true),
        vec![0; SDRAM_BYTES],
        [0; 16],
    )
    .unwrap();
    model.bind_cartridge(vec![0; 0x1000].into()).unwrap();
    model.enable_cache().unwrap();
    model.enable_initialization().unwrap();
    model.enable_control_boundary(vec![0; 256], 0x24).unwrap();
    model
        .enable_startup_boundary(crate::x32::StartupPolicy::CompatibleActiveTimersQuiescentAdapter)
        .unwrap();
    model
        .enable_pwm_boundary(crate::x32::PwmPolicy::RestartPhaseOnProgramming { status_unused: 0 })
        .unwrap();
    model.enable_main_boundary(0).unwrap();
    model.enable_blank_video(config(), false).unwrap();
    model
        .enable_post_instruction_clock(
            PostInstructionClockPolicy::FunctionalPostInstructionMinimumAndGrantStalls,
            0,
        )
        .unwrap();
    model.write_main_control(0xa15101, 1).unwrap();
    model.write_main_control(0xa15101, 3).unwrap();
    configure_bus_controllers(&mut model);
    assert_eq!(
        port(&mut model, Processor::Master, true).begin(request(
            0xffff8446,
            Width::Word,
            Some(0xffff),
        )),
        Reply::Ready(0)
    );
    main_write(&mut model, 0xa15100, Width::Byte, 0xa4);
    model.finish_post_instruction(0, 0, None, None).unwrap();
    model.validate_owner().unwrap();
    model
}

fn rollback() {
    let baseline = clocked();
    let mut witness = baseline.clone();
    let mut saw_ram = false;
    let mut saw_frame = false;
    let mut fault = None;
    for now in 1..=700 {
        let result = witness.finish_post_instruction(now, 1, None, None);
        saw_ram |= witness.sdram[3] == 0x55;
        saw_frame |= witness.video.as_ref().unwrap().banks[1][0] == 0x55;
        if let Err(error) = result {
            fault = Some(error.fault);
            break;
        }
    }
    assert!(saw_ram && saw_frame);
    assert!(fault.is_some());
    let mut model = baseline.clone();
    let error = model
        .finish_post_instruction(700, 700, None, None)
        .unwrap_err();
    assert_eq!(Some(error.fault), fault);
    assert_eq!(error.fault.pc, 0x10a);
    assert_eq!(model.cpus, baseline.cpus);
    assert_eq!(model.sdram, baseline.sdram);
    assert!(Arc::ptr_eq(&model.sdram, &baseline.sdram));
    assert_eq!(
        model.video.as_ref().unwrap().banks,
        baseline.video.as_ref().unwrap().banks
    );
    shared(
        model.video.as_ref().unwrap(),
        baseline.video.as_ref().unwrap(),
        [true; 2],
    );
    assert_eq!(model.video.as_ref().unwrap().elapsed(), 300);
    model.validate_owner().unwrap();

    let mut fill = baseline.clone();
    let video = fill.video.as_mut().unwrap();
    store(video, Side::Sh2, 0x20004104, 1);
    store(video, Side::Sh2, 0x20004106, 0x20ff);
    store(video, Side::Sh2, 0x20004108, 0x55aa);
    let before = fill.clone();
    let mut control = fill.video.as_ref().unwrap().clone();
    control.advance(300);
    assert!(fill.finish_post_instruction(700, 700, None, None).is_err());
    assert_eq!(fill.sdram, before.sdram);
    assert!(Arc::ptr_eq(&fill.sdram, &before.sdram));
    assert_eq!(fill.video, Some(control));
    shared(
        fill.video.as_ref().unwrap(),
        before.video.as_ref().unwrap(),
        [true, false],
    );
    assert!(before.video.as_ref().unwrap().busy());
    assert_eq!(before.video.as_ref().unwrap().banks[1][0x20ff], 0);
    assert_eq!(fill.video.as_ref().unwrap().banks[1][0], 0);
    fill.validate_owner().unwrap();
}

pub(super) fn contract() {
    storage();
    codec();
    rollback();
}
