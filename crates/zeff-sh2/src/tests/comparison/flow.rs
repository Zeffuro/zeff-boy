use super::*;

fn paired_step(cpu: &mut Cpu, bus: &mut TestBus, opcode: u16, cycles: u8) {
    let mut restored = roundtrip(cpu);
    let mut restored_bus = bus.clone();
    instruction(cpu, bus, opcode, cycles);
    instruction(&mut restored, &mut restored_bus, opcode, cycles);
    assert_eq!(*cpu, restored);
    assert_eq!(*bus, restored_bus);
    roundtrip(cpu);
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn literal_comparison_chain_continues_through_codec_cuts() {
    let program = [
        (0x100, 0xe080),
        (0x102, 0x8880),
        (0x104, 0x0129),
        (0x106, 0xe27f),
        (0x108, 0x3023),
        (0x10a, 0x0329),
        (0x10c, 0x3022),
        (0x10e, 0x0429),
        (0x110, 0xa076),
        (0x112, 0x4011),
        (0x200, 0x2512),
    ];
    let mut receipt = Receipt::new();
    for t in 0..=1 {
        let (mut cpu, mut bus) = setup(program[0].1, 0x3f2 | t);
        cpu.registers.r[5] = 0x300;
        let mut final_registers = cpu.registers;
        final_registers.r[0] = 0xffff_ff80;
        final_registers.r[1] = 1;
        final_registers.r[2] = 127;
        final_registers.r[3] = 0;
        final_registers.r[4] = 1;
        final_registers.sr = 0x3f2;
        final_registers.pc = 0x202;
        for (address, opcode) in program {
            bus.put_word(address, opcode);
        }
        let expected_t = [t, 1, 1, 1, 0, 0, 1, 1, 1, 0, 0];
        for (index, (_, opcode)) in program.into_iter().enumerate() {
            paired_step(&mut cpu, &mut bus, opcode, if index == 8 { 2 } else { 1 });
            assert_eq!(cpu.registers.sr, 0x3f2 | expected_t[index]);
            assert_eq!(
                cpu.pending_branch(),
                if index == 8 { Some(0x200) } else { None }
            );
            assert_eq!(
                cpu.instruction_minima(),
                (index + 1 + usize::from(index >= 8)) as u64
            );
            receipt.record(opcode, &cpu);
        }
        assert_eq!(cpu.registers, final_registers);
        assert_eq!(cpu.instruction_minima(), 12);
        assert_eq!(cpu.wait_ticks(), 0);
        assert_eq!(bus.long(0x300), 1);
        let mut requests: Vec<_> = program
            .into_iter()
            .map(|(address, _)| read(address as u32, Width::Word, AccessKind::Fetch))
            .collect();
        requests.push(write(0x300, 1, AccessKind::Data));
        assert_eq!(bus.begins, requests);
        assert_eq!(bus.completed, requests);
        assert!(bus.polls.is_empty());
    }
    let literals = [
        (0x8880, true),
        (0x887f, false),
        (0x3012, true),
        (0x3102, false),
        (0x3013, false),
        (0x3103, true),
        (0x3016, true),
        (0x3106, false),
        (0x3017, false),
        (0x3107, true),
        (0x4011, false),
        (0x4311, true),
        (0x4015, false),
        (0x4415, true),
    ];
    for t in 0..=1 {
        let (mut cpu, mut bus) = setup(literals[0].0, 0x3f2 | t);
        cpu.registers.r[0] = 0xffff_ff80;
        cpu.registers.r[1] = 127;
        cpu.registers.r[2] = 0xffff_ffff;
        cpu.registers.r[3] = 0;
        cpu.registers.r[4] = 1;
        let mut registers = cpu.registers;
        for (index, &(opcode, _)) in literals.iter().enumerate() {
            bus.put_word(0x100 + index * 2, opcode);
        }
        for (index, (opcode, truth)) in literals.into_iter().enumerate() {
            paired_step(&mut cpu, &mut bus, opcode, 1);
            registers.pc = 0x102 + index as u32 * 2;
            registers.sr = 0x3f2 | u32::from(truth);
            assert_eq!(cpu.registers, registers);
            assert_eq!(cpu.pending_branch(), None);
            assert_eq!(cpu.instruction_minima(), index as u64 + 1);
            receipt.record(opcode, &cpu);
        }
        assert_eq!(
            bus.begins,
            (0..14)
                .map(|index| { read(0x100 + index * 2, Width::Word, AccessKind::Fetch) })
                .collect::<Vec<_>>()
        );
        assert_eq!(bus.completed, bus.begins);
        assert_eq!(bus.bytes[0x300..0x304], [0; 4]);
    }
    receipt.finish("literal", 50);
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct WrappingBus {
    inner: TestBus,
    trace: Vec<Request>,
}

impl Bus for WrappingBus {
    type Error = TestError;

    fn binding(&self) -> u64 {
        self.inner.binding
    }

    fn begin(&mut self, mut request: Request) -> Reply<Self::Error> {
        self.trace.push(request);
        request.address = match request.address {
            0xffff_fffc => 0x100,
            0xffff_fffe => 0x102,
            0 => 0x104,
            0x100 => 0x106,
            _ => return Reply::Fault(TestError::OutsideMemory),
        };
        self.inner.begin(request)
    }

    fn poll(&mut self, _request: Request, _token: u64) -> Reply<Self::Error> {
        Reply::Fault(TestError::UnownedPoll)
    }
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn comparison_delay_slots_use_captured_target() {
    let mut receipt = Receipt::new();
    for base in FORMS {
        for t in 0..=1 {
            for branch in [0xa07e, 0x462b] {
                for alias in [false, true] {
                    let opcode = if alias && ORDERED.contains(&base) {
                        base | 0x110
                    } else {
                        representative(base)
                    };
                    let (mut cpu, mut bus) = setup(branch, 0x3f2 | t);
                    cpu.registers.r[0] = 0xffff_ff80;
                    cpu.registers.r[1] = 0xffff_ffff;
                    cpu.registers.r[2] = 1;
                    cpu.registers.r[6] = 0x200;
                    bus.put_word(0x102, opcode);
                    bus.put_word(0x200, 0x0009);
                    paired_step(&mut cpu, &mut bus, branch, 2);
                    assert_eq!(cpu.pending_branch(), Some(0x200));
                    cpu.registers.r[6] = 0x222;
                    let registers = expected(base, opcode, cpu.registers, 0x200);
                    paired_step(&mut cpu, &mut bus, opcode, 1);
                    assert_eq!(cpu.registers, registers);
                    assert_eq!(cpu.pending_branch(), None);
                    assert_eq!(cpu.instruction_minima(), 3);
                    assert_eq!(
                        bus.begins,
                        vec![
                            read(0x100, Width::Word, AccessKind::Fetch),
                            read(0x102, Width::Word, AccessKind::Fetch),
                        ]
                    );
                    assert_eq!(bus.completed, bus.begins);
                    receipt.record(opcode, &cpu);
                    paired_step(&mut cpu, &mut bus, 0x0009, 1);
                    let mut successor = registers;
                    successor.pc = 0x202;
                    assert_eq!(cpu.registers, successor);
                    assert_eq!(
                        bus.begins.last(),
                        Some(&read(0x200, Width::Word, AccessKind::Fetch))
                    );
                }
            }
            for branch in [false, true] {
                let opcode = representative(base);
                let (mut cpu, mut inner) = setup(0xa080, 0x3f2 | t);
                cpu.registers.pc = if branch { 0xffff_fffc } else { 0xffff_fffe };
                cpu.registers.r[0] = 0xffff_ff80;
                inner.put_word(0x102, opcode);
                inner.put_word(0x104, 0x0009);
                inner.put_word(0x106, 0x0009);
                let mut bus = WrappingBus {
                    inner,
                    trace: Vec::new(),
                };
                if branch {
                    instruction(&mut cpu, &mut bus, 0xa080, 2);
                    assert_eq!(cpu.pending_branch(), Some(0x100));
                }
                let target = if branch { 0x100 } else { 0 };
                let registers = expected(base, opcode, cpu.registers, target);
                let mut restored = roundtrip(&cpu);
                let mut restored_bus = bus.clone();
                instruction(&mut cpu, &mut bus, opcode, 1);
                instruction(&mut restored, &mut restored_bus, opcode, 1);
                assert_eq!(cpu, restored);
                assert_eq!(bus, restored_bus);
                assert_eq!(cpu.registers, registers);
                assert_eq!(cpu.pending_branch(), None);
                assert_eq!(cpu.instruction_minima(), if branch { 3 } else { 1 });
                let mut trace = Vec::new();
                if branch {
                    trace.push(read(0xffff_fffc, Width::Word, AccessKind::Fetch));
                }
                trace.push(read(0xffff_fffe, Width::Word, AccessKind::Fetch));
                assert_eq!(bus.trace, trace);
                assert_eq!(bus.inner.completed, bus.inner.begins);
                receipt.record(opcode, &cpu);
                instruction(&mut cpu, &mut bus, 0x0009, 1);
                assert_eq!(cpu.registers.pc, target + 2);
                assert_eq!(
                    bus.trace.last(),
                    Some(&read(target, Width::Word, AccessKind::Fetch))
                );
                roundtrip(&cpu);
            }
        }
    }
    receipt.finish("slot", 84);
}

fn assert_frozen(cpu: &mut Cpu, bus: &mut TestBus, initial: Registers, ticks: u64) {
    assert_eq!(cpu.registers, initial);
    assert_eq!(cpu.instruction_minima(), 0);
    assert_eq!(cpu.wait_ticks(), ticks);
    assert!(cpu.halted());
    assert!(bus.completed.is_empty());
    let snapshot = bus.clone();
    let mut restored = roundtrip(cpu);
    let mut restored_bus = bus.clone();
    assert_eq!(restored.step(&mut restored_bus), Err(Fault::Halted));
    assert_eq!(cpu.step(bus), Err(Fault::Halted));
    assert_eq!(*bus, snapshot);
    assert_eq!(restored_bus, snapshot);
    assert_eq!(*cpu, restored);
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn comparison_fetch_waits_faults_and_ownership_keep_commit_atomic() {
    let mut receipt = Receipt::new();
    let mut continuations = 0;
    let request = read(0x100, Width::Word, AccessKind::Fetch);
    for base in FORMS {
        for t in 0..=1 {
            let opcode = representative(base);
            let (mut cpu, mut bus) = setup(opcode, 0x3f2 | t);
            let initial = cpu.registers;
            let registers = expected(base, opcode, initial, 0x102);
            bus.wait = Some(Wait {
                begin: 1,
                polls: 2,
                ticks: 7,
            });
            let mut completed = None;
            for cut in 0..3 {
                assert_eq!(
                    cpu.step(&mut bus),
                    Ok(Step::Waiting {
                        request,
                        token: 0x8001
                    })
                );
                assert_eq!(cpu.registers, initial);
                assert_eq!(cpu.instruction_minima(), 0);
                assert_eq!(cpu.wait_ticks(), (cut + 1) * 7);
                assert!(bus.completed.is_empty());
                let mut restored = roundtrip(&cpu);
                let mut restored_bus = bus.clone();
                let mut original = cpu.clone();
                let mut original_bus = bus.clone();
                for _ in 0..2 - cut {
                    let reply = restored.step(&mut restored_bus);
                    assert_eq!(
                        reply,
                        Ok(Step::Waiting {
                            request,
                            token: 0x8001
                        })
                    );
                    assert_eq!(original.step(&mut original_bus), reply);
                    assert_eq!(restored.registers, initial);
                    assert_eq!(restored.instruction_minima(), 0);
                }
                instruction(&mut restored, &mut restored_bus, opcode, 1);
                instruction(&mut original, &mut original_bus, opcode, 1);
                assert_eq!(restored, original);
                assert_eq!(restored_bus, original_bus);
                assert_eq!(restored.registers, registers);
                assert_eq!(restored.wait_ticks(), 21);
                assert_eq!(restored.instruction_minima(), 1);
                assert_eq!(restored_bus.begins, vec![request]);
                assert_eq!(restored_bus.polls, vec![(request, 0x8001); 3]);
                assert_eq!(restored_bus.completed, vec![request]);
                if let Some((previous_cpu, previous_bus)) = &completed {
                    assert_eq!(&restored, previous_cpu);
                    assert_eq!(&restored_bus, previous_bus);
                }
                roundtrip(&restored);
                completed = Some((restored, restored_bus));
                continuations += 1;
            }
            instruction(&mut cpu, &mut bus, opcode, 1);
            let (completed_cpu, completed_bus) = completed.unwrap();
            assert_eq!(cpu, completed_cpu);
            assert_eq!(bus, completed_bus);
            receipt.record(opcode, &cpu);

            for poll in [false, true] {
                let (mut cpu, mut bus) = setup(opcode, 0x3f2 | t);
                let initial = cpu.registers;
                if poll {
                    bus.wait = Some(Wait {
                        begin: 1,
                        polls: 0,
                        ticks: 7,
                    });
                    bus.fail_poll = Some(1);
                    assert_eq!(
                        cpu.step(&mut bus),
                        Ok(Step::Waiting {
                            request,
                            token: 0x8001
                        })
                    );
                    cpu = roundtrip(&cpu);
                } else {
                    bus.fail_begin = Some(1);
                }
                assert_eq!(
                    cpu.step(&mut bus),
                    Err(Fault::Bus {
                        request,
                        source: TestError::Injected
                    })
                );
                assert_eq!(bus.begins, vec![request]);
                assert_eq!(bus.polls.len(), usize::from(poll));
                assert_frozen(&mut cpu, &mut bus, initial, if poll { 7 } else { 0 });
                receipt.record(opcode, &cpu);
            }

            let (mut cpu, mut bus) = setup(opcode, 0x3f2 | t);
            let initial = cpu.registers;
            bus.wait = Some(Wait {
                begin: 1,
                polls: 2,
                ticks: 7,
            });
            bus.change_token_poll = Some(1);
            assert_eq!(
                cpu.step(&mut bus),
                Ok(Step::Waiting {
                    request,
                    token: 0x8001
                })
            );
            cpu = roundtrip(&cpu);
            assert_eq!(
                cpu.step(&mut bus),
                Err(Fault::ChangedToken {
                    expected: 0x8001,
                    actual: 0x8002
                })
            );
            assert_eq!(bus.begins, vec![request]);
            assert_eq!(bus.polls, vec![(request, 0x8001)]);
            assert_frozen(&mut cpu, &mut bus, initial, 7);
            receipt.record(opcode, &cpu);

            let (mut cpu, mut bus) = setup(opcode, 0x3f2 | t);
            let initial = cpu.registers;
            bus.wait = Some(Wait {
                begin: 1,
                polls: 0,
                ticks: 7,
            });
            assert_eq!(
                cpu.step(&mut bus),
                Ok(Step::Waiting {
                    request,
                    token: 0x8001
                })
            );
            cpu = roundtrip(&cpu);
            let snapshot = cpu.clone();
            let mut wrong_bus = bus.clone();
            wrong_bus.binding += 1;
            let wrong_snapshot = wrong_bus.clone();
            assert_eq!(
                cpu.step(&mut wrong_bus),
                Err(Fault::BusBinding {
                    expected: bus.binding,
                    actual: wrong_bus.binding
                })
            );
            assert_eq!(cpu, snapshot);
            assert_eq!(wrong_bus, wrong_snapshot);
            assert_eq!(cpu.registers, initial);
            assert_eq!(cpu.instruction_minima(), 0);
            paired_step(&mut cpu, &mut bus, opcode, 1);
            assert_eq!(cpu.registers, expected(base, opcode, initial, 0x102));
            assert_eq!(cpu.wait_ticks(), 7);
            assert_eq!(bus.begins, vec![request]);
            assert_eq!(bus.polls, vec![(request, 0x8001)]);
            assert_eq!(bus.completed, vec![request]);
            receipt.record(opcode, &cpu);
        }
    }
    assert_eq!(continuations, 42);
    receipt.finish("atomic", 70);
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn seven_former_capability_halt_wire_shapes_reject_transactionally() {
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
    let mut receipt = Receipt::new();
    for base in FORMS {
        let opcode = representative(base);
        let mut former = bytes.clone();
        former[217..219].copy_from_slice(&opcode.to_le_bytes());
        let (mut target, target_bus) = setup(0x0009, 0x3f2);
        let original = target.clone();
        let original_bus = target_bus.clone();
        assert_eq!(target.decode_state(&former), Err(StateError::InvalidState));
        assert_eq!(target, original);
        assert_eq!(target_bus, original_bus);
        receipt.record(opcode, &target);
    }
    receipt.finish("former-wire", 7);
}
