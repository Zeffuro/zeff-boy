use super::*;
use crate::x32::{
    InstructionModel, Processor, SDRAM_BYTES, cache, control, initialization, startup,
};
use zeff_emu_common::save_state::StateWriter;
use zeff_sh2::Step;
use zeff_sh2::bus::{Bus, Reply};

fn config() -> BlankVideoConfig {
    BlankVideoConfig {
        policy: BlankVideoPolicy::FunctionalSevenPlusThreeWordsNextAddress,
        unused_main_upper: 0x24,
        unused_bitmap_upper: 0x12,
        unused_frame_lower: 0x80,
    }
}

fn request(address: u32, width: Width, write: Option<u32>) -> Request {
    Request {
        address,
        width,
        write,
        kind: AccessKind::Data,
    }
}

fn fresh(operation: Request, released: bool) -> InstructionModel {
    fresh_with_config(operation, released, config())
}
fn fresh_with_config(
    operation: Request,
    released: bool,
    config: BlankVideoConfig,
) -> InstructionModel {
    fresh_with_rom(operation, released, config, vec![0; 0x1000].into())
}
fn fresh_with_rom(
    operation: Request,
    released: bool,
    config: BlankVideoConfig,
    rom: Arc<[u8]>,
) -> InstructionModel {
    let boot = write_boot(operation);
    let mut model =
        InstructionModel::new(boot.clone(), boot, vec![0; SDRAM_BYTES], [0; 16]).unwrap();
    model.bind_cartridge(rom).unwrap();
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
    model.enable_blank_video(config, false).unwrap();
    if released {
        model.write_main_control(0xa15101, 1).unwrap();
        model.write_main_control(0xa15101, 3).unwrap();
    }
    model
}

fn write_boot(operation: Request) -> Vec<u8> {
    let mut boot = vec![0; 0x180];
    for (offset, value) in [
        (0, 0x100_u32),
        (4, 0x2603fff0),
        (0x140, operation.address),
        (0x144, operation.write.unwrap_or(0)),
    ] {
        boot[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
    }
    let transfer = match (operation.width, operation.write.is_some()) {
        (Width::Byte, true) => 0x2100,
        (Width::Word, true) => 0x2101,
        (Width::Long, true) => 0x2102,
        (Width::Byte, false) => 0x6010,
        (Width::Word, false) => 0x6011,
        (Width::Long, false) => 0x6012,
    };
    for (index, opcode) in [0xd10f_u16, 0xd010, transfer, 0xaffe, 9]
        .into_iter()
        .enumerate()
    {
        boot[0x100 + 2 * index..0x102 + 2 * index].copy_from_slice(&opcode.to_be_bytes());
    }
    boot
}

fn main_write(model: &mut InstructionModel, address: u32, width: Width, value: u32) {
    model
        .write_main_special(request(address, width, Some(value)))
        .unwrap();
}

fn configure_bus_controllers(model: &mut InstructionModel) {
    for role in [Processor::Master, Processor::Slave] {
        for (slot, value) in [1, 0xa8, 0x55, 0xab8, 0, 0, 0x59].into_iter().enumerate() {
            assert_eq!(
                port(model, role, true).begin(request(
                    0xffffffe0 + slot as u32 * 4,
                    Width::Long,
                    Some(0xa55a0000 | value),
                )),
                Reply::Ready(0)
            );
        }
    }
}

fn pending(model: &mut InstructionModel, role: Processor, operation: Request) {
    let mut granted = false;
    for _ in 0..32 {
        match model.advance(role, granted).unwrap() {
            Step::Waiting { request, token } if request == operation => {
                assert_eq!(token, 1);
                assert!(model.video.as_ref().unwrap().pending[role.index()]);
                return;
            }
            _ => granted = true,
        }
    }
    panic!("bounded VIDEO pending request");
}

fn port(model: &mut InstructionModel, role: Processor, granted: bool) -> Port<'_> {
    let index = role.index();
    let dreq_available = model.has_rom_rv();
    let handover = model.video_handover_available(Some(index));
    let upper = model.control.as_ref().unwrap().unused | 2;
    Port {
        inner: startup::Port {
            inner: control::Port {
                inner: initialization::Port {
                    inner: cache::Port {
                        sdram_write_through: false,
                        rom_rv: false,
                        boot: &model.boot[index],
                        save: None,
                        cartridge: model.cartridge.as_deref().unwrap(),
                        binding: model.bindings[index],
                        sdram: &mut model.sdram,
                        communication: &mut model.communication,
                        pending: &mut model.pending[index],
                        cache: &mut model.cache.as_mut().unwrap()[index],
                        granted,
                    },
                    controller: model.initialization.as_mut().unwrap(),
                    processor: index,
                },
                control: model.control.as_mut().unwrap(),
                processor: index,
            },
            startup: model.startup.as_mut().unwrap(),
            processor: index,
        },
        video: model.video.as_mut().unwrap(),
        system: model.system.as_ref().unwrap(),
        dreq_available,
        processor: index,
        upper,
        handover,
    }
}

fn finish(model: &mut InstructionModel, role: Processor, opcode: u16) {
    for _ in 0..16 {
        if let Step::Instruction { opcode: actual, .. } = model.advance(role, true).unwrap() {
            assert_eq!(actual, opcode);
            assert!(!model.video.as_ref().unwrap().pending[role.index()]);
            return;
        }
    }
    panic!("bounded VIDEO completion");
}

fn restored(model: &InstructionModel, operation: Request, role: Processor, digest: &mut Sha256) {
    let encoded = model.encode_state().unwrap();
    let mut copy = fresh(operation, true);
    copy.decode_state(&encoded).unwrap();
    assert_eq!(copy, *model);
    let mut original = model.clone();
    for granted in [false, false, true, false, true, true, false, true] {
        copy.advance_initialization_clocks(1).unwrap();
        original.advance_initialization_clocks(1).unwrap();
        assert_eq!(copy.advance(role, granted), original.advance(role, granted));
        assert_eq!(copy, original);
        digest.update(copy.encode_state().unwrap());
    }
}

fn malformed_fm(model: &InstructionModel, operation: Request, role: Processor) {
    let encoded = model.encode_state().unwrap();
    let video = encoded
        .windows(8)
        .position(|part| part == b"X32VID01")
        .unwrap()
        + 8;
    let control = encoded
        .windows(8)
        .position(|part| part == b"X32CTL01")
        .unwrap()
        + 8;
    for (offset, value) in [
        (video + 24 + role.index(), 0),
        (control + 5 + role.index(), 1),
    ] {
        let mut bad = encoded.clone();
        bad[offset] = value;
        let mut copy = fresh(operation, true);
        let before = copy.clone();
        assert!(copy.decode_state(&bad).is_err());
        assert_eq!(copy, before);
    }
}

fn held_fill() {
    let operation = request(0x20004108, Width::Word, Some(0x1234));
    let held = fresh(operation, false);
    let mut encoded = held.encode_state().unwrap();
    let offset = encoded
        .windows(8)
        .position(|part| part == b"X32VID01")
        .unwrap()
        + 8;
    let mut writer = StateWriter::new();
    held.video.as_ref().unwrap().write_state(&mut writer);
    let old_length = writer.into_bytes().len();
    let mut malformed = held.video.as_ref().unwrap().as_ref().clone();
    malformed
        .access(Side::Main, request(0xa15188, Width::Word, Some(0x1234)))
        .unwrap();
    let mut writer = StateWriter::new();
    malformed.write_state(&mut writer);
    encoded.splice(offset..offset + old_length, writer.into_bytes());
    let mut copy = fresh(operation, false);
    let before = copy.clone();
    assert!(copy.decode_state(&encoded).is_err());
    assert_eq!(copy, before);
}

pub(crate) fn contract(digest: &mut Sha256) {
    cow::contract();
    dreq::contract();
    module_contract();
    held_fill();
    for role in [Processor::Master, Processor::Slave] {
        for (width, value, initial_fm, opcode) in [
            (Width::Byte, 0xa6, false, 0x2100),
            (Width::Word, 0x2600, true, 0x2101),
        ] {
            let operation = request(0x20004000, width, Some(value));
            let mut model = fresh(operation, true);
            if initial_fm {
                main_write(&mut model, 0xa15100, Width::Byte, 0xa4);
            }
            pending(&mut model, role, operation);
            let before = model.clone();
            assert!(matches!(
                port(&mut model, role, true).poll(operation, 2),
                Reply::Fault(BusError::InvalidContinuation)
            ));
            assert_eq!(model, before);
            let mut wrong = operation;
            wrong.write = Some(value ^ 1);
            assert!(matches!(
                port(&mut model, role, true).poll(wrong, 1),
                Reply::Fault(BusError::InvalidContinuation)
            ));
            assert_eq!(model, before);
            assert!(matches!(
                port(&mut model, role, true).begin(operation),
                Reply::Fault(BusError::InvalidContinuation)
            ));
            assert_eq!(model, before);
            assert!(
                matches!(model.advance(role, false).unwrap(), Step::Waiting { request, .. } if request == operation)
            );
            assert_eq!(model.video.as_ref().unwrap().fm(), initial_fm);
            malformed_fm(&model, operation, role);
            restored(&model, operation, role, digest);
            finish(&mut model, role, opcode);
            assert_eq!(model.video.as_ref().unwrap().fm(), !initial_fm);
            assert_eq!(
                model.read_main_mapping(0xa15100, Width::Byte),
                Some(Ok(if initial_fm { 0x24 } else { 0xa4 }))
            );
            digest.update(model.encode_state().unwrap());
        }

        let operation = request(0x20004000, Width::Byte, None);
        let mut read = fresh(operation, true);
        main_write(&mut read, 0xa15100, Width::Byte, 0xa4);
        pending(&mut read, role, operation);
        restored(&read, operation, role, digest);
        finish(&mut read, role, 0x6010);
        assert_eq!(read.registers(role).r[0], 0xffffffa6);

        let operation = request(0x20004108, Width::Word, Some(0x5aa5));
        let mut fill = fresh(operation, true);
        main_write(&mut fill, 0xa15184, Width::Word, 0);
        main_write(&mut fill, 0xa15186, Width::Word, 0x20ff);
        main_write(&mut fill, 0xa15100, Width::Byte, 0xa4);
        pending(&mut fill, role, operation);
        restored(&fill, operation, role, digest);
        for _ in 0..2 {
            assert!(
                matches!(fill.advance(role, false).unwrap(), Step::Waiting { request, .. } if request == operation)
            );
            assert!(!fill.video.as_ref().unwrap().busy());
        }
        finish(&mut fill, role, 0x2101);
        assert_eq!(fill.blank_video_snapshot().unwrap().busy_remaining, 10);
        fill.advance_initialization_clocks(10).unwrap();
        assert_eq!(fill.blank_video_snapshot().unwrap().busy_remaining, 0);
        main_write(&mut fill, 0xa15100, Width::Byte, 0x24);
        assert_eq!(
            fill.read_main_mapping(0x8441fe, Width::Word),
            Some(Ok(0x5aa5))
        );
        assert_eq!(fill.blank_video_snapshot().unwrap().fill_start, 0x2000);
        digest.update(fill.encode_state().unwrap());
    }
}

#[path = "handover_tests.rs"]
mod handover_tests;
pub(in crate::x32) fn handover_contract(digest: &mut Sha256) {
    handover_tests::contract(digest);
}

fn module_contract() {
    let mut digest = Sha256::new();
    for role in [Processor::Master, Processor::Slave] {
        for (width, value, initial, opcode) in [
            (Width::Byte, 0x81, false, 0x2100),
            (Width::Word, 0x0100, true, 0x2101),
        ] {
            let operation = request(0x20004000, width, Some(value));
            let mut model = fresh(operation, true);
            main_write(
                &mut model,
                0xa15100,
                Width::Byte,
                if initial { 0xff } else { 1 },
            );
            assert_eq!(
                model.read_main_mapping(0xa15100, Width::Byte),
                Some(Ok(if initial { 0xa4 } else { 0x24 }))
            );
            pending(&mut model, role, operation);
            restored(&model, operation, role, &mut digest);
            finish(&mut model, role, opcode);
            assert_eq!(
                model.read_main_mapping(0xa15100, Width::Byte),
                Some(Ok(if initial { 0x24 } else { 0xa4 }))
            );
            digest.update(model.encode_state().unwrap());
        }
    }
    let operation = request(0x20004000, Width::Byte, Some(0x81));
    let mut busy = fresh(operation, true);
    main_write(&mut busy, 0xa15184, Width::Word, 0);
    main_write(&mut busy, 0xa15186, Width::Word, 0x1000);
    main_write(&mut busy, 0xa15188, Width::Word, 0x5aa5);
    main_write(&mut busy, 0xa15100, Width::Byte, 0x7f);
    let before = busy.clone();
    assert_eq!(
        busy.write_main_special(request(0xa15100, Width::Byte, Some(0x81))),
        Err(BusError::VideoBusy)
    );
    assert_eq!(busy, before);
    for invalid in [
        request(0xa15100, Width::Byte, Some(0x100)),
        request(0xa15100, Width::Word, Some(0x8000)),
        Request {
            kind: AccessKind::Fetch,
            ..request(0xa15100, Width::Byte, Some(0))
        },
    ] {
        assert_eq!(
            busy.write_main_special(invalid),
            Err(BusError::VideoUnavailable)
        );
        assert_eq!(busy, before);
    }
    let receipt = digest
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    #[cfg(not(target_arch = "wasm32"))]
    println!("X32_449_MODULE={receipt}");
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_test::console_log!("X32_449_MODULE={receipt}");
}

mod cow;
mod dreq;
mod framebuffer;
pub(in crate::x32) use framebuffer::contract as framebuffer_contract;

pub(in crate::x32) use framebuffer::write_contract;
