use super::*;
use crate::x32::video::system::{DREQ_STATE_TAG, System};

const CONTROL: u32 = 0xa15106;
const LENGTH: u32 = System::MAIN_DREQ_LENGTH;
const FIFO: u32 = System::MAIN_DREQ_FIFO;

fn board() -> InstructionModel {
    let mut model = fresh(request(0x20004010, Width::Word, None), false);
    model
        .enable_hint_vector(HintVectorConfig {
            policy: HintVectorPolicy::FunctionalRetainedDataWords,
            initial: 0,
        })
        .unwrap();
    model.write_main_control(0xa15101, 1).unwrap();
    model.write_main_control(0xa15101, 3).unwrap();
    configure_bus_controllers(&mut model);
    model
}

fn main_read(model: &InstructionModel, address: u32, width: Width, value: u32) {
    assert_eq!(model.read_main_mapping(address, width), Some(Ok(value)));
}

fn sh2_read(model: &mut InstructionModel, address: u32, width: Width, value: u32) {
    let read = request(address, width, None);
    assert_eq!(
        port(model, Processor::Master, true).begin(read),
        Reply::Ready(value)
    );
}

fn pop(model: &mut InstructionModel, expected: Option<u16>) {
    let system = model.system.as_mut().unwrap();
    assert_eq!(system.dreq_ready(), expected.is_some());
    assert_eq!(system.pop_dreq_word(), expected);
}

fn transfer_word(model: &mut InstructionModel, value: u32) {
    main_write(model, FIFO, Width::Word, value);
}

fn restore(model: &InstructionModel) -> InstructionModel {
    let bytes = model.encode_state().unwrap();
    let mut fresh = board();
    fresh.decode_state(&bytes).unwrap();
    assert!(fresh == *model);
    assert_eq!(fresh.encode_state().unwrap(), bytes);
    fresh
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn dreq_fifo_blocks_and_length() {
    let mut model = board();
    let legacy = model.encode_state().unwrap();
    transfer_word(&mut model, 0x1234);
    assert_eq!(model.encode_state().unwrap(), legacy);
    main_write(&mut model, LENGTH, Width::Word, 15);
    main_read(&model, LENGTH, Width::Word, 12);
    main_write(&mut model, CONTROL + 1, Width::Byte, 4);
    main_read(&model, CONTROL, Width::Word, 4);
    sh2_read(&mut model, 0x20004006, Width::Word, 0x4004);
    sh2_read(&mut model, 0x20004007, Width::Byte, 4);
    for (index, word) in [0x2345, 0x6789, 0xabcd].into_iter().enumerate() {
        transfer_word(&mut model, word);
        main_read(&model, LENGTH, Width::Word, 11 - index as u32);
        pop(&mut model, None);
    }
    sh2_read(&mut model, 0x20004010, Width::Word, 9);
    let mut restored = restore(&model);
    for current in [&mut model, &mut restored] {
        for word in [0x1010, 0x2020, 0x3030, 0x4040, 0x5050] {
            transfer_word(current, word);
        }
        main_read(current, CONTROL, Width::Word, 0x84);
        main_read(current, CONTROL, Width::Byte, 0);
        main_read(current, CONTROL + 1, Width::Byte, 0x84);
        sh2_read(current, 0x20004006, Width::Word, 0x4004);
        let full = current.encode_state().unwrap();
        transfer_word(current, 0xffff);
        main_read(current, LENGTH, Width::Word, 4);
        assert_eq!(current.encode_state().unwrap(), full);
        pop(current, Some(0x2345));
        pop(current, Some(0x6789));
        pop(current, Some(0xabcd));
        main_read(current, CONTROL, Width::Word, 0x84);
        pop(current, Some(0x1010));
        main_read(current, CONTROL, Width::Word, 4);
        for word in [0x6171, 0x6272, 0x6373, 0x6474] {
            transfer_word(current, word);
        }
        main_read(current, LENGTH, Width::Word, 0);
        main_read(current, CONTROL, Width::Word, 0x80);
        sh2_read(current, 0x20004006, Width::Word, 0x4000);
        transfer_word(current, 0xffff);
        pop(current, Some(0x2020));
    }
    assert!(restored == model);
    let mut restored = restore(&model);
    for current in [&mut model, &mut restored] {
        for word in [0x3030, 0x4040, 0x5050, 0x6171, 0x6272, 0x6373, 0x6474] {
            pop(current, Some(word));
        }
        main_read(current, CONTROL, Width::Word, 0);
        pop(current, None);
    }
    assert!(restored == model);
    assert_eq!(model.encode_state().unwrap(), legacy);
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn dreq_fifo_abort_and_reject_invalid_state() {
    let mut model = board();
    let mut idle = model.clone();
    let rejected = request(CONTROL, Width::Word, Some(2));
    let before = model.encode_state().unwrap();
    assert_eq!(
        model.write_main_special(rejected),
        Err(BusError::VideoUnavailable)
    );
    assert_eq!(model.encode_state().unwrap(), before);
    main_write(&mut model, LENGTH, Width::Word, 8);
    main_write(&mut model, CONTROL, Width::Word, 5);
    main_read(&model, CONTROL, Width::Word, 5);
    assert!(model.rom_rv());
    for word in 0..5 {
        transfer_word(&mut model, word);
    }
    for invalid in [
        request(CONTROL, Width::Word, Some(2)),
        request(CONTROL, Width::Byte, Some(0x80)),
        request(LENGTH, Width::Word, Some(4)),
        request(FIFO, Width::Long, Some(1)),
        request(FIFO, Width::Word, None),
        Request {
            kind: AccessKind::Fetch,
            ..request(FIFO, Width::Word, Some(1))
        },
    ] {
        let before = model.encode_state().unwrap();
        assert_eq!(
            model.preflight_main_special(invalid),
            Err(BusError::VideoUnavailable)
        );
        assert_eq!(model.encode_state().unwrap(), before);
    }
    let direct = request(System::SH2_DREQ_FIFO, Width::Word, None);
    assert!(matches!(
        port(&mut model, Processor::Slave, true).begin(direct),
        Reply::Fault(_)
    ));
    model.advance_initialization_clocks(4).unwrap();
    let active = model.encode_state().unwrap();
    let offset = active
        .windows(DREQ_STATE_TAG.len())
        .position(|tag| tag == DREQ_STATE_TAG)
        .unwrap();
    let old = model.clone();
    for (field, invalid) in [(0, 0), (1, 4), (2, 2), (3, 3), (4, 4), (5, 4)] {
        let mut malformed = active.clone();
        malformed[offset + DREQ_STATE_TAG.len() + field] = invalid;
        assert!(model.decode_state(&malformed).is_err());
        assert!(model == old);
    }
    let rv = offset - b"X32RV001".len();
    assert_eq!(&active[rv..offset], b"X32RV001");
    let mut malformed = active;
    malformed[rv - 2..rv].copy_from_slice(&0xfffcu16.to_le_bytes());
    malformed[offset + DREQ_STATE_TAG.len() + 1] = 0;
    malformed[offset + DREQ_STATE_TAG.len() + 3] = 2;
    malformed[offset + DREQ_STATE_TAG.len() + 5] = 0;
    assert!(model.decode_state(&malformed).is_err());
    assert!(model == old);
    main_write(&mut model, CONTROL + 1, Width::Byte, 1);
    main_read(&model, CONTROL, Width::Word, 1);
    main_read(&model, LENGTH, Width::Word, 3);
    pop(&mut model, None);
    let mut restored = restore(&model);
    let unaligned_restart = request(CONTROL, Width::Word, Some(4));
    assert_eq!(
        restored.write_main_special(unaligned_restart),
        Err(BusError::VideoUnavailable)
    );
    main_write(&mut restored, LENGTH, Width::Word, 4);
    main_write(&mut restored, CONTROL, Width::Word, 4);
    assert!(!restored.rom_rv());
    for word in [0x1234, 0x5678, 0x9abc, 0xdef0] {
        transfer_word(&mut restored, word);
    }
    for word in [0x1234, 0x5678, 0x9abc, 0xdef0] {
        pop(&mut restored, Some(word));
    }
    idle.advance_initialization_clocks(4).unwrap();
    assert!(restored.encode_state().unwrap() == idle.encode_state().unwrap());
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn dreq_fifo_zero_length_wraps() {
    let mut model = board();
    let idle = model.encode_state().unwrap();
    main_write(&mut model, LENGTH, Width::Word, 3);
    main_read(&model, LENGTH, Width::Word, 0);
    main_write(&mut model, CONTROL, Width::Word, 4);
    main_read(&model, CONTROL, Width::Word, 4);
    sh2_read(&mut model, 0x20004010, Width::Word, 0);
    let mut model = restore(&model);
    for base in (0..=u16::MAX).step_by(4) {
        for offset in 0..4 {
            transfer_word(&mut model, u32::from(base + offset));
            if base == 0 && offset == 0 {
                main_read(&model, LENGTH, Width::Word, 0xffff);
                model = restore(&model);
            }
        }
        for offset in 0..4 {
            pop(&mut model, Some(base + offset));
        }
    }
    main_read(&model, LENGTH, Width::Word, 0);
    main_read(&model, CONTROL, Width::Word, 0);
    sh2_read(&mut model, 0x20004010, Width::Word, 0);
    transfer_word(&mut model, 1);
    assert_eq!(model.encode_state().unwrap(), idle);
}
