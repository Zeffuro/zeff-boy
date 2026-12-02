use super::bus::{TestBus, Wait, read, write};
use super::*;
use crate::bus::{AccessKind, Width};

thread_local! { static RECEIPT: std::cell::Cell<(u64,u64)> = const { std::cell::Cell::new((0xcbf29ce484222325,0)) }; }
fn receipt(cpu: &Cpu) {
    RECEIPT.with(|slot| {
        let (mut hash, count) = slot.get();
        for byte in super::legacy_bytes(cpu) {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3);
        }
        slot.set((hash, count + 1));
    });
}

fn fresh(opcode: u16) -> (Cpu, TestBus) {
    let cpu = Cpu {
        registers: Registers {
            r: [0x2020_3030; 16],
            pc: 0x100,
            sr: 0x3f3,
            gbr: 0x1234_5678,
            vbr: 0x2345_6789,
            mach: 0x8765_4321,
            macl: 0x9876_5432,
            pr: 0x3456_7890,
        },
        ..Cpu::default()
    };
    let mut bus = TestBus::default();
    bus.put_word(0x100, opcode);
    bus.put_word(0x102, 0xe100);
    (cpu, bus)
}
fn restored(cpu: &Cpu) -> Cpu {
    let bytes = cpu.encode_state().unwrap();
    assert_eq!(&bytes[8..12], &[1, 0, 0, 0]);
    let mut result = Cpu::default();
    result.decode_state(&bytes).unwrap();
    assert_eq!(&result, cpu);
    receipt(cpu);
    result
}
fn finish(cpu: &mut Cpu, bus: &mut TestBus) -> Step {
    for _ in 0..8 {
        match cpu.step(bus).unwrap() {
            Step::Waiting { .. } => {
                *cpu = restored(cpu);
            }
            step => return step,
        }
    }
    panic!("wait bound")
}
fn get(r: &Registers, special: u8) -> u32 {
    match special {
        0 => r.sr,
        1 => r.gbr,
        2 => r.vbr,
        3 => r.mach,
        4 => r.macl,
        5 => r.pr,
        _ => unreachable!(),
    }
}
fn set(r: &mut Registers, special: u8, value: u32) {
    match special {
        0 => r.sr = value & 0x3f3,
        1 => r.gbr = value,
        2 => r.vbr = value,
        3 => r.mach = value,
        4 => r.macl = value,
        5 => r.pr = value,
        _ => unreachable!(),
    }
}
fn system() {
    let forms = [
        (0x401e, 1, true, false, 1),
        (0x400a, 3, true, false, 1),
        (0x401a, 4, true, false, 1),
        (0x402a, 5, true, false, 1),
        (0x4007, 0, true, true, 3),
        (0x4017, 1, true, true, 3),
        (0x4027, 2, true, true, 3),
        (0x4006, 3, true, true, 1),
        (0x4016, 4, true, true, 1),
        (0x4026, 5, true, true, 1),
        (0x0002, 0, false, false, 1),
        (0x0012, 1, false, false, 1),
        (0x0022, 2, false, false, 1),
        (0x000a, 3, false, false, 1),
        (0x001a, 4, false, false, 1),
        (0x002a, 5, false, false, 1),
        (0x4003, 0, false, true, 2),
        (0x4013, 1, false, true, 2),
        (0x4023, 2, false, true, 2),
        (0x4002, 3, false, true, 1),
        (0x4012, 4, false, true, 1),
        (0x4022, 5, false, true, 1),
    ];
    for (base, special, load, memory, cycles) in forms {
        for n in 0..16 {
            for value in [0, 0x89ab_cdef, u32::MAX] {
                for wait in 0..=if memory { 2 } else { 1 } {
                    let opcode = base | (n << 8);
                    let (mut cpu, mut bus) = fresh(opcode);
                    cpu.registers.r[n as usize] = if memory {
                        if load { 0x200 } else { 0x204 }
                    } else {
                        value
                    };
                    let mut expected = cpu.registers;
                    expected.pc = 0x102;
                    let mut requests = vec![read(0x100, Width::Word, AccessKind::Fetch)];
                    if load {
                        set(&mut expected, special, value);
                        if memory {
                            expected.r[n as usize] = 0x204;
                            bus.put_long(0x200, value);
                            requests.push(read(0x200, Width::Long, AccessKind::Data));
                        }
                    } else {
                        let value = get(&cpu.registers, special);
                        if memory {
                            expected.r[n as usize] = 0x200;
                            requests.push(write(0x200, value, AccessKind::Data));
                        } else {
                            expected.r[n as usize] = value;
                        }
                    }
                    if wait != 0 {
                        bus.wait = Some(Wait {
                            begin: wait,
                            polls: 2,
                            ticks: 7,
                        });
                    }
                    let origin = cpu.registers;
                    for _ in 0..8 {
                        match cpu.step(&mut bus).unwrap() {
                            Step::Waiting { .. } => {
                                assert_eq!(cpu.registers, origin);
                                let mut clone = restored(&cpu);
                                let mut clone_bus = bus.clone();
                                assert_eq!(
                                    finish(&mut clone, &mut clone_bus),
                                    Step::Instruction {
                                        opcode,
                                        minimum_cycles: cycles
                                    }
                                );
                                assert_eq!(clone.registers, expected);
                                assert_eq!(clone_bus.completed, requests);
                            }
                            step => {
                                assert_eq!(
                                    step,
                                    Step::Instruction {
                                        opcode,
                                        minimum_cycles: cycles
                                    }
                                );
                                break;
                            }
                        }
                    }
                    assert_eq!(cpu.registers, expected);
                    assert_eq!(bus.begins, requests);
                    assert_eq!(bus.completed, requests);
                    if memory && !load {
                        assert_eq!(bus.long(0x200), get(&origin, special));
                    }
                    restored(&cpu);
                    if memory {
                        let (mut faulted, mut fault_bus) = fresh(opcode);
                        faulted.registers.r[n as usize] = 0x202;
                        let origin = faulted.registers;
                        assert!(matches!(
                            faulted.step(&mut fault_bus),
                            Err(Fault::AddressHandlingUnavailable(_))
                        ));
                        assert_eq!(faulted.registers, origin);
                        assert_eq!(fault_bus.completed.len(), 1);
                        restored(&faulted);
                    }
                }
            }
        }
    }
}
fn branches() {
    for base in [0x8900, 0x8b00, 0x8d00, 0x8f00] {
        for t in 0..2 {
            for displacement in 0..256_u16 {
                let opcode = base | displacement;
                let (mut cpu, mut bus) = fresh(opcode);
                cpu.registers.sr = (cpu.registers.sr & !1) | t;
                let taken = (t != 0) == matches!(base, 0x8900 | 0x8d00);
                let delayed = matches!(base, 0x8d00 | 0x8f00);
                let signed = if displacement < 128 {
                    i32::from(displacement)
                } else {
                    i32::from(displacement) - 256
                };
                let target = (0x104_i64 + i64::from(signed) * 2) as u32;
                let cycles = if !taken {
                    1
                } else if delayed {
                    2
                } else {
                    3
                };
                assert_eq!(
                    finish(&mut cpu, &mut bus),
                    Step::Instruction {
                        opcode,
                        minimum_cycles: cycles
                    }
                );
                assert_eq!(
                    cpu.registers.pc,
                    if taken && !delayed { target } else { 0x102 }
                );
                assert_eq!(
                    cpu.pending_branch(),
                    if taken && delayed { Some(target) } else { None }
                );
                cpu = restored(&cpu);
                if delayed && taken {
                    assert_eq!(
                        finish(&mut cpu, &mut bus),
                        Step::Instruction {
                            opcode: 0xe100,
                            minimum_cycles: 1
                        }
                    );
                    assert_eq!(cpu.registers.pc, target);
                    assert_eq!(cpu.pending_branch(), None);
                }
            }
        }
    }
    for base in [0x0023, 0x0003] {
        for n in 0..16 {
            for value in [0, 0x100, u32::MAX, 0xffff_ff00] {
                let opcode = base | (n << 8);
                let (mut cpu, mut bus) = fresh(opcode);
                cpu.registers.r[n as usize] = value;
                bus.put_word(0x102, 0xe000 | (n << 8));
                let target = 0x104_u32.wrapping_add(value);
                assert_eq!(
                    finish(&mut cpu, &mut bus),
                    Step::Instruction {
                        opcode,
                        minimum_cycles: 2
                    }
                );
                cpu = restored(&cpu);
                assert_eq!(cpu.pending_branch(), Some(target));
                if base == 0x0003 {
                    assert_eq!(cpu.registers.pr, 0x104);
                }
                finish(&mut cpu, &mut bus);
                assert_eq!(cpu.registers.pc, target);
                assert_eq!(cpu.registers.r[n as usize], 0);
            }
        }
    }
    for (base, t) in [(0x8f00, 1), (0x8d00, 0)] {
        let (mut cpu, mut bus) = fresh(base);
        cpu.registers.sr = t;
        bus.put_word(0x102, 0xa000);
        finish(&mut cpu, &mut bus);
        assert_eq!(cpu.pending_branch(), None);
        assert_eq!(
            finish(&mut cpu, &mut bus),
            Step::Instruction {
                opcode: 0xa000,
                minimum_cycles: 2
            }
        );
    }
    for n in 0..16 {
        for value in [0, 1, 2, u32::MAX] {
            let opcode = 0x4010 | (n << 8);
            let (mut cpu, mut bus) = fresh(opcode);
            cpu.registers.r[n as usize] = value;
            finish(&mut cpu, &mut bus);
            assert_eq!(cpu.registers.r[n as usize], value.wrapping_sub(1));
            assert_eq!(cpu.registers.sr & 1, u32::from(value == 1));
        }
    }
    let (mut cpu, mut bus) = fresh(0x0028);
    let mut expected = cpu.registers;
    expected.pc += 2;
    expected.mach = 0;
    expected.macl = 0;
    finish(&mut cpu, &mut bus);
    assert_eq!(cpu.registers, expected);
}
pub(super) fn run() {
    RECEIPT.with(|slot| slot.set((0xcbf29ce484222325, 0)));
    system();
    branches();
    let (mut cpu, mut bus) = fresh(0x4106);
    cpu.registers.r[1] = 0x200;
    cpu.instruction_minima = u64::MAX;
    bus.put_long(0x200, 0xfedc_ba98);
    let origin = cpu.registers;
    assert_eq!(cpu.step(&mut bus), Err(Fault::ClockOverflow));
    assert_eq!(cpu.registers, origin);
    assert_eq!(cpu.flight.unwrap().cursor, 2);
    assert_eq!(cpu.flight.unwrap().staged.mach, 0xfedc_ba98);
    restored(&cpu);

    let (mut cpu, mut bus) = fresh(0x4106);
    cpu.registers.r[1] = 0x200;
    bus.wait = Some(Wait {
        begin: 2,
        polls: 1,
        ticks: 1,
    });
    assert!(matches!(cpu.step(&mut bus), Ok(Step::Waiting { .. })));
    let mut malformed = cpu.encode_state().unwrap();
    assert_eq!(malformed[104], 0);
    let staged_start = 12 + 92 + 1 + 1 + 8 + 8 + 1;
    malformed[staged_start + 80] ^= 1;
    let mut target = Cpu::default();
    let original = target.clone();
    assert_eq!(
        target.decode_state(&malformed),
        Err(StateError::InvalidState)
    );
    assert_eq!(target, original);
    RECEIPT.with(|slot| {
        let (hash, count) = slot.get();
        let message = format!("SH2_416_CONTROLPREFIX={hash:016x}/{count}");
        #[cfg(not(target_arch = "wasm32"))]
        println!("{message}");
        #[cfg(target_arch = "wasm32")]
        wasm_bindgen_test::console_log!("{message}");
    });
}
