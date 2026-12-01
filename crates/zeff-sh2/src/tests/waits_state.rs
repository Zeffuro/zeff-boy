use super::bus::{TestBus, Wait};
use super::*;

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
fn codec_continues_captured_branch_at_each_boundary() {
    pc_slot_continuations();
    for instruction in 0..=3 {
        let mut cpu = Cpu::default();
        let mut bus = TestBus::default();
        cpu.registers.pc = 0x100;
        cpu.registers.r[1] = 0x180;
        for (address, opcode) in [(0x100, 0x412b), (0x102, 0xe100), (0x180, 0x7001)] {
            bus.put_word(address, opcode);
        }
        for _ in 0..instruction {
            cpu.step(&mut bus).unwrap();
        }
        let mut restored = roundtrip(&cpu);
        let mut restored_bus = bus.clone();
        for _ in instruction..3 {
            assert_eq!(cpu.step(&mut bus), restored.step(&mut restored_bus));
            assert_eq!(cpu, restored);
            assert_eq!(bus, restored_bus);
        }
        assert_eq!(cpu.registers.pc, 0x182);
        assert_eq!(cpu.registers.r[1], 0);
        assert_eq!(cpu.registers.r[0], 1);
    }
}

fn pc_slot_continuations() {
    use super::bus::read;
    use crate::bus::{AccessKind, Width};
    let mut continuations = 0;
    for (target, word_address, long_address) in [(0x200, 0x208, 0x20c), (0x202, 0x20a, 0x210)] {
        for branch in [0xa07e, 0xb07e, 0x402b, 0x400b, 0x000b, 0x002b] {
            let branch = branch
                + if branch >= 0xa000 && target == 0x202 {
                    1
                } else {
                    0
                };
            for (opcode, address, width, value) in [
                (0x9003, word_address, Some(Width::Word), 0xffff_8080),
                (0xd003, long_address, Some(Width::Long), 0x8080_8080),
                (0xc703, long_address, None, long_address),
            ] {
                for stage in 1..=if width.is_some() { 2 } else { 1 } {
                    let mut cpu = Cpu::default();
                    cpu.registers.pc = 0x100;
                    cpu.registers.r[0] = target;
                    cpu.registers.r[15] = 0x300;
                    cpu.registers.pr = target;
                    cpu.registers.sr = 0x3f3;
                    let mut bus = TestBus::default();
                    bus.put_word(0x100, branch);
                    bus.put_word(0x102, opcode);
                    bus.put_word(target as usize, 0x7101);
                    bus.put_long(0x300, target);
                    bus.put_long(0x304, 0x3f2);
                    if let Some(width) = width {
                        let size = width.bytes() as usize;
                        bus.bytes[address as usize..address as usize + size].fill(0x80);
                    }
                    cpu.step(&mut bus).unwrap();
                    assert_eq!(cpu.pending_branch(), Some(target));
                    cpu = roundtrip(&cpu);
                    let origin = cpu.registers;
                    let memory = bus.bytes.clone();
                    let minima = cpu.instruction_minima();
                    let begin = bus.begins.len() + stage;
                    let fetch = read(0x102, Width::Word, AccessKind::Fetch);
                    let data = width.map(|width| read(address, width, AccessKind::Data));
                    let owned = if stage == 1 { fetch } else { data.unwrap() };
                    let mut requests = bus.begins.clone();
                    requests.push(fetch);
                    requests.extend(data);
                    let mut expected = origin;
                    expected.pc = target;
                    expected.r[0] = value;
                    bus.wait = Some(Wait {
                        begin,
                        polls: 2,
                        ticks: 7,
                    });
                    let mut endpoint = None;
                    for cut in 0..3 {
                        assert_eq!(
                            cpu.step(&mut bus),
                            Ok(Step::Waiting {
                                request: owned,
                                token: 0x8000 + begin as u64
                            })
                        );
                        assert_eq!(cpu.registers, origin);
                        assert_eq!(bus.bytes, memory);
                        assert_eq!(cpu.pending_branch(), Some(target));
                        assert_eq!(cpu.instruction_minima(), minima);
                        let mut other = roundtrip(&cpu);
                        let mut other_bus = bus.clone();
                        for _ in cut..2 {
                            assert!(matches!(
                                other.step(&mut other_bus),
                                Ok(Step::Waiting { .. })
                            ));
                        }
                        assert_eq!(
                            other.step(&mut other_bus),
                            Ok(Step::Instruction {
                                opcode,
                                minimum_cycles: 1
                            })
                        );
                        assert_eq!(other.registers, expected);
                        assert_eq!(other.pending_branch(), None);
                        assert_eq!(other_bus.bytes, memory);
                        assert_eq!(other_bus.begins, requests);
                        assert_eq!(other_bus.completed, requests);
                        assert_eq!(other_bus.polls, vec![(owned, 0x8000 + begin as u64); 3]);
                        assert_eq!(other.wait_ticks(), 21);
                        assert_eq!(other.instruction_minima(), minima + 1);
                        other = roundtrip(&other);
                        assert_eq!(
                            other.step(&mut other_bus),
                            Ok(Step::Instruction {
                                opcode: 0x7101,
                                minimum_cycles: 1
                            })
                        );
                        let mut future = expected;
                        future.pc += 2;
                        future.r[1] = 1;
                        assert_eq!(other.registers, future);
                        if let Some((previous, previous_bus)) = &endpoint {
                            assert_eq!(&other, previous);
                            assert_eq!(&other_bus, previous_bus);
                        }
                        endpoint = Some((other, other_bus));
                        continuations += 1;
                    }
                    assert_eq!(
                        cpu.step(&mut bus),
                        Ok(Step::Instruction {
                            opcode,
                            minimum_cycles: 1
                        })
                    );
                    assert_eq!(cpu.registers, expected);
                    cpu.step(&mut bus).unwrap();
                    let (other, other_bus) = endpoint.unwrap();
                    assert_eq!(cpu, other);
                    assert_eq!(bus, other_bus);
                }
            }
        }
    }
    assert_eq!(continuations, 180);
    println!("ADDRESSING160_SLOT_CONTINUATIONS={continuations}");
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn codec_rejects_truncated_wrong_variant_trailing_and_noncanonical_state_transactionally() {
    let mut snapshots = vec![Cpu::default()];
    let mut resetting = Cpu::default();
    resetting.begin_reset(ResetKind::Manual).unwrap();
    snapshots.push(resetting);
    let mut pending = Cpu::default();
    pending.registers.pc = 0x100;
    let mut bus = TestBus::default();
    bus.put_word(0x100, 0x6012);
    pending.registers.r[1] = 0x200;
    bus.wait = Some(Wait {
        begin: 2,
        polls: 1,
        ticks: 5,
    });
    assert!(matches!(pending.step(&mut bus), Ok(Step::Waiting { .. })));
    snapshots.push(pending);
    let mut halted = Cpu::default();
    halted.registers.pc = 0x101;
    assert!(halted.step(&mut TestBus::default()).is_err());
    snapshots.push(halted);
    for original in snapshots {
        roundtrip(&original);
        let bytes = original.encode_state().unwrap();
        for end in 0..bytes.len() {
            let mut target = original.clone();
            assert!(target.decode_state(&bytes[..end]).is_err());
            assert_eq!(target, original);
        }
        for index in 0..12 {
            let mut invalid = bytes.clone();
            invalid[index] ^= 0x80;
            let mut target = original.clone();
            assert_eq!(target.decode_state(&invalid), Err(StateError::WrongFormat));
            assert_eq!(target, original);
        }
        let mut target = original.clone();
        let mut extra = bytes.clone();
        extra.push(0);
        assert_eq!(target.decode_state(&extra), Err(StateError::TrailingBytes));
        assert_eq!(target, original);
        assert_eq!(
            target.decode_state(&[0; MAX_STATE_BYTES + 1]),
            Err(StateError::TooLarge)
        );
        assert_eq!(target, original);
        let mut invalid = bytes.clone();
        invalid[80] |= 4;
        assert_eq!(target.decode_state(&invalid), Err(StateError::InvalidState));
        assert_eq!(target, original);
        for index in 12..bytes.len() {
            for mutation in [1, 0xff] {
                let mut input = bytes.clone();
                input[index] ^= mutation;
                let mut target = original.clone();
                if target.decode_state(&input).is_ok() {
                    roundtrip(&target);
                } else {
                    assert_eq!(target, original);
                }
            }
        }
    }
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn state_refuses_forged_transfer_plan_staged_values_and_token_ownership() {
    let mut cpu = Cpu::default();
    cpu.registers.pc = 0x100;
    cpu.registers.r[1] = 0x200;
    let mut bus = TestBus::default();
    bus.put_word(0x100, 0x6012);
    bus.wait = Some(Wait {
        begin: 2,
        polls: 1,
        ticks: 5,
    });
    cpu.step(&mut bus).unwrap();
    roundtrip(&cpu);
    for mutation in 0..8 {
        let mut invalid = cpu.clone();
        let flight = invalid.flight.as_mut().unwrap();
        match mutation {
            0 => flight.transfers[1].as_mut().unwrap().request.write = Some(0xbad),
            1 => flight.transfers[1].as_mut().unwrap().request.address = 0x204,
            2 => flight.cursor = 5,
            3 => flight.count = 4,
            4 => flight.staged.r[3] = 42,
            5 => flight.origin.pc = 0x102,
            6 => flight.binding = None,
            7 => flight.slot_target = Some(0x180),
            _ => unreachable!(),
        }
        assert_eq!(invalid.encode_state(), Err(StateError::InvalidState));
    }
    let original = cpu.clone();
    cpu.registers.r[3] = 42;
    let snapshot = bus.clone();
    assert_eq!(cpu.step(&mut bus), Err(Fault::BoundaryChanged));
    assert_eq!(bus, snapshot);
    assert_eq!(cpu.encode_state(), Err(StateError::InvalidState));
    cpu = original;
    cpu.registers.sr |= 4;
    assert_eq!(cpu.step(&mut bus), Err(Fault::InvalidRegisters));
    assert_eq!(bus, snapshot);

    use super::bus::{TestError, read};
    use super::operations::{ADDRESSING_OPCODES, addressing_fixture, memory_after};
    use crate::bus::{AccessKind, Width};
    for opcode in ADDRESSING_OPCODES {
        for begin in 1..=2 {
            let (mut cpu, mut bus, mut expected, request) = addressing_fixture(opcode);
            if begin == 1 {
                cpu.registers.sr |= 1;
                expected.sr |= 1;
            }
            let initial = cpu.registers;
            let memory = bus.bytes.clone();
            let expected_memory = memory_after(&bus, request);
            bus.wait = Some(Wait {
                begin,
                polls: 2,
                ticks: 7,
            });
            let owned = if begin == 1 {
                read(0x100, Width::Word, AccessKind::Fetch)
            } else {
                request
            };
            let mut endpoint = None;
            for cut in 0..3 {
                assert_eq!(
                    cpu.step(&mut bus),
                    Ok(Step::Waiting {
                        request: owned,
                        token: 0x8000 + begin as u64
                    })
                );
                assert_eq!(cpu.registers, initial);
                assert_eq!(bus.bytes, memory);
                assert_eq!(cpu.instruction_minima(), 0);
                assert_eq!(cpu.begin_reset(ResetKind::Manual), Err(Fault::ResetBusy));
                let mut other = roundtrip(&cpu);
                assert_eq!(&cpu.encode_state().unwrap()[8..12], &[1, 0, 0, 0]);
                let mut other_bus = bus.clone();
                for _ in cut..2 {
                    assert!(matches!(
                        other.step(&mut other_bus),
                        Ok(Step::Waiting { .. })
                    ));
                    assert_eq!(other.registers, initial);
                    assert_eq!(other_bus.bytes, memory);
                }
                assert_eq!(
                    other.step(&mut other_bus),
                    Ok(Step::Instruction {
                        opcode,
                        minimum_cycles: 1
                    })
                );
                assert_eq!(other.registers, expected);
                assert_eq!(other_bus.bytes, expected_memory);
                assert_eq!(
                    other_bus.begins,
                    vec![read(0x100, Width::Word, AccessKind::Fetch), request]
                );
                assert_eq!(other_bus.completed, other_bus.begins);
                assert_eq!(other_bus.polls.len(), 3);
                assert!(
                    other_bus
                        .polls
                        .iter()
                        .all(|&(got, token)| got == owned && token == 0x8000 + begin as u64)
                );
                assert_eq!(other.wait_ticks(), 21);
                assert_eq!(other.instruction_minima(), 1);
                roundtrip(&other);
                if let Some((previous, previous_bus)) = &endpoint {
                    assert_eq!(&other, previous);
                    assert_eq!(&other_bus, previous_bus);
                }
                endpoint = Some((other, other_bus));
            }
            assert_eq!(
                cpu.step(&mut bus),
                Ok(Step::Instruction {
                    opcode,
                    minimum_cycles: 1
                })
            );
            assert_eq!(cpu.registers, expected);
            assert_eq!(bus.bytes, expected_memory);
            let (other, other_bus) = endpoint.unwrap();
            assert_eq!(cpu, other);
            assert_eq!(bus, other_bus);
            roundtrip(&cpu);
        }
        for poll in [false, true] {
            let (mut cpu, mut bus, _, request) = addressing_fixture(opcode);
            let initial = cpu.registers;
            let memory = bus.bytes.clone();
            if poll {
                bus.wait = Some(Wait {
                    begin: 2,
                    polls: 0,
                    ticks: 5,
                });
                bus.fail_poll = Some(1);
                assert!(matches!(cpu.step(&mut bus), Ok(Step::Waiting { .. })));
                cpu = roundtrip(&cpu);
            } else {
                bus.fail_begin = Some(2);
            }
            assert_eq!(
                cpu.step(&mut bus),
                Err(Fault::Bus {
                    request,
                    source: TestError::Injected
                })
            );
            assert_eq!(cpu.registers, initial);
            assert_eq!(bus.bytes, memory);
            assert_eq!(cpu.instruction_minima(), 0);
            assert_eq!(
                bus.completed,
                vec![read(0x100, Width::Word, AccessKind::Fetch)]
            );
            let frozen = bus.clone();
            assert_eq!(roundtrip(&cpu).step(&mut bus), Err(Fault::Halted));
            assert_eq!(bus, frozen);
        }
        let (mut cpu, mut bus, _, _) = addressing_fixture(opcode);
        bus.wait = Some(Wait {
            begin: 2,
            polls: 0,
            ticks: 5,
        });
        cpu.step(&mut bus).unwrap();
        roundtrip(&cpu);
        for mutation in 0..7 {
            let mut forged = cpu.clone();
            let flight = forged.flight.as_mut().unwrap();
            match mutation {
                0 => flight.staged.r[3] ^= 1,
                1 => flight.staged.pc ^= 2,
                2 => flight.transfers[1].as_mut().unwrap().request.address ^= 4,
                3 => {
                    let width = &mut flight.transfers[1].as_mut().unwrap().request.width;
                    *width = if *width == Width::Byte {
                        Width::Word
                    } else {
                        Width::Byte
                    };
                }
                4 => flight.transfers[1].as_mut().unwrap().destination = Destination::Pc,
                5 => flight.pending_token = None,
                6 => {
                    let write = &mut flight.transfers[1].as_mut().unwrap().request.write;
                    *write = Some(write.unwrap_or(0) ^ 1);
                }
                _ => unreachable!(),
            }
            assert_eq!(forged.encode_state(), Err(StateError::InvalidState));
        }
        let original = cpu.clone();
        for register in 0..17 {
            let mut invalid = cpu.encode_state().unwrap();
            invalid[123 + register * 4] ^= 1;
            assert_eq!(cpu.decode_state(&invalid), Err(StateError::InvalidState));
            assert_eq!(cpu, original);
        }
        let mut invalid = cpu.encode_state().unwrap();
        assert_eq!(invalid[220], 1);
        invalid[220] = 0;
        invalid.drain(221..229);
        assert_eq!(cpu.decode_state(&invalid), Err(StateError::InvalidState));
        assert_eq!(cpu, original);
        let mut wrong_bus = bus.clone();
        wrong_bus.binding += 1;
        let frozen = wrong_bus.clone();
        assert!(matches!(
            cpu.step(&mut wrong_bus),
            Err(Fault::BusBinding { .. })
        ));
        assert_eq!(cpu, original);
        assert_eq!(wrong_bus, frozen);
        bus.change_token_poll = Some(1);
        let mut other = roundtrip(&cpu);
        let mut other_bus = bus.clone();
        let result = cpu.step(&mut bus);
        assert_eq!(
            result,
            Err(Fault::ChangedToken {
                expected: 0x8002,
                actual: 0x8003
            })
        );
        assert_eq!(other.step(&mut other_bus), result);
        assert_eq!(other, cpu);
        assert_eq!(other_bus, bus);
        assert_eq!(cpu.registers, original.registers);
        roundtrip(&cpu);
    }
    let (mut old, mut bus, _, _) = addressing_fixture(ADDRESSING_OPCODES[0]);
    bus.put_word(0x100, 0x000f);
    assert!(matches!(
        old.step(&mut bus),
        Err(Fault::UnsupportedInstruction { .. })
    ));
    let bytes = old.encode_state().unwrap();
    assert_eq!(&bytes[217..219], &0x000f_u16.to_le_bytes());
    for opcode in ADDRESSING_OPCODES.into_iter().chain([0xc700]) {
        let mut former = bytes.clone();
        former[217..219].copy_from_slice(&opcode.to_le_bytes());
        let mut target = Cpu::default();
        target.registers.r[3] = 42;
        let original = target.clone();
        assert_eq!(target.decode_state(&former), Err(StateError::InvalidState));
        assert_eq!(target, original);
    }
    let (mut old, mut bus, _, _) = addressing_fixture(0x801f);
    bus.put_word(0x100, 0xafff);
    bus.put_word(0x102, 0x000f);
    assert_eq!(
        old.step(&mut bus),
        Ok(Step::Instruction {
            opcode: 0xafff,
            minimum_cycles: 2
        })
    );
    assert_eq!(old.pending_branch(), Some(0x102));
    assert_eq!(old.registers.pc, 0x102);
    assert_eq!(
        old.step(&mut bus),
        Err(Fault::UnsupportedInstruction {
            pc: 0x102,
            opcode: 0x000f
        })
    );
    let bytes = old.encode_state().unwrap();
    assert_eq!(&bytes[221..223], &0x000f_u16.to_le_bytes());
    for opcode in [
        0x6114_u16, 0x6115, 0x6116, 0x801f, 0x811f, 0x121f, 0x841f, 0x851f, 0x521f, 0x0214, 0x0215,
        0x0216, 0x021c, 0x021d, 0x021e, 0xc0ff, 0xc1ff, 0xc2ff, 0xc4ff, 0xc5ff, 0xc6ff, 0x92ff,
        0xd2ff, 0xc73f,
    ] {
        let mut former = bytes.clone();
        former[221..223].copy_from_slice(&opcode.to_le_bytes());
        let mut target = Cpu::default();
        target.decode_state(&former).unwrap();
        assert!(target.halted());
        assert_eq!(target.encode_state().unwrap(), former);
        let before = target.clone();
        let bus_before = bus.clone();
        assert_eq!(target.step(&mut bus), Err(Fault::Halted));
        assert_eq!(target, before);
        assert_eq!(bus, bus_before);
        target.begin_reset(ResetKind::Manual).unwrap();
        assert!(!target.halted());
        assert_eq!(target.registers, before.registers);
        assert_eq!(target.pending_branch(), None);
        assert_eq!(bus, bus_before);
    }
    let mut former = bytes;
    former[221..223].copy_from_slice(&0xc700_u16.to_le_bytes());
    let mut target = Cpu::default();
    let original = target.clone();
    assert_eq!(target.decode_state(&former), Err(StateError::InvalidState));
    assert_eq!(target, original);
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn codec_rejects_a_pending_store_with_removed_ownership_token() {
    let mut cpu = Cpu::default();
    cpu.registers.pc = 0x100;
    cpu.registers.r[0] = 0x200;
    cpu.registers.r[1] = 0x1234_abcd;
    let mut bus = TestBus::default();
    bus.put_word(0x100, 0x2012);
    bus.wait = Some(Wait {
        begin: 2,
        polls: 1,
        ticks: 5,
    });
    assert!(matches!(cpu.step(&mut bus), Ok(Step::Waiting { .. })));
    let original = cpu.clone();
    let bus_snapshot = bus.clone();
    let mut bytes = cpu.encode_state().unwrap();
    let token_flag = 220;
    assert_eq!(bytes[token_flag], 1);
    bytes[token_flag] = 0;
    bytes.drain(token_flag + 1..token_flag + 9);
    assert_eq!(cpu.decode_state(&bytes), Err(StateError::InvalidState));
    assert_eq!(cpu, original);
    assert_eq!(bus, bus_snapshot);
    assert_eq!(bus.long(0x200), 0);
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn clock_capacity_failure_precedes_new_transfer_and_reset_does_not_steal_pending_work() {
    for opcode in [
        0x0009, 0x4004, 0x4005, 0x4024, 0x4025, 0x4020, 0x4021, 0x4000, 0x4001, 0x4008, 0x4009,
        0x4018, 0x4019, 0x4028, 0x4029, 0x6128, 0x6129, 0x212d, 0x612e, 0x612f, 0x612c, 0x612d,
        0xc7ff,
    ] {
        let mut cpu = Cpu::default();
        cpu.registers.pc = 0x100;
        cpu.wait_ticks = u64::MAX - u64::from(u32::MAX) + 1;
        let mut bus = TestBus::default();
        bus.put_word(0x100, opcode);
        assert_eq!(cpu.step(&mut bus), Err(Fault::ClockOverflow));
        assert!(bus.begins.is_empty());
        roundtrip(&cpu);
        cpu.begin_reset(ResetKind::PowerOn).unwrap();
        assert!(!cpu.halted());
        assert_eq!(cpu.wait_ticks(), u64::MAX - u64::from(u32::MAX) + 1);

        let mut cpu = Cpu::default();
        cpu.registers.pc = 0x100;
        cpu.registers.r[0] = 0x8000_0001;
        cpu.registers.sr = 0x3f3;
        cpu.instruction_minima = u64::MAX;
        let registers = cpu.registers;
        assert_eq!(cpu.step(&mut bus), Err(Fault::ClockOverflow));
        assert_eq!(cpu.registers, registers);
        assert_eq!(bus.begins.len(), 1);
        roundtrip(&cpu);
        assert_eq!(cpu.step(&mut bus), Err(Fault::Halted));
        assert_eq!(bus.begins.len(), 1);
    }
    for opcode in super::operations::ADDRESSING_OPCODES {
        let (mut cpu, mut bus, _, request) = super::operations::addressing_fixture(opcode);
        cpu.wait_ticks = u64::MAX - u64::from(u32::MAX) + 1;
        assert_eq!(cpu.step(&mut bus), Err(Fault::ClockOverflow));
        assert!(bus.begins.is_empty());
        roundtrip(&cpu);
        let (mut cpu, mut bus, _, _) = super::operations::addressing_fixture(opcode);
        let initial = cpu.registers;
        let memory = super::operations::memory_after(&bus, request);
        cpu.instruction_minima = u64::MAX;
        assert_eq!(cpu.step(&mut bus), Err(Fault::ClockOverflow));
        assert_eq!(cpu.registers, initial);
        assert_eq!(bus.bytes, memory);
        assert_eq!(bus.begins.len(), 2);
        assert_eq!(bus.completed, bus.begins);
        assert_eq!(cpu.instruction_minima(), u64::MAX);
        let frozen = bus.clone();
        assert_eq!(roundtrip(&cpu).step(&mut bus), Err(Fault::Halted));
        assert_eq!(bus, frozen);
    }
}
