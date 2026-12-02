use super::*;

fn cached(model: &InstructionModel, role: Processor, operation: Request) -> u32 {
    let request = Request {
        address: operation.address & !0x20000000,
        write: None,
        ..operation
    };
    let video = model.video.as_ref().unwrap();
    match model.cache.as_ref().unwrap()[role.index()]
        .clone()
        .read_framebuffer(video, request, &mut false, false)
    {
        Reply::Ready(value) => value,
        reply => panic!("{reply:?}"),
    }
}

pub(in crate::x32) fn contract(digest: &mut Sha256) {
    for role in [Processor::Master, Processor::Slave] {
        for alias in [0x04000000, 0x24000000] {
            for (offset, width, value) in [
                (0, Width::Byte, 0),
                (3, Width::Byte, 0),
                (6, Width::Word, 0),
                (12, Width::Long, 0x00120034),
            ] {
                for authorized in [true, false] {
                    let operation = request(alias + offset, width, Some(value));
                    let mut model = fresh_read(operation, 0x11);
                    for _ in 0..96 {
                        if model.registers(role).pc == 0x114 {
                            break;
                        }
                        model.advance(role, true).unwrap();
                    }
                    assert_eq!(model.registers(role).pc, 0x114);
                    let old = cached(&model, role, operation);
                    crate::x32::cache::age_write_line(
                        &mut model.cache.as_mut().unwrap()[role.index()],
                        operation.address,
                    );
                    let local_cache = model.cache.as_ref().unwrap()[role.index()].clone();
                    let peer_cache = model.cache.as_ref().unwrap()[1 - role.index()].clone();
                    if !authorized {
                        model.video.as_mut().unwrap().set_fm(false).unwrap();
                    }
                    for _ in 0..16 {
                        if matches!(model.advance(role, false).unwrap(), Step::Waiting { request, token: 1 } if request == operation)
                        {
                            break;
                        }
                    }
                    assert_eq!(model.pending[role.index()], Some(operation));
                    assert_eq!(model.cache.as_ref().unwrap()[role.index()], local_cache);
                    assert_eq!(cached(&model, role, operation), old);
                    let before = model.clone();
                    assert_eq!(
                        port(&mut model, role, true).poll(operation, 2),
                        Reply::Fault(BusError::InvalidContinuation)
                    );
                    assert_eq!(model, before);
                    let wrong = Request {
                        write: Some(value ^ 1),
                        ..operation
                    };
                    assert_eq!(
                        port(&mut model, role, true).poll(wrong, 1),
                        Reply::Fault(BusError::InvalidContinuation)
                    );
                    assert_eq!(model, before);
                    for beat in 0..if width == Width::Long { 2 } else { 1 } {
                        fresh_roundtrip(&model, operation, 0x11, role, digest);
                        let before = model.clone();
                        assert!(matches!(
                            model.advance(role, false).unwrap(),
                            Step::Waiting { .. }
                        ));
                        assert_eq!(model, before);
                        let step = model.advance(role, true).unwrap();
                        if width == Width::Long && beat == 0 {
                            assert!(
                                matches!(step, Step::Waiting { request, token: 1 } if request == operation)
                            );
                            assert_eq!(cached(&model, role, operation), old);
                            assert_eq!(model.cache.as_ref().unwrap()[role.index()], local_cache);
                            let before = model.clone();
                            assert_eq!(
                                model.video.as_mut().unwrap().set_fm(!authorized),
                                Err(BusError::VideoBusy)
                            );
                            assert_eq!(model, before);
                        } else {
                            assert!(matches!(step, Step::Instruction { .. }));
                        }
                    }
                    assert_eq!(
                        cached(&model, role, operation),
                        if alias < 0x20000000 { value } else { old }
                    );
                    assert_eq!(model.cache.as_ref().unwrap()[1 - role.index()], peer_cache);
                    model.video.as_mut().unwrap().set_fm(true).unwrap();
                    let video = model.video.as_ref().unwrap();
                    let index = (offset / 2) as usize;
                    let bank = &video.banks[usize::from(video.frame_draw_bank())];
                    let backing = match width {
                        Width::Byte => u32::from(if offset & 1 == 0 {
                            bank[index] >> 8
                        } else {
                            bank[index] & 255
                        }),
                        Width::Word => u32::from(bank[index]),
                        Width::Long => u32::from(bank[index]) << 16 | u32::from(bank[index + 1]),
                    };
                    let expected = if authorized && width != Width::Byte {
                        value
                    } else {
                        old
                    };
                    assert_eq!(backing, expected);
                    fresh_roundtrip(&model, operation, 0x11, role, digest);
                }
            }
        }
    }
}
