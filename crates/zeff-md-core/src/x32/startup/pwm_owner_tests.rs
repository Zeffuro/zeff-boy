use super::*;
use zeff_sh2::bus::{Bus, Reply};

fn policy() -> pwm::Policy {
    pwm::Policy::RestartPhaseOnProgramming {
        status_unused: 0x1234,
    }
}
fn fresh(address: u32, value: u32) -> InstructionModel {
    let mut boot = vec![0; 0x180];
    for (offset, value) in [
        (0, 0x100_u32),
        (4, 0x2603fff0),
        (0x140, address),
        (0x144, value),
    ] {
        boot[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
    }
    for (i, op) in [0xd10f_u16, 0xd010, 0x2101, 0xaffe, 9]
        .into_iter()
        .enumerate()
    {
        boot[0x100 + i * 2..0x102 + i * 2].copy_from_slice(&op.to_be_bytes());
    }
    let mut model =
        InstructionModel::new(boot.clone(), boot, vec![0; SDRAM_BYTES], [0; 16]).unwrap();
    model.bind_cartridge(vec![0; 0x1000].into()).unwrap();
    model.enable_cache().unwrap();
    model.enable_initialization().unwrap();
    model.enable_control_boundary(vec![0; 256], 0).unwrap();
    model
        .enable_startup_boundary(Policy::CompatibleActiveTimersQuiescentAdapter)
        .unwrap();
    model.enable_pwm_boundary(policy()).unwrap();
    model.write_main_control(0xa15101, 1).unwrap();
    model.write_main_control(0xa15101, 3).unwrap();
    model
}
fn request(address: u32, width: Width, write: Option<u32>) -> Request {
    Request {
        address,
        width,
        kind: AccessKind::Data,
        write,
    }
}
fn write(model: &mut InstructionModel, address: u32, value: u32) {
    assert_eq!(
        tests::port(model, 0, true).begin(request(address, Width::Word, Some(value))),
        Reply::Ready(0)
    );
}
fn restored(model: &InstructionModel, address: u32, value: u32, digest: &mut Sha256) {
    let bytes = model.encode_state().unwrap();
    let mut copy = fresh(address, value);
    copy.decode_state(&bytes).unwrap();
    assert_eq!(copy, *model);
    let mut expected = model.clone();
    for i in 0..12 {
        let clocks = 1 + i * 3;
        copy.advance_initialization_clocks(clocks).unwrap();
        expected.advance_initialization_clocks(clocks).unwrap();
        let role = if i & 1 == 0 {
            Processor::Master
        } else {
            Processor::Slave
        };
        assert_eq!(
            copy.advance(role, i % 3 != 0),
            expected.advance(role, i % 3 != 0)
        );
        assert_eq!(copy, expected);
        digest.update(copy.encode_state().unwrap());
    }
    let tag = bytes
        .windows(8)
        .position(|bytes| bytes == b"X32PWM01")
        .unwrap();
    let mut bad = bytes;
    bad[tag] ^= 1;
    let before = copy.clone();
    assert!(copy.decode_state(&bad).is_err());
    assert_eq!(copy, before);
}
pub(in crate::x32) fn contract() {
    super::pwm_consensus_tests::contract();
    let mut digest = Sha256::new();
    pwm::contract(&mut digest);
    let mut enqueue = fresh(0x20004034, 2);
    write(&mut enqueue, 0x20004034, 1);
    for _ in 0..3 {
        tests::retire(&mut enqueue, Processor::Master);
    }
    tests::pending(&mut enqueue, Processor::Master, 0x20004034);
    let saved = enqueue.encode_state().unwrap();
    let mut replay = fresh(0x20004034, 2);
    replay.decode_state(&saved).unwrap();
    for _ in 0..2 {
        assert!(matches!(
            replay.advance(Processor::Master, false).unwrap(),
            Step::Waiting { .. }
        ));
        assert_eq!(replay.pwm_snapshot().unwrap().queued, [1, 0]);
    }
    tests::retire(&mut replay, Processor::Master);
    tests::retire(&mut replay, Processor::Master);
    assert_eq!(replay.pwm_snapshot().unwrap().queued, [2, 0]);
    write(&mut replay, 0x2000401c, 0xffff);
    write(&mut replay, 0x20004030, 5);
    write(&mut replay, 0x20004032, 2);
    replay.advance_initialization_clocks(1).unwrap();
    assert_eq!(replay.pwm_snapshot().unwrap().effective_widths, [0, 0]);
    assert_eq!(replay.pwm_snapshot().unwrap().queued, [1, 0]);
    replay.advance_initialization_clocks(1).unwrap();
    assert_eq!(replay.pwm_snapshot().unwrap().effective_widths, [1, 0]);
    assert_eq!(replay.pwm_snapshot().unwrap().queued, [0, 0]);
    digest.update(replay.encode_state().unwrap());
    let mut epoch = fresh(0x20004030, 0x105);
    write(&mut epoch, 0x20004030, 0x105);
    let encoded = epoch.encode_state().unwrap();
    let offset = encoded
        .windows(8)
        .position(|bytes| bytes == b"X32PWM01")
        .unwrap()
        + 8;
    for edits in [
        &[(7, 1)][..],
        &[(10, 1), (11, 1)][..],
        &[(9, 1), (10, 1)][..],
    ] {
        let mut corrupt = encoded.clone();
        for &(index, value) in edits {
            corrupt[offset + index] = value;
        }
        let before = epoch.clone();
        assert!(epoch.decode_state(&corrupt).is_err());
        assert_eq!(epoch, before);
    }
    for role in [Processor::Master, Processor::Slave] {
        let mut model = fresh(0x20004030, 0x105);
        for _ in 0..3 {
            tests::retire(&mut model, role);
        }
        let pending = tests::pending(&mut model, role, 0x20004030);
        let before = model.pwm_snapshot().unwrap();
        let state = model.encode_state().unwrap();
        for grant in [false, true] {
            let mut copy = fresh(0x20004030, 0x105);
            copy.decode_state(&state).unwrap();
            let mut expected = model.clone();
            assert_eq!(copy.advance(role, grant), expected.advance(role, grant));
            assert_eq!(copy, expected);
            if !grant {
                assert_eq!(copy.pwm_snapshot().unwrap(), before);
            }
            digest.update(copy.encode_state().unwrap());
        }
        let mut wrong = pending;
        wrong.write = Some(5);
        let before_model = model.clone();
        assert_eq!(
            tests::port(&mut model, role.index(), true).poll(wrong, 1),
            Reply::Fault(BusError::InvalidContinuation)
        );
        assert_eq!(model, before_model);
        tests::retire(&mut model, role);
        assert_eq!(model.pwm_snapshot().unwrap().control, 0x105);
        write(&mut model, 0x20004032, 1047);
        for sample in [0, 1, 4095] {
            write(&mut model, 0x20004034, sample);
        }
        write(&mut model, 0x20004036, 123);
        model.advance_initialization_clocks(1051).unwrap();
        restored(&model, 0x20004030, 0x105, &mut digest);
        for request in [
            request(0x2000401c, Width::Word, Some(0)),
            request(0x20004001, Width::Byte, Some(1)),
            request(0x20004030, Width::Word, Some(0x185)),
        ] {
            let before = model.clone();
            assert!(matches!(
                tests::port(&mut model, role.index(), true).begin(request),
                Reply::Fault(_)
            ));
            assert_eq!(model, before);
        }
        write(&mut model, 0x20004016, 0xffff);
        model.reset_synthetic();
        let reset = model.pwm_snapshot().unwrap();
        assert_eq!(reset.control, 0);
        assert!(
            !model
                .startup
                .as_ref()
                .unwrap()
                .pwm
                .as_ref()
                .unwrap()
                .source_history()
        );
        model.encode_state().unwrap();
    }
    let mut model = fresh(0x2000401c, 0xffff);
    write(&mut model, 0x20004030, 0x105);
    write(&mut model, 0x20004032, 2);
    for _ in 0..3 {
        tests::retire(&mut model, Processor::Master);
    }
    tests::pending(&mut model, Processor::Master, 0x2000401c);
    model.advance_initialization_clocks(1).unwrap();
    assert!(model.advance(Processor::Master, true).is_err());
    restored(&model, 0x2000401c, 0xffff, &mut digest);
    let receipt = digest
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join("");
    #[cfg(not(target_arch = "wasm32"))]
    println!("X32_437_PWM={receipt}");
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_test::console_log!("X32_437_PWM={receipt}");
}
