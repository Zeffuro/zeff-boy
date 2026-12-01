use super::*;

fn rig(address: u16, bit: bool) -> Rig {
    let mut r = Rig::new();
    r.memory.bank = if address == 0x8005 { 0 } else { 0x142 };
    r.memory.ram[..128].fill(0x76);
    let [lo, hi] = address.to_le_bytes();
    let mut code = vec![0x21, lo, hi];
    code.extend(if bit { vec![0xcb, 0x4e] } else { vec![0x46] });
    code.push(0x76);
    r.memory.ram[..code.len()].copy_from_slice(&code);
    let mut boot = [0x96; 256];
    boot[5] = 0x2a;
    r.map = r.map.with_readback(boot, Some(0xa552));
    r
}
fn validate(r: &Rig) -> anyhow::Result<()> {
    r.schedule
        .validate_x32_mapped(&r.cpu, &r.memory, &r.cartridge, (r.now, r.map))
}
fn encode(r: &Rig) -> Vec<u8> {
    let mut writer = StateWriter::new();
    r.schedule.write_state(&r.cpu, &mut writer).unwrap();
    writer.into_bytes()
}
fn copy(r: &Rig, bytes: &[u8]) -> Rig {
    let mut c = Rig::new();
    c.memory = r.memory.clone();
    c.audio = r.audio.clone();
    c.cartridge = r.cartridge.clone();
    c.ram = r.ram.clone();
    c.map = r.map;
    c.now = r.now;
    let mut reader = StateReader::new(bytes);
    c.schedule.read_state(&mut c.cpu, &mut reader).unwrap();
    assert!(reader.is_exhausted());
    validate(&c).unwrap();
    assert_eq!(c.cpu, r.cpu);
    assert_eq!(c.schedule, r.schedule);
    c
}
fn assert_future(r: &mut Rig, c: &mut Rig) {
    let deadline = r.schedule.pending.as_ref().unwrap().deadline;
    for ticks in [1, 17, deadline - r.now - 18, 1, 73, 100] {
        r.advance(ticks, &[]);
        c.advance(ticks, &[]);
        assert_eq!(r.cpu, c.cpu);
        assert_eq!(r.memory, c.memory);
        assert_eq!(r.schedule, c.schedule);
        assert_eq!(r.audio, c.audio);
        assert_eq!(r.cartridge, c.cartridge);
        assert_eq!(r.ram, c.ram);
        validate(r).unwrap();
    }
}
fn pending_contract(address: u16, bit: bool) {
    let mut r = rig(address, bit);
    r.pending();
    validate(&r).unwrap();
    let p = r.schedule.pending.as_ref().unwrap();
    let expected = match address {
        0x8005 => 0x2a,
        0xd102 => 0xa5,
        _ => 0x52,
    };
    assert_eq!(p.bank_access.unwrap().value, expected);
    assert_eq!(p.replay.unwrap().cycles, if bit { 4 } else { 3 });
    assert!(p.start > r.now);
    let bytes = encode(&r);
    assert_eq!(&bytes[bytes.len() - 11..bytes.len() - 3], b"X32SRB01");
    let mut c = copy(&r, &bytes);
    for bad in [bytes[..bytes.len() - 11].to_vec(), {
        let mut bad = bytes.clone();
        bad[bytes.len() - 11] ^= 1;
        bad
    }] {
        let old = c.schedule.clone();
        let old_cpu = c.cpu.clone();
        assert!(
            c.schedule
                .read_state(&mut c.cpu, &mut StateReader::new(&bad))
                .is_err()
        );
        assert_eq!(c.schedule, old);
        assert_eq!(c.cpu, old_cpu);
    }
    for field in 0..5 {
        let mut bad = r.schedule.clone();
        let p = bad.pending.as_mut().unwrap();
        match field {
            0 => p.mapped_rom.as_mut().unwrap().readback = Default::default(),
            1 => p.mapped_rom = Some(r.map),
            2 => p.observed_bank_access = None,
            3 => p.replay.as_mut().unwrap().cycles = if bit { 3 } else { 4 },
            _ => p.bank_access.as_mut().unwrap().value ^= 1,
        }
        assert!(
            bad.validate_x32_mapped(&r.cpu, &r.memory, &r.cartridge, (r.now, r.map))
                .is_err()
        );
    }
    let mut different = [0x96; 256];
    different[5] = 0x2b;
    let changed = r.map.with_readback(different, Some(0xa650));
    assert!(
        r.schedule
            .validate_x32_mapped(&r.cpu, &r.memory, &r.cartridge, (r.now, changed))
            .is_err()
    );
    if bit {
        assert_eq!(r.schedule.pending.as_ref().unwrap().cpu.regs().f & 0x40, 0);
        let mut boot = [0x96; 256];
        boot[5] = 0x2a;
        r.map = r.map.with_readback(boot, Some(0xa550));
        c.map = r.map;
        validate(&r).unwrap();
        validate(&c).unwrap();
    }
    assert_future(&mut r, &mut c);
    if bit {
        assert_eq!(r.cpu.regs().f & 0x40, 0x40);
    } else {
        assert_eq!(r.cpu.regs().b, expected);
    }
}
fn exclusions() {
    let r = rig(0x8005, false);
    for address in [
        0x70, 0x71, 0x72, 0x73, 0x100, 0xa15100, 0xa15101, 0xa15104, 0xa15120, 0xff0000,
    ] {
        assert!(r.map.read(&r.cartridge, address).is_err());
    }
    for address in [0, 5, 0x6f, 0x74, 0xff, 0xa15102, 0xa15103] {
        assert!(
            SoundRomMap { stage: 0, ..r.map }
                .read(&r.cartridge, address)
                .is_err()
        );
    }
    for code in [
        vec![0x21, 3, 0xd1, 0x34],
        vec![0x21, 3, 0xd1, 0xcb, 0x06],
        vec![0x21, 3, 0xd1, 0xcb, 0x86],
        vec![0x21, 3, 0xd1, 0xcb, 0xc6],
        vec![0xdd, 0x21, 3, 0xd1, 0xdd, 0xcb, 0, 0x4e],
        vec![0xc3, 3, 0xd1],
        vec![0x21, 3, 0xd1, 0x70],
    ] {
        let mut bad = rig(0xd103, true);
        bad.memory.ram[..128].fill(0x76);
        bad.memory.ram[..code.len()].copy_from_slice(&code);
        let memory = bad.memory.clone();
        let cart = bad.cartridge.clone();
        let ram = bad.ram.clone();
        for _ in 0..5000 {
            let end = bad.now + 1;
            bad.schedule.advance_mapped(
                &mut bad.cpu,
                &mut bad.memory,
                &mut bad.cartridge,
                &mut bad.ram,
                (
                    SoundInterval::new(bad.now..end, &mut bad.audio),
                    Some(bad.map),
                ),
            );
            bad.now = end;
            if bad.schedule.fault.is_some() {
                break;
            }
        }
        assert!(bad.schedule.fault.is_some());
        assert!(bad.schedule.pending.is_none());
        assert_eq!(bad.memory, memory);
        assert_eq!(bad.cartridge, cart);
        assert_eq!(bad.ram, ram);
    }
    let mut stale = rig(0xd103, true);
    stale.pending();
    stale.map.stage = 0;
    let cpu = stale.cpu.clone();
    let memory = stale.memory.clone();
    let end = stale.schedule.pending.as_ref().unwrap().deadline;
    stale.schedule.advance_mapped(
        &mut stale.cpu,
        &mut stale.memory,
        &mut stale.cartridge,
        &mut stale.ram,
        (
            SoundInterval::new(stale.now..end, &mut stale.audio),
            Some(stale.map),
        ),
    );
    assert!(stale.schedule.fault.is_some());
    assert!(stale.schedule.pending.is_none());
    assert_eq!(stale.cpu, cpu);
    assert_eq!(stale.memory, memory);
}
pub(super) fn contract() {
    for (address, bit) in [
        (0x8005, false),
        (0xd102, false),
        (0xd103, false),
        (0xd103, true),
    ] {
        pending_contract(address, bit);
    }
    exclusions();
    crate::x32::InstructionModel::sound_readback_source_contract();
}
