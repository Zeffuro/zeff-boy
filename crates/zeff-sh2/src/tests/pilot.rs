use super::bus::{TestBus, TestError, Wait, read, write};
use super::*;
use crate::bus::{AccessKind, Bus, Reply, Width};

fn fixture() -> TestBus {
    let mut bus = TestBus::default();
    bus.put_long(0, 0x100);
    bus.put_long(4, 0x300);
    bus.put_long(8, 0x100);
    bus.put_long(12, 0x300);
    bus.put_long(0x80, 0x180);
    for (address, opcode) in [
        (0x100, 0xe005),
        (0x102, 0xe101),
        (0x104, 0x301c),
        (0x106, 0xa001),
        (0x108, 0x7002),
        (0x10a, 0xe07f),
        (0x10c, 0xc320),
        (0x10e, 0xe240),
        (0x110, 0x2202),
        (0x180, 0x7004),
        (0x182, 0x002b),
        (0x184, 0x7102),
    ] {
        bus.put_word(address, opcode);
    }
    bus
}

fn expected() -> Vec<crate::bus::Request> {
    use AccessKind::{Data, Fetch, ResetVector, Stack, Vector};
    use Width::{Long, Word};
    vec![
        read(0, Long, ResetVector),
        read(4, Long, ResetVector),
        read(0x100, Word, Fetch),
        read(0x102, Word, Fetch),
        read(0x104, Word, Fetch),
        read(0x106, Word, Fetch),
        read(0x108, Word, Fetch),
        read(0x10c, Word, Fetch),
        write(0x2fc, 0xf0, Stack),
        write(0x2f8, 0x10e, Stack),
        read(0x80, Long, Vector),
        read(0x180, Word, Fetch),
        read(0x182, Word, Fetch),
        read(0x2f8, Long, Stack),
        read(0x2fc, Long, Stack),
        read(0x184, Word, Fetch),
        read(0x10e, Word, Fetch),
        read(0x110, Word, Fetch),
        write(0x40, 12, Data),
    ]
}

fn finish_step(cpu: &mut Cpu, bus: &mut TestBus) -> Step {
    for _ in 0..32 {
        let registers = cpu.registers;
        match cpu.step(bus).unwrap() {
            Step::Waiting { request, token } => {
                assert_eq!(cpu.registers, registers);
                assert_eq!(
                    bus.pending.map(|entry| (entry.0, entry.1)),
                    Some((request, token))
                );
                let bytes = cpu.encode_state().unwrap();
                let mut restored = Cpu::default();
                restored.decode_state(&bytes).unwrap();
                assert_eq!(&restored, cpu);
                *cpu = restored;
                *bus = bus.clone();
            }
            result => return result,
        }
    }
    panic!("step did not complete");
}

fn run(cpu: &mut Cpu, bus: &mut TestBus) {
    cpu.begin_reset(ResetKind::PowerOn).unwrap();
    assert_eq!(finish_step(cpu, bus), Step::Reset(ResetKind::PowerOn));
    for opcode in [
        0xe005, 0xe101, 0x301c, 0xa001, 0x7002, 0xc320, 0x7004, 0x002b, 0x7102, 0xe240, 0x2202,
    ] {
        let result = finish_step(cpu, bus);
        if opcode == 0xc320 {
            assert_eq!(
                result,
                Step::Exception {
                    opcode,
                    vector: 0x20
                }
            );
        } else {
            assert!(matches!(result, Step::Instruction { opcode: got, .. } if got == opcode));
        }
    }
}

fn assert_endpoint(cpu: &Cpu, bus: &TestBus) {
    let mut registers = Registers::default();
    registers.r[0] = 12;
    registers.r[1] = 3;
    registers.r[2] = 0x40;
    registers.r[15] = 0x300;
    registers.pc = 0x112;
    registers.sr = 0xf0;
    assert_eq!(cpu.registers, registers);
    assert_eq!(cpu.pending_branch(), None);
    assert!(!cpu.halted());
    assert!(!cpu.instruction_pending());
    assert_eq!(bus.long(0x40), 12);
    assert_eq!(bus.long(0x2f8), 0x10e);
    assert_eq!(bus.long(0x2fc), 0xf0);
    assert_eq!(bus.begins, expected());
    assert_eq!(bus.completed, expected());
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn reset_branch_slot_trap_return_signature_has_literal_bus_trace() {
    let mut cpu = Cpu::default();
    let mut bus = fixture();
    run(&mut cpu, &mut bus);
    assert_endpoint(&cpu, &bus);
    assert_eq!(cpu.wait_ticks(), 0);
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn every_pilot_transfer_can_wait_without_reissuing_or_early_publication() {
    for begin in 1..=expected().len() {
        let mut cpu = Cpu::default();
        let mut bus = fixture();
        bus.wait = Some(Wait {
            begin,
            polls: 2,
            ticks: 7,
        });
        run(&mut cpu, &mut bus);
        assert_endpoint(&cpu, &bus);
        assert_eq!(cpu.wait_ticks(), 21);
        assert_eq!(bus.polls.len(), 3);
        let owned = expected()[begin - 1];
        assert!(
            bus.polls
                .iter()
                .all(|&(request, token)| request == owned && token == 0x8000 + begin as u64)
        );
        assert_eq!(bus.pending, None);
    }
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn manual_reset_uses_eight_twelve_and_retains_undefined_registers() {
    let seed = Registers {
        r: core::array::from_fn(|i| 0x1234_0000 + i as u32),
        pc: 0x200,
        sr: 0x303,
        gbr: 0x444,
        vbr: 0x888,
        mach: 0x111,
        macl: 0x222,
        pr: 0x333,
    };
    for kind in [ResetKind::Manual, ResetKind::PowerOn] {
        let mut cpu = Cpu {
            registers: seed,
            ..Cpu::default()
        };
        let mut bus = fixture();
        cpu.begin_reset(kind).unwrap();
        assert_eq!(finish_step(&mut cpu, &mut bus), Step::Reset(kind));
        let mut expected = if kind == ResetKind::Manual {
            seed
        } else {
            Registers::default()
        };
        expected.pc = 0x100;
        expected.r[15] = 0x300;
        expected.vbr = 0;
        expected.sr = if kind == ResetKind::Manual {
            0x3f3
        } else {
            0xf0
        };
        assert_eq!(cpu.registers, expected);
        let offset = if kind == ResetKind::Manual { 8 } else { 0 };
        assert_eq!(
            bus.begins,
            vec![
                read(offset, Width::Long, AccessKind::ResetVector),
                read(offset + 4, Width::Long, AccessKind::ResetVector),
            ]
        );
    }
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn test_bus_owns_pending_big_endian_write_until_ready() {
    let mut bus = TestBus {
        wait: Some(Wait {
            begin: 1,
            polls: 1,
            ticks: 3,
        }),
        ..TestBus::default()
    };
    let request = write(0x20, 0x1234_abcd, AccessKind::Data);
    let Reply::Pending { token, .. } = bus.begin(request) else {
        panic!("expected pending")
    };
    assert_eq!(bus.long(0x20), 0);
    let mut restored = bus.clone();
    assert_eq!(
        restored.poll(request, token + 1),
        Reply::Fault(TestError::UnownedPoll)
    );
    assert_eq!(restored.long(0x20), 0);
    assert!(matches!(bus.poll(request, token), Reply::Pending { .. }));
    assert_eq!(bus.long(0x20), 0);
    assert_eq!(bus.poll(request, token), Reply::Ready(0));
    assert_eq!(&bus.bytes[0x20..0x24], &[0x12, 0x34, 0xab, 0xcd]);
    assert_eq!(
        bus.poll(request, token),
        Reply::Fault(TestError::UnownedPoll)
    );
    assert_eq!(bus.completed, vec![request]);
    assert_eq!(
        bus.begin(read(0x20, Width::Byte, AccessKind::Data)),
        Reply::Ready(0x12)
    );
    assert_eq!(
        bus.begin(read(0x22, Width::Word, AccessKind::Data)),
        Reply::Ready(0xabcd)
    );
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn partial_trap_host_fault_keeps_published_stack_but_stages_registers() {
    let mut cpu = Cpu::default();
    let mut bus = fixture();
    cpu.begin_reset(ResetKind::PowerOn).unwrap();
    finish_step(&mut cpu, &mut bus);
    for _ in 0..5 {
        finish_step(&mut cpu, &mut bus);
    }
    let registers = cpu.registers;
    assert_eq!(registers.pc, 0x10c);
    bus.fail_begin = Some(10);
    assert_eq!(
        cpu.step(&mut bus),
        Err(Fault::Bus {
            request: write(0x2f8, 0x10e, AccessKind::Stack),
            source: TestError::Injected,
        })
    );
    assert_eq!(cpu.registers, registers);
    assert_eq!(bus.long(0x2fc), 0xf0);
    assert_eq!(bus.long(0x2f8), 0);
    assert!(cpu.halted());
    let snapshot = bus.clone();
    assert_eq!(cpu.step(&mut bus), Err(Fault::Halted));
    assert_eq!(bus, snapshot);
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn pending_bus_binding_token_and_host_fault_preserve_ownership() {
    for changed_token in [false, true] {
        let mut cpu = Cpu::default();
        let mut bus = fixture();
        bus.wait = Some(Wait {
            begin: 1,
            polls: 1,
            ticks: 5,
        });
        cpu.begin_reset(ResetKind::PowerOn).unwrap();
        let first = cpu.step(&mut bus).unwrap();
        let Step::Waiting { request, token } = first else {
            panic!("expected pending")
        };
        let registers = cpu.registers;
        assert_eq!(cpu.begin_reset(ResetKind::Manual), Err(Fault::ResetBusy));
        bus.binding += 1;
        assert_eq!(
            cpu.step(&mut bus),
            Err(Fault::BusBinding {
                expected: 0x5102,
                actual: 0x5103
            })
        );
        assert!(bus.polls.is_empty());
        assert_eq!(cpu.registers, registers);
        bus.binding -= 1;
        if changed_token {
            bus.change_token_poll = Some(1);
            assert_eq!(
                cpu.step(&mut bus),
                Err(Fault::ChangedToken {
                    expected: token,
                    actual: token + 1
                })
            );
        } else {
            bus.fail_poll = Some(1);
            assert_eq!(
                cpu.step(&mut bus),
                Err(Fault::Bus {
                    request,
                    source: TestError::Injected
                })
            );
        }
        assert_eq!(cpu.registers, registers);
        assert!(cpu.halted());
        assert_eq!(bus.begins, vec![request]);
        assert_eq!(bus.polls, vec![(request, token)]);
        assert!(bus.completed.is_empty());
        let snapshot = bus.clone();
        assert_eq!(cpu.step(&mut bus), Err(Fault::Halted));
        assert_eq!(bus, snapshot);
    }
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn misaligned_fetch_and_valid_unimplemented_opcode_halt_without_false_guest_handling() {
    let mut cpu = Cpu::default();
    cpu.registers.pc = 0x101;
    let mut bus = fixture();
    let registers = cpu.registers;
    assert_eq!(
        cpu.step(&mut bus),
        Err(Fault::AddressHandlingUnavailable(read(
            0x101,
            Width::Word,
            AccessKind::Fetch
        )))
    );
    assert!(bus.begins.is_empty());
    assert_eq!(cpu.registers, registers);
    assert!(cpu.halted());
    assert_eq!(cpu.step(&mut bus), Err(Fault::Halted));

    let mut cpu = Cpu::default();
    cpu.registers.pc = 0x100;
    cpu.registers.sr |= 2;
    bus.put_word(0x100, 0x000f);
    let registers = cpu.registers;
    assert_eq!(
        cpu.step(&mut bus),
        Err(Fault::UnsupportedInstruction {
            pc: 0x100,
            opcode: 0x000f
        })
    );
    assert_eq!(cpu.registers, registers);
    assert_eq!(
        bus.begins,
        vec![read(0x100, Width::Word, AccessKind::Fetch)]
    );
    assert!(cpu.halted());
    assert_eq!(cpu.step(&mut bus), Err(Fault::Halted));
}
