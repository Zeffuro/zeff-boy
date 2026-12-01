use super::bus::{TestBus, Wait, read};
use super::*;
use crate::bus::{AccessKind, Request, Width};

thread_local! { static RECEIPT: std::cell::Cell<(u64,u64)> = const { std::cell::Cell::new((0xcbf29ce484222325,0)) }; }

fn setup(opcode: u16) -> (Cpu, TestBus) {
    let mut cpu = Cpu {
        registers: Registers {
            r: std::array::from_fn(|index| 0x1234_0000 + index as u32),
            pc: 0x100,
            sr: 0x3f3,
            gbr: 0x200,
            mach: 0xaabb_ccdc,
            macl: 1,
            pr: 0x456,
            vbr: 0x80,
        },
        ..Cpu::default()
    };
    cpu.registers.r[0] = 1;
    cpu.registers.r[3] = 0x200;
    cpu.registers.r[4] = 0x202;
    let mut bus = TestBus::default();
    bus.put_word(0x100, opcode);
    bus.put_word(0x200, 0xffff);
    bus.put_word(0x202, 1);
    (cpu, bus)
}

fn restore(cpu: &Cpu) -> Cpu {
    let bytes = cpu.encode_state().unwrap();
    RECEIPT.with(|slot| {
        let (mut hash, count) = slot.get();
        for byte in &super::legacy_bytes(cpu) {
            hash = (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3);
        }
        slot.set((hash, count + 1));
    });
    assert_eq!(&bytes[8..12], &[1, 0, 0, 0]);
    let mut other = Cpu::default();
    other.decode_state(&bytes).unwrap();
    assert_eq!(other, *cpu);
    assert_eq!(other.encode_state().unwrap(), bytes);
    other
}

fn execute(cpu: &mut Cpu, bus: &mut TestBus, opcode: u16) {
    assert_eq!(
        cpu.step(bus),
        Ok(Step::Instruction {
            opcode,
            minimum_cycles: 3
        })
    );
    assert!(!cpu.instruction_pending());
    assert!(!cpu.halted());
    restore(cpu);
}

fn mac() {
    for (sr, high, low, left, right, result_high, result_low) in [
        (0x3f1, 0xffff_ffff, 0xffff_ffff, 1, 1, 0, 0),
        (0x3f1, 0x1234_5678, 0, 0xffff, 1, 0x1234_5677, 0xffff_ffff),
        (
            0x3f1,
            0xffff_ffff,
            1,
            0x8000,
            0x8000,
            0xffff_ffff,
            0x4000_0001,
        ),
        (
            0x3f3,
            0xaabb_ccdc,
            0x7fff_ffff,
            1,
            1,
            0xaabb_ccdd,
            0x7fff_ffff,
        ),
        (
            0x3f3,
            0xaabb_ccdc,
            0x8000_0000,
            0xffff,
            1,
            0xaabb_ccdd,
            0x8000_0000,
        ),
        (
            0x3f3,
            0xaabb_ccdc,
            0x7fff_fffe,
            1,
            1,
            0xaabb_ccdc,
            0x7fff_ffff,
        ),
        (
            0x3f3,
            0xaabb_ccdc,
            0x8000_0001,
            0xffff,
            1,
            0xaabb_ccdc,
            0x8000_0000,
        ),
        (0x3f3, 0xaabb_ccdd, 1, 0xffff, 1, 0xaabb_ccdd, 0),
        (
            0x3f3,
            0xaabb_ccdc,
            0x4000_0000,
            0x8000,
            0x8000,
            0xaabb_ccdd,
            0x7fff_ffff,
        ),
    ] {
        for alias in [false, true] {
            let opcode = if alias { 0x433f } else { 0x434f };
            let (mut cpu, mut bus) = setup(opcode);
            cpu.registers.sr = sr;
            cpu.registers.mach = high;
            cpu.registers.macl = low;
            bus.put_word(0x200, left);
            bus.put_word(0x202, right);
            let mut expected = cpu.registers;
            expected.pc = 0x102;
            expected.mach = result_high;
            expected.macl = result_low;
            expected.r[3] = if alias { 0x204 } else { 0x202 };
            if !alias {
                expected.r[4] = 0x204;
            }
            execute(&mut cpu, &mut bus, opcode);
            assert_eq!(cpu.registers, expected);
            assert_eq!(
                bus.begins,
                vec![
                    read(0x100, Width::Word, AccessKind::Fetch),
                    read(0x200, Width::Word, AccessKind::Data),
                    read(0x202, Width::Word, AccessKind::Data),
                ]
            );
            assert_eq!(bus.begins, bus.completed);
        }
    }
    let (mut cpu, mut bus) = setup(0x434f);
    cpu.registers.r[4] = 0x200;
    cpu.registers.macl = 0;
    execute(&mut cpu, &mut bus, 0x434f);
    assert_eq!(cpu.registers.macl, 1);
    assert_eq!(cpu.registers.r[3], 0x202);
    assert_eq!(cpu.registers.r[4], 0x202);
    assert_eq!(bus.begins[1], bus.begins[2]);
}

fn bytes() {
    for base in [0xcc00, 0xcd00, 0xce00, 0xcf00] {
        for value in [0, 1, 0x80, 0xff] {
            for immediate in [0, 1, 0x80, 0xff] {
                let opcode = base | u16::from(immediate);
                let (mut cpu, mut bus) = setup(opcode);
                cpu.registers.r[0] = u32::MAX;
                cpu.registers.gbr = 0x202;
                cpu.registers.sr = if immediate & 1 == 0 { 0x3f2 } else { 0x3f3 };
                bus.bytes[0x201] = value;
                let mut expected = cpu.registers;
                expected.pc = 0x102;
                let result = match base {
                    0xcc00 => {
                        expected.sr = (expected.sr & !1) | u32::from(value & immediate == 0);
                        value
                    }
                    0xcd00 => value & immediate,
                    0xce00 => value ^ immediate,
                    _ => value | immediate,
                };
                let memory_before = bus.bytes.clone();
                execute(&mut cpu, &mut bus, opcode);
                assert_eq!(cpu.registers, expected);
                let mut memory = memory_before;
                memory[0x201] = result;
                assert_eq!(bus.bytes, memory);
                let mut trace = vec![
                    read(0x100, Width::Word, AccessKind::Fetch),
                    read(0x201, Width::Byte, AccessKind::Data),
                ];
                if base != 0xcc00 {
                    trace.push(Request {
                        write: Some(u32::from(result)),
                        ..trace[1]
                    });
                }
                assert_eq!(bus.begins, trace);
                assert_eq!(bus.completed, trace);
            }
        }
    }
}

fn continuations() {
    for opcode in [0x434f, 0x433f, 0xcc80, 0xcd80, 0xce80, 0xcf80] {
        let (original, original_bus) = setup(opcode);
        let last = if opcode & 0xff00 == 0xcc00 { 2 } else { 3 };
        let mut straight = original.clone();
        let mut straight_bus = original_bus.clone();
        execute(&mut straight, &mut straight_bus, opcode);
        for begin in 1..=last {
            let mut cpu = original.clone();
            let mut bus = original_bus.clone();
            bus.wait = Some(Wait {
                begin,
                polls: 1,
                ticks: 2,
            });
            assert!(matches!(cpu.step(&mut bus), Ok(Step::Waiting { .. })));
            assert_eq!(cpu.registers, original.registers);
            let mut other = restore(&cpu);
            let mut other_bus = bus.clone();
            for _ in 0..4 {
                let result = cpu.step(&mut bus);
                assert_eq!(other.step(&mut other_bus), result);
                assert_eq!(other, cpu);
                assert_eq!(other_bus, bus);
                restore(&cpu);
                if matches!(result, Ok(Step::Instruction { .. })) {
                    break;
                }
            }
            assert_eq!(cpu.registers, straight.registers);
            assert_eq!(bus.bytes, straight_bus.bytes);
            assert_eq!(bus.completed, straight_bus.completed);
            assert_eq!(cpu.wait_ticks(), 4);
            assert_eq!(cpu.instruction_minima(), 3);
            for fail in [false, true] {
                let mut cpu = original.clone();
                let mut bus = original_bus.clone();
                if fail {
                    bus.wait = Some(Wait {
                        begin,
                        polls: 0,
                        ticks: 1,
                    });
                    bus.fail_poll = Some(1);
                    assert!(matches!(cpu.step(&mut bus), Ok(Step::Waiting { .. })));
                } else {
                    bus.fail_begin = Some(begin);
                }
                assert!(matches!(cpu.step(&mut bus), Err(Fault::Bus { .. })));
                assert_eq!(cpu.registers, original.registers);
                let mut other = restore(&cpu);
                let before = bus.clone();
                assert_eq!(other.step(&mut bus), Err(Fault::Halted));
                assert_eq!(bus, before);
            }
        }
        let mut cpu = original.clone();
        let mut bus = original_bus.clone();
        cpu.instruction_minima = u64::MAX;
        assert_eq!(cpu.step(&mut bus), Err(Fault::ClockOverflow));
        assert_eq!(cpu.registers, original.registers);
        assert_eq!(bus.bytes, straight_bus.bytes);
        assert_eq!(bus.completed, straight_bus.completed);
        restore(&cpu);

        let (mut cpu, mut bus) = setup(opcode);
        bus.put_word(0x100, 0xa07e);
        bus.put_word(0x102, opcode);
        assert!(matches!(
            cpu.step(&mut bus),
            Ok(Step::Instruction { opcode: 0xa07e, .. })
        ));
        execute(&mut cpu, &mut bus, opcode);
        assert_eq!(cpu.registers.pc, 0x200);
        assert_eq!(cpu.pending_branch(), None);
    }
}

fn captured_and_forged() {
    let (mut cpu, mut bus) = setup(0x434f);
    cpu.registers.r[4] = 0x203;
    let original = cpu.registers;
    let request = read(0x203, Width::Word, AccessKind::Data);
    assert_eq!(
        cpu.step(&mut bus),
        Err(Fault::AddressHandlingUnavailable(request))
    );
    assert_eq!(cpu.registers, original);
    assert_eq!(
        bus.completed,
        vec![
            read(0x100, Width::Word, AccessKind::Fetch),
            read(0x200, Width::Word, AccessKind::Data)
        ]
    );
    restore(&cpu);

    let (mut old, mut old_bus) = setup(0x000f);
    assert!(matches!(
        old.step(&mut old_bus),
        Err(Fault::UnsupportedInstruction { .. })
    ));
    let bytes = old.encode_state().unwrap();
    for opcode in [0x434f_u16, 0xcc80, 0xcd80, 0xce80, 0xcf80] {
        let mut former = bytes.clone();
        former[217..219].copy_from_slice(&opcode.to_le_bytes());
        let before = old.clone();
        assert!(old.decode_state(&former).is_err());
        assert_eq!(old, before);
    }
    for opcode in [0x434f, 0xcd80] {
        let (mut cpu, mut bus) = setup(opcode);
        bus.wait = Some(Wait {
            begin: 3,
            polls: 0,
            ticks: 1,
        });
        assert!(matches!(cpu.step(&mut bus), Ok(Step::Waiting { .. })));
        let original = cpu.registers;
        let bytes = cpu.encode_state().unwrap();
        let at = bytes
            .windows(8)
            .position(|part| part == b"SH2MEM01")
            .unwrap();
        let mut target = restore(&cpu);
        for index in [at, at + 8] {
            let mut forged = bytes.clone();
            forged[index] = 2;
            assert_eq!(target.decode_state(&forged), Err(StateError::InvalidState));
            assert_eq!(target, cpu);
        }
        for length in at..bytes.len() {
            let before = target.clone();
            assert!(target.decode_state(&bytes[..length]).is_err());
            assert_eq!(target, before);
        }
        let mut forged = bytes.clone();
        forged[at + 9..at + 13].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(target.decode_state(&forged), Err(StateError::InvalidState));
        assert_eq!(target, cpu);
        let mut forged = bytes.clone();
        forged[at + 13] = 1;
        forged.splice(at + 14..at + 14, 0_u32.to_le_bytes());
        assert_eq!(target.decode_state(&forged), Err(StateError::InvalidState));
        assert_eq!(target, cpu);
        bus.bytes[0x201] = 0;
        let mut other_bus = bus.clone();
        execute(&mut cpu, &mut bus, opcode);
        execute(&mut target, &mut other_bus, opcode);
        assert_eq!(target, cpu);
        assert_eq!(other_bus, bus);
        if opcode == 0x434f {
            assert_eq!(cpu.registers.macl, 0);
        } else {
            assert_eq!(bus.bytes[0x201], 0x80);
        }
        assert_ne!(cpu.registers, original);
    }
}

pub(super) fn run() {
    RECEIPT.with(|slot| slot.set((0xcbf29ce484222325, 0)));
    mac();
    bytes();
    continuations();
    captured_and_forged();
    RECEIPT.with(|slot| {
        let (hash, count) = slot.get();
        #[cfg(not(target_arch = "wasm32"))]
        println!("SH2_424_MEMORYPREFIX={hash:016x}/{count}");
        #[cfg(target_arch = "wasm32")]
        wasm_bindgen_test::console_log!("SH2_424_MEMORYPREFIX={hash:016x}/{count}");
    });
}
