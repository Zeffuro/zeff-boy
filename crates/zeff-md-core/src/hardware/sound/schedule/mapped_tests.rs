use super::*;
use sha2::{Digest, Sha256};
use zeff_emu_common::save_state::{StateReader, StateWriter};

fn cartridge(kind: u8) -> Cartridge {
    let mut bytes = vec![0; 0x300000];
    bytes[..8].copy_from_slice(&[0, 0xff, 0xff, 0xfc, 0, 0, 2, 0]);
    bytes[0x100..0x110].copy_from_slice(b"SEGA 32X        ");
    bytes[0x435e..0x4360].copy_from_slice(&[0x42, 0xa5]);
    bytes[0x100000..0x100002].copy_from_slice(&[0x27, 0x96]);
    if kind == 1 {
        bytes[0x1b0..0x1bc].copy_from_slice(b"RA\xf8\x20\x00\x20\x00\x01\x00\x20\x03\xff");
        Cartridge::new_x32_parallel(bytes).unwrap()
    } else if kind == 3 {
        bytes[0x1b0..0x1bc].copy_from_slice(b"RA\xe8\x40\x00\x20\x00\x00\x00\x20\x00\x01");
        Cartridge::new_x32_serial(bytes).unwrap()
    } else {
        Cartridge::new(bytes).unwrap()
    }
}
fn program(bank: u16, address: u16) -> Vec<u8> {
    let mut code = Vec::new();
    for bit in 0..9 {
        code.extend([0x3e, ((bank >> bit) & 1) as u8, 0x32, 0, 0x60]);
    }
    let [low, high] = address.to_le_bytes();
    code.extend([
        0xed, 0x4b, low, high, 0x3e, 0x9a, 0x32, 0x11, 0x7f, 0x3e, 0x2a, 0x32, 0, 0x40, 0x3e, 0x66,
        0x32, 1, 0x40, 0x76,
    ]);
    code
}
struct Rig {
    cpu: Cpu,
    memory: SoundMemory,
    schedule: SoundSchedule,
    cartridge: Cartridge,
    audio: Audio,
    ram: Vec<u8>,
    now: u64,
    map: SoundRomMap,
}
impl Rig {
    fn new() -> Self {
        let mut memory = SoundMemory::default();
        memory.set_reset(false);
        let code = program(0x110, 0xc35e);
        memory.ram[..code.len()].copy_from_slice(&code);
        Self {
            cpu: Cpu::new(),
            memory,
            schedule: SoundSchedule {
                x32_local_only: true,
                x32_mapped_rom: true,
                ..Default::default()
            },
            cartridge: cartridge(0),
            audio: Audio::default(),
            ram: vec![0; WORK_RAM_MASK + 1],
            now: 0,
            map: SoundRomMap {
                stage: 3,
                bank: 0,
                rv: false,
                save_kind: 0,
                save_enabled: false,
                readback: Default::default(),
            },
        }
    }
    fn advance(&mut self, ticks: u64, occupied: &[Reservation]) {
        let end = self.now + ticks;
        let mut interval = SoundInterval::new(self.now..end, &mut self.audio);
        interval.occupied = occupied;
        self.schedule.advance_mapped(
            &mut self.cpu,
            &mut self.memory,
            &mut self.cartridge,
            &mut self.ram,
            (interval, Some(self.map)),
        );
        self.now = end;
        assert_eq!(self.schedule.fault, None);
    }
    fn pending(&mut self) {
        for _ in 0..5000 {
            self.advance(
                1,
                &[Reservation {
                    requester: Requester::MAIN,
                    ticks: 0..100000,
                }],
            );
            if self
                .schedule
                .pending
                .as_ref()
                .is_some_and(|p| p.mapped_rom.is_some())
            {
                return;
            }
        }
        panic!("bounded mapped SOUND read");
    }
}
mod readback;

pub(crate) fn contract(digest: &mut Sha256) {
    readback::contract();
    let mut rig = Rig::new();
    rig.pending();
    assert_eq!(rig.memory.bank, 0x110);
    let pending = rig.schedule.pending.as_ref().unwrap();
    assert_eq!(
        pending.bank_access,
        Some(BankAccess {
            address: 0x88435e,
            direction: Direction::Read,
            value: 0x42
        })
    );
    assert_eq!(pending.instruction.opcode, 0xed);
    assert_eq!(pending.replay.unwrap().cycles, 3);
    assert!(pending.deadline > rig.now);
    rig.schedule
        .validate_x32_mapped(&rig.cpu, &rig.memory, &rig.cartridge, (rig.now, rig.map))
        .unwrap();
    let mut writer = StateWriter::new();
    rig.schedule.write_state(&rig.cpu, &mut writer).unwrap();
    let bytes = writer.into_bytes();
    let mut copy = Rig::new();
    copy.memory = rig.memory.clone();
    copy.audio = rig.audio.clone();
    copy.now = rig.now;
    copy.schedule
        .read_state(&mut copy.cpu, &mut StateReader::new(&bytes))
        .unwrap();
    copy.schedule
        .validate_x32_mapped(
            &copy.cpu,
            &copy.memory,
            &copy.cartridge,
            (copy.now, copy.map),
        )
        .unwrap();
    assert_eq!(copy.cpu, rig.cpu);
    assert_eq!(copy.schedule, rig.schedule);
    for step in [1, 17, 3, 41, 7, 2, 53, 11] {
        rig.advance(step, &[]);
        copy.advance(step, &[]);
        assert_eq!(rig.cpu, copy.cpu);
        assert_eq!(rig.memory, copy.memory);
        assert_eq!(rig.schedule, copy.schedule);
    }
    for _ in 0..3000 {
        if rig.cpu.state() == zeff_z80::CpuState::Halted {
            break;
        }
        rig.advance(50, &[]);
    }
    rig.audio.flush_pending();
    assert_eq!(rig.cpu.regs().bc(), 0xa542);
    assert_eq!(rig.audio.psg.debug_snapshot().volumes[0], 10);
    assert_eq!(rig.audio.opn2.debug_snapshot().dac, 0x66);
    digest.update(bytes);
    digest.update(rig.cpu.regs().bc().to_le_bytes());

    let mut held = Rig::new();
    held.pending();
    for field in 0..8 {
        let mut bad = held.schedule.clone();
        let p = bad.pending.as_mut().unwrap();
        match field {
            0 => p.mapped_rom = None,
            1 => p.observed_bank_access = None,
            2 => {
                p.bank_access.as_mut().unwrap().value ^= 1;
                p.observed_bank_access.as_mut().unwrap().value = p.bank_access.unwrap().value;
            }
            3 => p.mapped_rom.as_mut().unwrap().bank = 4,
            4 => p.memory.bank ^= 1,
            5 => p.replay.as_mut().unwrap().cycles = 4,
            6 => p.any_bank_access = false,
            _ => p.start += SOUND_CPU_DIVISOR,
        }
        assert!(
            bad.validate_x32_mapped(
                &held.cpu,
                &held.memory,
                &held.cartridge,
                (held.now, held.map)
            )
            .is_err()
        );
    }
    for address in [0, 0x100, 0x200000, 0xa15100, 0xc00000, 0xff0000] {
        assert!(held.map.read(&held.cartridge, address).is_err());
    }
    for (code, bank) in [
        (&[0x32, 0x5e, 0xc3][..], 0x110),
        (&[0xc3, 0, 0x80][..], 0x110),
    ] {
        let mut r = Rig::new();
        r.memory.bank = bank;
        r.memory.ram[..128].fill(0x76);
        r.memory.ram[..code.len()].copy_from_slice(code);
        for _ in 0..1000 {
            if r.schedule.fault.is_some() {
                break;
            }
            let end = r.now + 1;
            r.schedule.advance_mapped(
                &mut r.cpu,
                &mut r.memory,
                &mut r.cartridge,
                &mut r.ram,
                (SoundInterval::new(r.now..end, &mut r.audio), Some(r.map)),
            );
            r.now = end;
        }
        assert!(r.schedule.fault.is_some());
        assert!(r.cartridge.bytes[0x435e] == 0x42);
    }
    for kind in [1, 3] {
        let cart = cartridge(kind);
        let selected = SoundRomMap {
            bank: 2,
            save_kind: kind,
            save_enabled: true,
            ..held.map
        };
        assert!(selected.read(&cart, 0x900000).is_err());
        assert!(selected.read(&cart, 0x900001).is_err());
        if kind == 1 {
            assert_eq!(
                SoundRomMap {
                    save_enabled: false,
                    ..selected
                }
                .read(&cart, 0x900000),
                Ok(0)
            );
        }
        assert!(
            SoundRomMap {
                save_kind: 0,
                save_enabled: false,
                ..selected
            }
            .read(&cart, 0x880000)
            .is_err()
        );
        assert!(
            SoundRomMap {
                rv: true,
                ..selected
            }
            .read(&cart, 0x880000)
            .is_err()
        );
    }
}
