use super::bus::{TestBus, TestError, Wait, read};
use super::*;
use crate::bus::{AccessKind, Bus, Reply, Request, Width};

thread_local! { static RECEIPT: std::cell::Cell<(u64,u64)> = const { std::cell::Cell::new((0xcbf29ce484222325,0)) }; }

fn setup(opcode: u16) -> (Cpu, TestBus) {
    let mut cpu = Cpu {
        registers: Registers {
            r: std::array::from_fn(|index| 0x1234_0000 + index as u32),
            pc: 0x100,
            sr: 0x3f1,
            gbr: 0x123,
            vbr: 0x80,
            mach: 0,
            macl: 2,
            pr: 0x456,
        },
        ..Cpu::default()
    };
    cpu.registers.r[3] = 0x200;
    cpu.registers.r[4] = 0x204;
    let mut bus = TestBus::default();
    bus.put_word(0x100, opcode);
    bus.put_long(0x200, u32::MAX);
    bus.put_long(0x204, 2);
    (cpu, bus)
}

fn checkpoint(cpu: &Cpu, bus: &TestBus) -> Cpu {
    let bytes = cpu.encode_state().unwrap();
    assert_eq!(&bytes[8..12], &[1, 0, 0, 0]);
    let mut copy = Cpu::default();
    copy.decode_state(&bytes).unwrap();
    assert_eq!(&copy, cpu);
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

fn finish<B: Bus>(cpu: &mut Cpu, bus: &mut B, opcode: u16)
where
    B::Error: std::fmt::Debug + PartialEq,
{
    assert_eq!(
        cpu.step(bus),
        Ok(Step::Instruction {
            opcode,
            minimum_cycles: 3
        })
    );
    assert!(!cpu.instruction_pending());
    assert!(!cpu.halted());
}

fn arithmetic_and_pairs() {
    for (high, low, left, right, result_high, result_low) in [
        (0xffff_ffff, 0xffff_ffff, 1, 1, 0, 0),
        (0, 0, 0x8000_0000, 0x8000_0000, 0x4000_0000, 0),
        (0, 0, 0x8000_0000, 0x7fff_ffff, 0xc000_0000, 0x8000_0000),
        (0, 0, 0xffff_ffff, 0xffff_ffff, 0, 1),
        (0x0123_4567, 0xffff_ffff, 1, 1, 0x0123_4568, 0),
        (0x89ab_cdef, 0, 0xffff_ffff, 1, 0x89ab_cdee, 0xffff_ffff),
        (
            0x8000_0000,
            0,
            0x8000_0000,
            0x7fff_ffff,
            0x4000_0000,
            0x8000_0000,
        ),
        (
            0x7fff_ffff,
            0xffff_ffff,
            0x7fff_ffff,
            0x7fff_ffff,
            0xbfff_ffff,
            0,
        ),
        (0xffff_ffff, 0, 0, 0x8000_0000, 0xffff_ffff, 0),
    ] {
        let (mut cpu, mut bus) = setup(0x034f);
        cpu.registers.mach = high;
        cpu.registers.macl = low;
        bus.put_long(0x200, left);
        bus.put_long(0x204, right);
        let mut expected = cpu.registers;
        expected.pc = 0x102;
        expected.r[3] = 0x204;
        expected.r[4] = 0x208;
        expected.mach = result_high;
        expected.macl = result_low;
        finish(&mut cpu, &mut bus, 0x034f);
        assert_eq!(cpu.registers, expected);
        checkpoint(&cpu, &bus);
    }
    for n in 0..16 {
        for m in 0..16 {
            let opcode = 0x000f | ((n as u16) << 8) | ((m as u16) << 4);
            let (mut cpu, mut bus) = setup(opcode);
            cpu.registers.r[n] = 0x200;
            if n != m {
                cpu.registers.r[m] = 0x204;
            }
            let mut expected = cpu.registers;
            expected.pc = 0x102;
            expected.mach = 0;
            expected.macl = 0;
            expected.r[n] = if n == m { 0x208 } else { 0x204 };
            if n != m {
                expected.r[m] = 0x208;
            }
            finish(&mut cpu, &mut bus, opcode);
            assert_eq!(cpu.registers, expected);
            assert_eq!(
                bus.begins,
                vec![
                    read(0x100, Width::Word, AccessKind::Fetch),
                    read(0x200, Width::Long, AccessKind::Data),
                    read(0x204, Width::Long, AccessKind::Data)
                ]
            );
            assert_eq!(bus.completed, bus.begins);
            checkpoint(&cpu, &bus);
        }
    }
    let (mut cpu, mut bus) = setup(0x034f);
    cpu.registers.r[4] = 0x200;
    cpu.registers.macl = 0;
    finish(&mut cpu, &mut bus, 0x034f);
    assert_eq!(cpu.registers.macl, 1);
    assert_eq!(cpu.registers.r[3], 0x204);
    assert_eq!(cpu.registers.r[4], 0x204);
    assert_eq!(bus.begins[1], bus.begins[2]);
    checkpoint(&cpu, &bus);
}

fn ownership() {
    for begin in 1..=3 {
        let (mut cpu, mut bus) = setup(0x034f);
        let initial = cpu.registers;
        bus.wait = Some(Wait {
            begin,
            polls: 1,
            ticks: 2,
        });
        assert!(matches!(cpu.step(&mut bus), Ok(Step::Waiting { .. })));
        assert_eq!(cpu.registers, initial);
        assert_eq!(cpu.begin_interrupt(&bus, Interrupt::Nmi), Ok(false));
        assert_eq!(cpu.begin_reset(ResetKind::Manual), Err(Fault::ResetBusy));
        let mut copy = checkpoint(&cpu, &bus);
        let mut copy_bus = bus.clone();
        for _ in 0..3 {
            let result = cpu.step(&mut bus);
            assert_eq!(copy.step(&mut copy_bus), result);
            assert_eq!(copy, cpu);
            assert_eq!(copy_bus, bus);
            checkpoint(&cpu, &bus);
            if matches!(result, Ok(Step::Instruction { .. })) {
                break;
            }
        }
        assert_eq!(cpu.registers.macl, 0);
        assert_eq!(cpu.wait_ticks(), 4);
        assert_eq!(bus.completed.len(), 3);
        for poll in [false, true] {
            let (mut cpu, mut bus) = setup(0x034f);
            let initial = cpu.registers;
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
            checkpoint(&cpu, &bus);
        }
    }
    for first in [true, false] {
        let (mut cpu, mut bus) = setup(0x034f);
        let address = if first {
            cpu.registers.r[3] = 0x201;
            0x201
        } else {
            cpu.registers.r[4] = 0x203;
            0x203
        };
        let initial = cpu.registers;
        assert_eq!(
            cpu.step(&mut bus),
            Err(Fault::AddressHandlingUnavailable(read(
                address,
                Width::Long,
                AccessKind::Data
            )))
        );
        assert_eq!(cpu.registers, initial);
        assert_eq!(bus.completed.len(), if first { 1 } else { 2 });
        checkpoint(&cpu, &bus);
    }
    let (mut cpu, mut bus) = setup(0x034f);
    bus.wait = Some(Wait {
        begin: 3,
        polls: 0,
        ticks: 1,
    });
    assert!(matches!(cpu.step(&mut bus), Ok(Step::Waiting { .. })));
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
    bus.binding = binding;
    finish(&mut cpu, &mut bus, 0x034f);
    assert_eq!(bus.completed.len(), 3);
    checkpoint(&cpu, &bus);
}

fn modes_and_codec() {
    for slot in [false, true] {
        let (mut cpu, mut bus) = setup(0x034f);
        cpu.registers.sr |= 2;
        if slot {
            bus.put_word(0x100, 0xa07e);
            bus.put_word(0x102, 0x034f);
            assert!(matches!(cpu.step(&mut bus), Ok(Step::Instruction { .. })));
        }
        let initial = cpu.registers;
        let minima = cpu.instruction_minima();
        assert_eq!(
            cpu.step(&mut bus),
            Err(Fault::UnsupportedInstruction {
                pc: initial.pc,
                opcode: 0x034f
            })
        );
        assert_eq!(cpu.registers, initial);
        assert_eq!(cpu.instruction_minima(), minima);
        assert!(
            bus.begins
                .iter()
                .all(|request| request.kind == AccessKind::Fetch)
        );
        let bytes = cpu.encode_state().unwrap();
        assert!(!bytes.windows(8).any(|part| part == b"SH2MEM01"));
        checkpoint(&cpu, &bus);
        if !slot {
            let mut former = bytes.clone();
            former[80..84].copy_from_slice(&0x3f1_u32.to_le_bytes());
            former[191..195].copy_from_slice(&0x3f1_u32.to_le_bytes());
            let before = cpu.clone();
            assert!(cpu.decode_state(&former).is_err());
            assert_eq!(cpu, before);
        }
    }
    let (mut cpu, mut bus) = setup(0x034f);
    bus.put_word(0x100, 0xa07e);
    bus.put_word(0x102, 0x034f);
    assert!(matches!(cpu.step(&mut bus), Ok(Step::Instruction { .. })));
    finish(&mut cpu, &mut bus, 0x034f);
    assert_eq!(cpu.registers.pc, 0x200);
    assert_eq!(cpu.registers.macl, 0);
    checkpoint(&cpu, &bus);
    let (mut cpu, mut bus) = setup(0x034f);
    bus.wait = Some(Wait {
        begin: 3,
        polls: 0,
        ticks: 1,
    });
    assert!(matches!(cpu.step(&mut bus), Ok(Step::Waiting { .. })));
    let bytes = cpu.encode_state().unwrap();
    let at = bytes
        .windows(8)
        .position(|part| part == b"SH2MEM01")
        .unwrap();
    let mut target = checkpoint(&cpu, &bus);
    let mut forged = bytes.clone();
    forged[at + 8] = 0;
    assert!(target.decode_state(&forged).is_err());
    assert_eq!(target, cpu);
    let mut forged = bytes.clone();
    forged[at + 13] = 1;
    forged.splice(at + 14..at + 14, 0_u32.to_le_bytes());
    assert_eq!(target.decode_state(&forged), Err(StateError::InvalidState));
    assert_eq!(target, cpu);
    for length in at..bytes.len() {
        assert!(target.decode_state(&bytes[..length]).is_err());
        assert_eq!(target, cpu);
    }
    let (mut cpu, mut bus) = setup(0x034f);
    let initial = cpu.registers;
    cpu.instruction_minima = u64::MAX;
    assert_eq!(cpu.step(&mut bus), Err(Fault::ClockOverflow));
    assert_eq!(cpu.registers, initial);
    assert_eq!(bus.completed.len(), 3);
    let mut copy = checkpoint(&cpu, &bus);
    let before = bus.clone();
    assert_eq!(copy.step(&mut bus), Err(Fault::Halted));
    assert_eq!(bus, before);
}

fn wrapping_pointer() {
    struct WrapBus(TestBus);
    impl Bus for WrapBus {
        type Error = TestError;
        fn binding(&self) -> u64 {
            self.0.binding
        }
        fn begin(&mut self, request: Request) -> Reply<TestError> {
            if request == read(0xffff_fffc, Width::Long, AccessKind::Data) {
                self.0.begins.push(request);
                self.0.completed.push(request);
                Reply::Ready(u32::MAX)
            } else {
                self.0.begin(request)
            }
        }
        fn poll(&mut self, request: Request, token: u64) -> Reply<TestError> {
            self.0.poll(request, token)
        }
    }
    let (mut cpu, mut bus) = setup(0x033f);
    cpu.registers.r[3] = 0xffff_fffc;
    cpu.registers.macl = 1;
    bus.put_long(0, 1);
    let mut bus = WrapBus(bus);
    finish(&mut cpu, &mut bus, 0x033f);
    assert_eq!(cpu.registers.r[3], 4);
    assert_eq!(cpu.registers.mach, 0);
    assert_eq!(cpu.registers.macl, 0);
    assert_eq!(
        bus.0.begins[1..],
        [
            read(0xffff_fffc, Width::Long, AccessKind::Data),
            read(0, Width::Long, AccessKind::Data)
        ]
    );
    checkpoint(&cpu, &bus.0);
}

pub(super) fn run() {
    RECEIPT.with(|slot| slot.set((0xcbf29ce484222325, 0)));
    arithmetic_and_pairs();
    ownership();
    modes_and_codec();
    wrapping_pointer();
    RECEIPT.with(|slot| {
        let (hash, count) = slot.get();
        #[cfg(not(target_arch = "wasm32"))]
        println!("SH2_428_MACLONG={hash:016x}/{count}");
        #[cfg(target_arch = "wasm32")]
        wasm_bindgen_test::console_log!("SH2_428_MACLONG={hash:016x}/{count}");
    });
}
