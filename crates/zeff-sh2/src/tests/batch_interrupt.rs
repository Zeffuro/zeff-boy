use super::bus::{TestBus, TestError, Wait, read, write};
use super::*;
use crate::bus::{AccessKind, Width};

#[derive(Clone, Debug, PartialEq, Eq)]
struct Owner {
    edges: u8,
    level: Option<Interrupt>,
    accepted: Vec<Interrupt>,
}

impl Owner {
    fn offer(&mut self, cpu: &mut Cpu, bus: &TestBus) -> bool {
        let event = if self.edges != 0 {
            Some(Interrupt::Nmi)
        } else {
            self.level
        };
        let Some(event) = event else {
            return false;
        };
        if !cpu.begin_interrupt(bus, event).unwrap() {
            return false;
        }
        self.accepted.push(event);
        if event == Interrupt::Nmi {
            self.edges -= 1;
        }
        true
    }
}

thread_local! { static RECEIPT: std::cell::Cell<(u64,u64)> = const { std::cell::Cell::new((0xcbf29ce484222325,0)) }; }

fn setup() -> (Cpu, TestBus) {
    let mut cpu = Cpu {
        registers: Registers {
            r: std::array::from_fn(|index| 0x1234_0000 + index as u32),
            pc: 0x100,
            sr: 0x303,
            gbr: 0x123,
            vbr: 0x80,
            mach: 0xaabb_ccdd,
            macl: 0x9876_5432,
            pr: 0x456,
        },
        ..Cpu::default()
    };
    cpu.registers.r[15] = 0x300;
    let mut bus = TestBus::default();
    bus.put_word(0x100, 0x0009);
    bus.put_word(0x102, 0x0009);
    bus.put_word(0x104, 0x0009);
    for vector in [6, 11, 64, 127] {
        bus.put_long(0x80 + vector * 4, 0x200);
    }
    (cpu, bus)
}

fn checkpoint(cpu: &Cpu, bus: &TestBus) -> Cpu {
    let bytes = cpu.encode_state().unwrap();
    assert_eq!(&bytes[8..12], &[1, 0, 0, 0]);
    assert_eq!(&bytes[bytes.len() - 9..bytes.len() - 1], b"SH2CTL01");
    let mut copy = Cpu::default();
    copy.decode_state(&bytes).unwrap();
    assert_eq!(copy, *cpu);
    assert_eq!(copy.encode_state().unwrap(), bytes);
    RECEIPT.with(|slot| {
        let (mut hash, count) = slot.get();
        for byte in bytes.iter().chain(&bus.bytes) {
            hash = (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3);
        }
        slot.set((hash, count + 1));
    });
    copy
}

fn finish(cpu: &mut Cpu, bus: &mut TestBus, event: Interrupt) {
    assert_eq!(
        cpu.step(bus),
        Ok(Step::Interrupt {
            interrupt: event,
            minimum_cycles: 9
        })
    );
    assert!(!cpu.instruction_pending());
    assert!(!cpu.halted());
    assert!(!cpu.interrupt_inhibited);
    checkpoint(cpu, bus);
}

fn entry_and_eligibility() {
    for event in [
        Interrupt::Nmi,
        Interrupt::Irq {
            level: 1,
            vector: 64,
        },
        Interrupt::Irq {
            level: 15,
            vector: 127,
        },
    ] {
        let (mut cpu, mut bus) = setup();
        if event == Interrupt::Nmi {
            cpu.registers.sr = 0x3f3;
        }
        let initial = cpu.registers;
        assert_eq!(cpu.begin_interrupt(&bus, event), Ok(true));
        assert_eq!(cpu.registers, initial);
        assert!(bus.begins.is_empty());
        assert_eq!(cpu.begin_interrupt(&bus, Interrupt::Nmi), Ok(false));
        assert_eq!(cpu.begin_reset(ResetKind::Manual), Err(Fault::ResetBusy));
        checkpoint(&cpu, &bus);
        finish(&mut cpu, &mut bus, event);
        let (level, vector) = match event {
            Interrupt::Nmi => (15, 11),
            Interrupt::Irq { level, vector } => (level, vector),
        };
        let mut expected = initial;
        expected.pc = 0x200;
        expected.r[15] = 0x2f8;
        expected.sr = (initial.sr & !0xf0) | (u32::from(level) << 4);
        assert_eq!(cpu.registers, expected);
        assert_eq!(cpu.instruction_minima(), 9);
        assert_eq!(
            bus.begins,
            vec![
                write(0x2fc, initial.sr, AccessKind::Stack),
                write(0x2f8, 0x100, AccessKind::Stack),
                read(
                    0x80 + u32::from(vector) * 4,
                    Width::Long,
                    AccessKind::Vector
                )
            ]
        );
        assert_eq!(bus.begins, bus.completed);
        assert_eq!(bus.long(0x2fc), initial.sr);
        assert_eq!(bus.long(0x2f8), initial.pc);
    }
    for mask in 0..16 {
        for level in 1..16 {
            let (mut cpu, bus) = setup();
            cpu.registers.sr = (cpu.registers.sr & !0xf0) | mask << 4;
            let before = cpu.clone();
            let result = cpu.begin_interrupt(&bus, Interrupt::Irq { level, vector: 64 });
            assert_eq!(result, Ok(u32::from(level) > mask));
            if u32::from(level) <= mask {
                assert_eq!(cpu, before);
            }
        }
    }
    let (mut cpu, bus) = setup();
    for event in [
        Interrupt::Irq {
            level: 0,
            vector: 64,
        },
        Interrupt::Irq {
            level: 16,
            vector: 64,
        },
        Interrupt::Irq {
            level: 1,
            vector: 128,
        },
    ] {
        let before = cpu.clone();
        assert_eq!(
            cpu.begin_interrupt(&bus, event),
            Err(Fault::InvalidInterrupt)
        );
        assert_eq!(cpu, before);
    }
    cpu.registers.sr |= 0x4000;
    let before = cpu.clone();
    assert_eq!(
        cpu.begin_interrupt(&bus, Interrupt::Nmi),
        Err(Fault::InvalidRegisters)
    );
    assert_eq!(cpu, before);
}

fn waits_faults_and_owner() {
    for begin in 1..=3 {
        let (mut cpu, mut bus) = setup();
        let initial = cpu.registers;
        let mut owner = Owner {
            edges: 2,
            level: None,
            accepted: Vec::new(),
        };
        assert!(owner.offer(&mut cpu, &bus));
        bus.wait = Some(Wait {
            begin,
            polls: 1,
            ticks: 2,
        });
        assert!(matches!(cpu.step(&mut bus), Ok(Step::Waiting { .. })));
        assert_eq!(cpu.registers, initial);
        let mut copy = checkpoint(&cpu, &bus);
        let mut copy_bus = bus.clone();
        let mut copy_owner = owner.clone();
        for _ in 0..3 {
            assert!(!owner.offer(&mut cpu, &bus));
            assert!(!copy_owner.offer(&mut copy, &copy_bus));
            let result = cpu.step(&mut bus);
            assert_eq!(copy.step(&mut copy_bus), result);
            assert_eq!(copy, cpu);
            assert_eq!(copy_bus, bus);
            assert_eq!(copy_owner, owner);
            checkpoint(&cpu, &bus);
            if matches!(result, Ok(Step::Interrupt { .. })) {
                break;
            }
        }
        assert_eq!(owner.accepted, vec![Interrupt::Nmi]);
        assert_eq!(owner.edges, 1);
        assert_eq!(bus.completed.len(), 3);
        assert_eq!(cpu.wait_ticks(), 4);
        assert!(owner.offer(&mut cpu, &bus));
        assert_eq!(owner.accepted.len(), 2);
        assert_eq!(owner.edges, 0);
        for poll in [false, true] {
            let (mut cpu, mut bus) = setup();
            let initial = cpu.registers;
            assert_eq!(cpu.begin_interrupt(&bus, Interrupt::Nmi), Ok(true));
            if poll {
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
            assert!(matches!(
                cpu.step(&mut bus),
                Err(Fault::Bus {
                    source: TestError::Injected,
                    ..
                })
            ));
            assert_eq!(cpu.registers, initial);
            assert_eq!(bus.completed.len(), begin - 1);
            let mut copy = checkpoint(&cpu, &bus);
            let before = bus.clone();
            assert_eq!(copy.step(&mut bus), Err(Fault::Halted));
            assert_eq!(
                copy.begin_interrupt(&bus, Interrupt::Nmi),
                Err(Fault::Halted)
            );
            assert_eq!(bus, before);
        }
    }
    let (mut cpu, mut bus) = setup();
    let mut owner = Owner {
        edges: 0,
        level: Some(Interrupt::Irq {
            level: 1,
            vector: 64,
        }),
        accepted: Vec::new(),
    };
    assert!(owner.offer(&mut cpu, &bus));
    finish(&mut cpu, &mut bus, owner.level.unwrap());
    assert!(owner.level.is_some());
    assert!(!owner.offer(&mut cpu, &bus));
    assert_eq!(owner.accepted.len(), 1);
    bus.put_word(0x200, 0x002b);
    bus.put_word(0x202, 0x0009);
    assert!(matches!(
        cpu.step(&mut bus),
        Ok(Step::Instruction { opcode: 0x002b, .. })
    ));
    assert!(!owner.offer(&mut cpu, &bus));
    let mut copy = checkpoint(&cpu, &bus);
    let mut copy_bus = bus.clone();
    let result = cpu.step(&mut bus);
    assert_eq!(copy.step(&mut copy_bus), result);
    assert_eq!(copy, cpu);
    assert_eq!(copy_bus, bus);
    assert_eq!(cpu.registers.pc, 0x100);
    assert_eq!(cpu.registers.sr, 0x303);
    assert_eq!(cpu.registers.r[15], 0x300);
    assert!(owner.offer(&mut cpu, &bus));
    assert_eq!(owner.accepted.len(), 2);
}

fn exclusions() {
    for opcode in [
        0x400e, 0x401e, 0x402e, 0x400a, 0x401a, 0x402a, 0x4007, 0x4017, 0x4027, 0x4006, 0x4016,
        0x4026, 0x0002, 0x0012, 0x0022, 0x000a, 0x001a, 0x002a, 0x4003, 0x4013, 0x4023, 0x4002,
        0x4012, 0x4022,
    ] {
        let (mut cpu, mut bus) = setup();
        cpu.registers.r[0] = 0x280;
        bus.put_long(0x280, 0x303);
        bus.put_word(0x100, opcode);
        assert!(matches!(cpu.step(&mut bus), Ok(Step::Instruction { .. })));
        assert!(cpu.interrupt_inhibited, "opcode={opcode:04x}");
        let mut copy = checkpoint(&cpu, &bus);
        let mut copy_bus = bus.clone();
        let before = cpu.clone();
        assert_eq!(cpu.begin_interrupt(&bus, Interrupt::Nmi), Ok(false));
        assert_eq!(cpu, before);
        assert_eq!(copy.begin_interrupt(&copy_bus, Interrupt::Nmi), Ok(false));
        assert!(matches!(
            cpu.step(&mut bus),
            Ok(Step::Instruction { opcode: 0x0009, .. })
        ));
        assert!(matches!(
            copy.step(&mut copy_bus),
            Ok(Step::Instruction { opcode: 0x0009, .. })
        ));
        assert_eq!(copy, cpu);
        assert_eq!(copy_bus, bus);
        assert_eq!(cpu.begin_interrupt(&bus, Interrupt::Nmi), Ok(true));
    }
    for (opcode, sr) in [(0x8f01, 0x303), (0x8d01, 0x302)] {
        let (mut cpu, mut bus) = setup();
        cpu.registers.sr = sr;
        bus.put_word(0x100, opcode);
        assert!(matches!(cpu.step(&mut bus), Ok(Step::Instruction { .. })));
        assert_eq!(cpu.pending_branch(), None);
        assert!(cpu.interrupt_inhibited);
        assert_eq!(cpu.begin_interrupt(&bus, Interrupt::Nmi), Ok(false));
        bus.wait = Some(Wait {
            begin: 2,
            polls: 0,
            ticks: 1,
        });
        assert!(matches!(cpu.step(&mut bus), Ok(Step::Waiting { .. })));
        assert_eq!(cpu.begin_interrupt(&bus, Interrupt::Nmi), Ok(false));
        assert!(matches!(
            cpu.step(&mut bus),
            Ok(Step::Instruction { opcode: 0x0009, .. })
        ));
        assert_eq!(cpu.begin_interrupt(&bus, Interrupt::Nmi), Ok(true));
    }
    let (mut cpu, mut bus) = setup();
    bus.put_word(0x100, 0xa07e);
    bus.put_word(0x102, 0x8d01);
    assert!(matches!(cpu.step(&mut bus), Ok(Step::Instruction { .. })));
    assert_eq!(cpu.begin_interrupt(&bus, Interrupt::Nmi), Ok(false));
    assert_eq!(
        cpu.step(&mut bus),
        Ok(Step::Exception {
            opcode: 0x8d01,
            vector: 6
        })
    );
    assert!(!cpu.interrupt_inhibited);
    assert_eq!(cpu.begin_interrupt(&bus, Interrupt::Nmi), Ok(true));
}

fn binding_overflow_and_codec() {
    let (mut cpu, mut bus) = setup();
    assert_eq!(cpu.begin_interrupt(&bus, Interrupt::Nmi), Ok(true));
    let binding = bus.binding;
    bus.binding += 1;
    let before = bus.clone();
    assert_eq!(
        cpu.step(&mut bus),
        Err(Fault::BusBinding {
            expected: binding,
            actual: binding + 1
        })
    );
    assert_eq!(bus, before);
    assert_eq!(cpu.begin_reset(ResetKind::Manual), Err(Fault::ResetBusy));
    bus.binding = binding;
    finish(&mut cpu, &mut bus, Interrupt::Nmi);
    let (mut cpu, mut bus) = setup();
    cpu.instruction_minima = u64::MAX;
    let initial = cpu.registers;
    assert_eq!(cpu.begin_interrupt(&bus, Interrupt::Nmi), Ok(true));
    assert_eq!(cpu.step(&mut bus), Err(Fault::ClockOverflow));
    assert_eq!(cpu.registers, initial);
    assert_eq!(bus.completed.len(), 3);
    checkpoint(&cpu, &bus);
    cpu.begin_reset(ResetKind::Manual).unwrap();
    assert!(matches!(
        cpu.step(&mut bus),
        Ok(Step::Reset(ResetKind::Manual))
    ));
    assert!(!cpu.interrupt_inhibited);

    let (mut cpu, bus) = setup();
    assert_eq!(
        cpu.begin_interrupt(
            &bus,
            Interrupt::Irq {
                level: 1,
                vector: 64
            }
        ),
        Ok(true)
    );
    let bytes = cpu.encode_state().unwrap();
    let mut target = checkpoint(&cpu, &bus);
    for (offset, value) in [(bytes.len() - 9, 0), (80, 0xf3)] {
        let mut forged = bytes.clone();
        forged[offset] = value;
        let before = target.clone();
        assert!(target.decode_state(&forged).is_err());
        assert_eq!(target, before);
    }
    for (offset, value) in [
        (215, 9),
        (216, 0),
        (216, 16),
        (217, 128),
        (bytes.len() - 1, 1),
        (bytes.len() - 1, 2),
    ] {
        let mut forged = bytes.clone();
        forged[offset] = value;
        let before = target.clone();
        assert!(target.decode_state(&forged).is_err());
        assert_eq!(target, before);
    }
    for length in 0..bytes.len() {
        let before = target.clone();
        assert!(target.decode_state(&bytes[..length]).is_err());
        assert_eq!(target, before);
    }
    let (idle, bus) = setup();
    let bytes = idle.encode_state().unwrap();
    let before = target.clone();
    assert!(target.decode_state(&bytes[..bytes.len() - 9]).is_err());
    assert_eq!(target, before);
    checkpoint(&idle, &bus);
}

pub(super) fn run() {
    RECEIPT.with(|slot| slot.set((0xcbf29ce484222325, 0)));
    entry_and_eligibility();
    waits_faults_and_owner();
    exclusions();
    binding_overflow_and_codec();
    RECEIPT.with(|slot| {
        let (hash, count) = slot.get();
        #[cfg(not(target_arch = "wasm32"))]
        println!("SH2_426_INTERRUPT={hash:016x}/{count}");
        #[cfg(target_arch = "wasm32")]
        wasm_bindgen_test::console_log!("SH2_426_INTERRUPT={hash:016x}/{count}");
    });
}
