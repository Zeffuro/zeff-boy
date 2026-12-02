use super::*;
use memory::Port;
use zeff_sh2::bus::{AccessKind, Bus, Reply, Request, TasReply};
mod boot_write;
mod cartridge;
mod rejection;

fn image(size: usize, slave: bool) -> Vec<u8> {
    let mut bytes = vec![0; size];
    for (offset, value) in [
        (0, 0x100_u32),
        (4, 0x2603fff0),
        (8, 0x100),
        (12, 0x2603ffe0),
    ] {
        bytes[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
    }
    let words = if slave {
        [0xd10f_u16, 0x6012, 0xd20f, 0x6321, 0xe044, 0x2102, 0x0009]
    } else {
        [0xd10f_u16, 0xe02a, 0x2102, 0xd20f, 0x2201, 0xe033, 0x2102]
    };
    for (index, word) in words.into_iter().enumerate() {
        bytes[0x100 + index * 2..0x102 + index * 2].copy_from_slice(&word.to_be_bytes());
    }
    bytes[0x140..0x144]
        .copy_from_slice(&(if slave { 0x06000000_u32 } else { 0x26000000 }).to_be_bytes());
    bytes[0x144..0x148].copy_from_slice(&0x20004020_u32.to_be_bytes());
    bytes
}

fn fresh() -> InstructionModel {
    InstructionModel::new(
        image(0x200, false),
        image(0x180, true),
        vec![0xa5; SDRAM_BYTES],
        [0x5a; 16],
    )
    .unwrap()
}

fn retire(model: &mut InstructionModel, processor: Processor) -> Step {
    for _ in 0..8 {
        let step = model.advance(processor, true).unwrap();
        if !matches!(step, Step::Waiting { .. }) {
            return step;
        }
    }
    panic!("bounded transfer progress");
}

fn continuation(model: &InstructionModel, digest: &mut Sha256) {
    let bytes = model.encode_state().unwrap();
    assert_eq!(&bytes[8..12], &1_u32.to_le_bytes());
    let mut restored = fresh();
    restored.decode_state(&bytes).unwrap();
    assert_eq!(&restored, model);
    let mut expected = model.clone();
    for (id, grant) in [
        (Processor::Slave, false),
        (Processor::Master, false),
        (Processor::Slave, true),
        (Processor::Master, true),
    ] {
        assert_eq!(expected.advance(id, grant), restored.advance(id, grant));
        assert_eq!(expected, restored);
        digest.update(expected.encode_state().unwrap());
    }
    digest.update(bytes);
}

fn request(address: u32, width: Width, write: Option<u32>) -> Request {
    Request {
        address,
        width,
        kind: AccessKind::Data,
        write,
    }
}

fn memory_contract() {
    let mut ram: Arc<[u8]> = vec![0; SDRAM_BYTES].into();
    let mut communication = [0; COMM_BYTES];
    let mut pending = None;
    let boot = image(0x200, false);
    let mut port = Port {
        boot: &boot,
        cartridge: &[],
        binding: 123,
        sdram: &mut ram,
        communication: &mut communication,
        pending: &mut pending,
        granted: true,
    };
    for (address, width, value) in [
        (0x26000000, Width::Long, 0x12345678),
        (0x06000001, Width::Byte, 0xab),
        (0x2603fffe, Width::Word, 0xcdef),
    ] {
        port.granted = true;
        assert_eq!(
            port.begin(request(address, width, Some(value))),
            Reply::Ready(0)
        );
        port.granted = true;
        assert_eq!(
            port.begin(request(address ^ 0x20000000, width, None)),
            Reply::Ready(value)
        );
    }
    assert_eq!(&port.sdram[..4], &[0x12, 0xab, 0x56, 0x78]);
    for offset in 0..16_u32 {
        port.granted = true;
        assert_eq!(
            port.begin(request(0x20004020 + offset, Width::Byte, Some(offset * 7))),
            Reply::Ready(0)
        );
    }
    port.granted = true;
    assert_eq!(
        port.begin(request(0x4020, Width::Word, None)),
        Reply::Ready(7)
    );
    port.granted = true;
    assert_eq!(
        port.begin(request(0x20000000, Width::Long, None)),
        Reply::Ready(0x100)
    );
    let before_ram = port.sdram.to_vec();
    let before_comm = *port.communication;
    for (address, width, write, error) in [
        (
            0x26040000,
            Width::Long,
            Some(1),
            BusError::UnmodeledAddress(0x26040000),
        ),
        (
            0x06040000,
            Width::Long,
            None,
            BusError::UnmodeledAddress(0x06040000),
        ),
        (
            0x20000200,
            Width::Byte,
            None,
            BusError::UnmodeledAddress(0x20000200),
        ),
        (
            0xfffffe92,
            Width::Byte,
            Some(1),
            BusError::UnmodeledAddress(0xfffffe92),
        ),
        (
            0x60000000,
            Width::Long,
            None,
            BusError::UnmodeledAddress(0x60000000),
        ),
        (
            0xc0000000,
            Width::Long,
            None,
            BusError::UnmodeledAddress(0xc0000000),
        ),
        (
            0x20004000,
            Width::Word,
            None,
            BusError::UnmodeledAddress(0x20004000),
        ),
        (
            0x20004020,
            Width::Long,
            Some(0xeeeeeeee),
            BusError::CommunicationWidth,
        ),
        (
            0x06000001,
            Width::Word,
            Some(0xffff),
            BusError::Misaligned(0x06000001),
        ),
    ] {
        port.granted = true;
        assert_eq!(
            port.begin(request(address, width, write)),
            Reply::Fault(error)
        );
        assert!(port.pending.is_none());
        assert_eq!(&port.sdram[..], before_ram);
        assert_eq!(*port.communication, before_comm);
    }
    assert_eq!(port.begin_tas(0x26000000), TasReply::Unsupported);
    assert_eq!(port.sleep_mode(), zeff_sh2::bus::SleepMode::Unavailable);
    let held = request(0x26000000, Width::Long, Some(0x87654321));
    port.granted = false;
    assert_eq!(
        port.begin(held),
        Reply::Pending {
            token: 1,
            wait_ticks: 0
        }
    );
    port.granted = true;
    assert_eq!(
        port.poll(held, 2),
        Reply::Fault(BusError::InvalidContinuation)
    );
    assert_eq!(
        port.poll(request(0x26000004, Width::Long, None), 1),
        Reply::Fault(BusError::InvalidContinuation)
    );
    assert_eq!(&port.sdram[..], before_ram);
    assert_eq!(port.poll(held, 1), Reply::Ready(0));
    assert_eq!(&port.sdram[..4], &[0x87, 0x65, 0x43, 0x21]);
    assert!(port.pending.is_none());
}

fn malformed_contract(model: &InstructionModel) {
    let state = model.encode_state().unwrap();
    for length in [0, 7, 8, 11, 12, 43, 44, 47, state.len() - 1] {
        let mut target = model.clone();
        assert!(target.decode_state(&state[..length]).is_err());
        assert_eq!(&target, model);
    }
    for offset in [0, 8, 12, 43] {
        let mut changed = state.clone();
        changed[offset] ^= 0x80;
        let mut target = model.clone();
        assert!(target.decode_state(&changed).is_err());
        assert_eq!(&target, model);
    }
    let mut changed = state.clone();
    changed.push(0);
    let mut target = model.clone();
    assert!(target.decode_state(&changed).is_err());
    assert_eq!(&target, model);
    let mut bad_owner = model.clone();
    bad_owner.pending[0] = Some(request(0x26000000, Width::Long, None));
    assert!(bad_owner.encode_state().is_err());
    let mut boot = image(0x200, false);
    boot[0x180] ^= 1;
    let mut foreign =
        InstructionModel::new(boot, image(0x180, true), vec![0; SDRAM_BYTES], [0; 16]).unwrap();
    let before = foreign.clone();
    assert!(foreign.decode_state(&state).is_err());
    assert_eq!(foreign, before);
    let mut swapped = model.clone();
    swapped.cpus.swap(0, 1);
    assert!(swapped.encode_state().is_err());
}

#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
#[cfg_attr(not(target_arch = "wasm32"), test)]
fn owner_and_restore_contract() {
    memory_contract();
    rejection::contract();
    let master = Processor::Master;
    let slave = Processor::Slave;
    let mut model = fresh();
    let mut digest = Sha256::new();
    assert_ne!(model.bindings[0], model.bindings[1]);
    assert!(matches!(
        model.advance(master, false),
        Ok(Step::Waiting { .. })
    ));
    let held = model.clone();
    assert_eq!(
        model.advance(master, false),
        held.clone().advance(master, false)
    );
    assert_eq!(model, held);
    assert_eq!(
        model.reset(master, ResetKind::Manual),
        Err(super::ResetError::Cpu(Fault::ResetBusy))
    );
    continuation(&model, &mut digest);
    assert_eq!(retire(&mut model, slave), Step::Reset(ResetKind::PowerOn));
    assert_eq!(model.registers(master).pc, 0);
    assert_eq!(model.registers(slave).pc, 0x100);
    assert!(matches!(
        model.advance(master, true),
        Ok(Step::Waiting {
            request: Request { address: 4, .. },
            ..
        })
    ));
    continuation(&model, &mut digest);
    assert_eq!(retire(&mut model, master), Step::Reset(ResetKind::PowerOn));
    for _ in 0..2 {
        assert!(matches!(
            retire(&mut model, master),
            Step::Instruction { .. }
        ));
        continuation(&model, &mut digest);
    }
    assert!(matches!(
        model.advance(master, true),
        Ok(Step::Waiting {
            request: Request {
                write: Some(42),
                ..
            },
            ..
        })
    ));
    assert_eq!(&model.sdram[..4], &[0xa5; 4]);
    assert_eq!(model.registers(master).pc, 0x104);
    continuation(&model, &mut digest);
    malformed_contract(&model);
    assert!(matches!(
        model.advance(master, true),
        Ok(Step::Instruction { .. })
    ));
    assert_eq!(&model.sdram[..4], &[0, 0, 0, 42]);
    assert!(matches!(
        retire(&mut model, slave),
        Step::Instruction { .. }
    ));
    assert!(matches!(
        model.advance(slave, true),
        Ok(Step::Waiting {
            request: Request {
                write: None,
                address: 0x06000000,
                ..
            },
            ..
        })
    ));
    continuation(&model, &mut digest);
    assert!(matches!(
        retire(&mut model, slave),
        Step::Instruction { .. }
    ));
    assert_eq!(model.registers(slave).r[0], 42);
    assert!(matches!(
        retire(&mut model, master),
        Step::Instruction { .. }
    ));
    assert!(matches!(
        retire(&mut model, master),
        Step::Instruction { .. }
    ));
    assert_eq!(model.read_main_communication(0xa15120, Width::Word), Ok(42));
    model
        .write_main_communication(0xa15120, Width::Byte, 0x81)
        .unwrap();
    model
        .write_main_communication(0xa15121, Width::Byte, 0x23)
        .unwrap();
    for offset in (2..16).step_by(2) {
        model
            .write_main_communication(0xa15120 + offset, Width::Word, 0x1122 + offset)
            .unwrap();
        assert_eq!(
            model.read_main_communication(0xa15120 + offset, Width::Word),
            Ok(0x1122 + offset)
        );
    }
    let before = model.clone();
    assert_eq!(
        model.write_main_communication(0xa15120, Width::Long, 0),
        Err(BusError::CommunicationWidth)
    );
    assert_eq!(
        model.write_main_communication(0xa15121, Width::Word, 0),
        Err(BusError::Misaligned(0xa15121))
    );
    assert!(
        model
            .read_main_communication(0xa15130, Width::Byte)
            .is_err()
    );
    assert_eq!(model, before);
    assert!(matches!(
        retire(&mut model, slave),
        Step::Instruction { .. }
    ));
    assert!(matches!(
        retire(&mut model, slave),
        Step::Instruction { .. }
    ));
    assert_eq!(model.registers(slave).r[3], 0xffff8123);
    continuation(&model, &mut digest);
    let slave_before = model.cpus[1].clone();
    let ram_before = model.sdram.clone();
    let comm_before = model.communication;
    model.reset(master, ResetKind::Manual).unwrap();
    continuation(&model, &mut digest);
    assert_eq!(retire(&mut model, master), Step::Reset(ResetKind::Manual));
    assert_eq!(model.registers(master).r[15], 0x2603ffe0);
    assert_eq!(model.cpus[1], slave_before);
    assert_eq!(model.sdram, ram_before);
    assert_eq!(model.communication, comm_before);
    digest.update(model.encode_state().unwrap());
    let receipt = digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<Vec<_>>()
        .join("");
    #[cfg(not(target_arch = "wasm32"))]
    println!("X32_429_OWNER={receipt}");
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_test::console_log!("X32_429_OWNER={receipt}");
    boot_write::contract();
    crate::emulator::communication_bridge_contract();
    cartridge::contract();
    super::cache::contract();
    super::initialization::contract();
    super::control::contract();
    super::startup::contract();
    super::startup::pwm_contract();
}
