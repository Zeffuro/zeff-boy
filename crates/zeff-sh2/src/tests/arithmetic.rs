use super::bus::{TestBus, TestError, Wait, read};
use super::*;
use crate::bus::{AccessKind, Width};

const FORMS: [u16; 6] = [0x300e, 0x300f, 0x300a, 0x300b, 0x600b, 0x600a];

fn setup(opcode: u16, status: u32) -> (Cpu, TestBus) {
    let cpu = Cpu {
        registers: Registers {
            r: std::array::from_fn(|index| 0x1020_3040 + index as u32),
            pc: 0x100,
            sr: status,
            gbr: 0x1122_3344,
            vbr: 0x5566_7788,
            mach: 0x99aa_bbcc,
            macl: 0xddee_ff00,
            pr: 0x220,
        },
        ..Cpu::default()
    };
    let mut bus = TestBus::default();
    bus.put_word(0x100, opcode);
    (cpu, bus)
}

fn expected(base: u16, left: u32, right: u32, sr: u32) -> (u32, u32) {
    let carry = u64::from(sr & 1);
    let (value, flag) = match base {
        0x300e => {
            let sum = u64::from(left) + u64::from(right) + carry;
            (sum as u32, sum > u64::from(u32::MAX))
        }
        0x300f | 0x300b => {
            let left = i64::from(left as i32);
            let right = i64::from(right as i32);
            let value = if base == 0x300f {
                left + right
            } else {
                left - right
            };
            (
                value as u32,
                value < i64::from(i32::MIN) || value > i64::from(i32::MAX),
            )
        }
        0x300a | 0x600a => {
            let left = if base == 0x300a { u64::from(left) } else { 0 };
            let subtrahend = u64::from(right) + carry;
            (left.wrapping_sub(subtrahend) as u32, left < subtrahend)
        }
        0x600b => return ((-i64::from(right)) as u32, sr),
        _ => unreachable!(),
    };
    (value, (sr & !1) | u32::from(flag))
}

fn instruction(cpu: &mut Cpu, bus: &mut TestBus, opcode: u16) {
    assert_eq!(
        cpu.step(bus),
        Ok(Step::Instruction {
            opcode,
            minimum_cycles: 1
        })
    );
    assert!(!cpu.halted());
    assert!(!cpu.instruction_pending());
}

fn roundtrip(cpu: &Cpu) -> Cpu {
    let bytes = cpu.encode_state().unwrap();
    let mut restored = Cpu::default();
    restored.decode_state(&bytes).unwrap();
    assert_eq!(&restored, cpu);
    assert_eq!(restored.encode_state().unwrap(), bytes);
    restored
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn arithmetic_all_register_pairs_boundary_cartesian_and_original_t() {
    super::batch_arithmetic::run();
    super::batch_memory::run();
    super::batch_atomic::run();
    super::batch_interrupt::run();
    super::batch_sleep::run();
    super::batch_mac_long::run();
    let values = [
        0,
        1,
        2,
        0x7fff_fffe,
        0x7fff_ffff,
        0x8000_0000,
        0x8000_0001,
        0xffff_fffe,
        0xffff_ffff,
        0x1234_5678,
        0x8765_4321,
        0x10000,
    ];
    let mut cases = 0_u32;
    let mut fingerprint = 0xcbf2_9ce4_8422_2325_u64;
    for n in 0..16 {
        for m in 0..16 {
            for left in values {
                for right in values {
                    for t in 0..=1 {
                        for base in FORMS {
                            let sr = (if (n + m) % 2 == 0 { 0x3f2 } else { 0 }) | t;
                            let opcode = base | (n as u16) << 8 | (m as u16) << 4;
                            let (mut cpu, mut bus) = setup(opcode, sr);
                            cpu.registers.r[n] = left;
                            cpu.registers.r[m] = right;
                            let mut registers = cpu.registers;
                            let (result, status) =
                                expected(base, registers.r[n], registers.r[m], sr);
                            registers.r[n] = result;
                            registers.sr = status;
                            registers.pc = 0x102;
                            instruction(&mut cpu, &mut bus, opcode);
                            assert_eq!(cpu.registers, registers, "opcode={opcode:04x}");
                            assert_eq!(cpu.pending_branch(), None);
                            assert_eq!(cpu.instruction_minima(), 1);
                            assert_eq!(cpu.wait_ticks(), 0);
                            assert_eq!(
                                bus.begins,
                                vec![read(0x100, Width::Word, AccessKind::Fetch)]
                            );
                            assert_eq!(bus.completed, bus.begins);
                            for word in [u32::from(opcode), result, status] {
                                fingerprint =
                                    (fingerprint ^ u64::from(word)).wrapping_mul(0x100_0000_01b3);
                            }
                            cases += 1;
                        }
                    }
                }
            }
        }
    }
    assert_eq!(cases, 442368);
    println!("sh2-arithmetic-v1 {fingerprint:016x} cases={cases}");
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn literal_multiword_carry_borrow_and_negation_chains() {
    for (base, left, right, result, t) in [
        (0x300e, 0xffff_ffff_ffff_ffff_u64, 1_u64, 0, 1),
        (0x300e, 0x0000_0001_ffff_ffff, 1, 0x0000_0002_0000_0000, 0),
        (0x300a, 0, 1, 0xffff_ffff_ffff_ffff, 1),
        (0x300a, 0x0000_0002_0000_0000, 1, 0x0000_0001_ffff_ffff, 0),
        (0x600a, 0, 1, 0xffff_ffff_ffff_ffff, 1),
        (0x600a, 0, 0, 0, 0),
    ] {
        let low = base | 0x130;
        let high = base | 0x020;
        let (mut cpu, mut bus) = setup(low, 0x3f2);
        cpu.registers.r[0] = (left >> 32) as u32;
        cpu.registers.r[1] = left as u32;
        cpu.registers.r[2] = (right >> 32) as u32;
        cpu.registers.r[3] = right as u32;
        bus.put_word(0x102, high);
        instruction(&mut cpu, &mut bus, low);
        let mut restored = roundtrip(&cpu);
        let mut restored_bus = bus.clone();
        instruction(&mut cpu, &mut bus, high);
        instruction(&mut restored, &mut restored_bus, high);
        assert_eq!(cpu, restored);
        assert_eq!(bus, restored_bus);
        assert_eq!(
            (u64::from(cpu.registers.r[0]) << 32) | u64::from(cpu.registers.r[1]),
            result
        );
        assert_eq!(cpu.registers.sr, 0x3f2 | t);
        assert_eq!(cpu.registers.pc, 0x104);
        assert_eq!(cpu.instruction_minima(), 2);
        roundtrip(&cpu);
    }
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn arithmetic_delay_slots_commit_captured_target_with_codec_continuation() {
    for base in FORMS {
        for t in 0..=1 {
            let opcode = base | 0x120;
            let (mut cpu, mut bus) = setup(0xa07e, 0x3f2 | t);
            cpu.registers.r[1] = 0x7fff_ffff;
            cpu.registers.r[2] = 1;
            bus.put_word(0x102, opcode);
            assert_eq!(
                cpu.step(&mut bus),
                Ok(Step::Instruction {
                    opcode: 0xa07e,
                    minimum_cycles: 2
                })
            );
            assert_eq!(cpu.pending_branch(), Some(0x200));
            let mut restored = roundtrip(&cpu);
            let mut restored_bus = bus.clone();
            let mut registers = cpu.registers;
            let (result, status) = expected(base, registers.r[1], registers.r[2], registers.sr);
            registers.r[1] = result;
            registers.sr = status;
            registers.pc = 0x200;
            instruction(&mut cpu, &mut bus, opcode);
            instruction(&mut restored, &mut restored_bus, opcode);
            assert_eq!(cpu, restored);
            assert_eq!(bus, restored_bus);
            assert_eq!(cpu.registers, registers);
            assert_eq!(cpu.pending_branch(), None);
            assert_eq!(cpu.instruction_minima(), 3);
            assert_eq!(
                bus.begins,
                vec![
                    read(0x100, Width::Word, AccessKind::Fetch),
                    read(0x102, Width::Word, AccessKind::Fetch)
                ]
            );
            assert_eq!(bus.completed, bus.begins);
            roundtrip(&cpu);
        }
    }
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn arithmetic_fetch_waits_restore_owned_bus_and_failed_fetch_cannot_execute() {
    for base in FORMS {
        for t in 0..=1 {
            let opcode = base | 0x120;
            let (mut cpu, mut bus) = setup(opcode, 0x3f2 | t);
            cpu.registers.r[1] = u32::MAX;
            cpu.registers.r[2] = 1;
            let mut ready = cpu.clone();
            let mut ready_bus = bus.clone();
            instruction(&mut ready, &mut ready_bus, opcode);
            bus.wait = Some(Wait {
                begin: 1,
                polls: 2,
                ticks: 7,
            });
            let initial = cpu.registers;
            for _ in 0..3 {
                assert!(matches!(cpu.step(&mut bus), Ok(Step::Waiting { .. })));
                assert_eq!(cpu.registers, initial);
                assert_eq!(cpu.instruction_minima(), 0);
                assert!(bus.completed.is_empty());
                let mut restored = roundtrip(&cpu);
                let mut restored_bus = bus.clone();
                while matches!(restored.step(&mut restored_bus), Ok(Step::Waiting { .. })) {}
                assert_eq!(restored.registers, ready.registers);
                assert_eq!(restored.instruction_minima(), 1);
                assert_eq!(restored.wait_ticks(), 21);
                assert_eq!(restored_bus.begins, ready_bus.begins);
                assert_eq!(restored_bus.completed, ready_bus.completed);
                roundtrip(&restored);
            }
            instruction(&mut cpu, &mut bus, opcode);
            assert_eq!(cpu.registers, ready.registers);
            assert_eq!(cpu.wait_ticks(), 21);
            assert_eq!(bus.begins.len(), 1);
            assert_eq!(bus.polls.len(), 3);
            roundtrip(&cpu);

            let (mut cpu, mut bus) = setup(opcode, 0x3f2 | t);
            let initial = cpu.registers;
            bus.fail_begin = Some(1);
            assert_eq!(
                cpu.step(&mut bus),
                Err(Fault::Bus {
                    request: read(0x100, Width::Word, AccessKind::Fetch),
                    source: TestError::Injected
                })
            );
            assert_eq!(cpu.registers, initial);
            assert_eq!(cpu.instruction_minima(), 0);
            assert!(bus.completed.is_empty());
            let snapshot = bus.clone();
            let mut restored = roundtrip(&cpu);
            assert_eq!(restored.step(&mut bus), Err(Fault::Halted));
            assert_eq!(cpu.step(&mut bus), Err(Fault::Halted));
            assert_eq!(bus, snapshot);
        }
    }
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn former_capability_halt_wire_shapes_reject_transactionally() {
    let (mut old_shape, mut bus) = setup(0x000f, 0x3f3);
    assert_eq!(
        old_shape.step(&mut bus),
        Err(Fault::UnsupportedInstruction {
            pc: 0x100,
            opcode: 0x000f
        })
    );
    let bytes = old_shape.encode_state().unwrap();
    assert_eq!(&bytes[217..219], &0x000f_u16.to_le_bytes());
    for base in FORMS {
        let opcode = base | 0x120;
        let mut former = bytes.clone();
        former[217..219].copy_from_slice(&opcode.to_le_bytes());
        let mut target = Cpu::default();
        let original = target.clone();
        assert_eq!(target.decode_state(&former), Err(StateError::InvalidState));
        assert_eq!(target, original);
    }
}
