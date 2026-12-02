use super::bus::{TestBus, Wait};
use super::*;
use crate::bus::{Bus, Reply, Request, SleepMode};

#[derive(Clone, Debug, PartialEq, Eq)]
struct PowerBus {
    bus: TestBus,
    mode: SleepMode,
}

impl Bus for PowerBus {
    type Error = super::bus::TestError;
    fn binding(&self) -> u64 {
        self.bus.binding
    }
    fn sleep_mode(&self) -> SleepMode {
        self.mode
    }
    fn begin(&mut self, request: Request) -> Reply<Self::Error> {
        self.bus.begin(request)
    }
    fn poll(&mut self, request: Request, token: u64) -> Reply<Self::Error> {
        self.bus.poll(request, token)
    }
}

thread_local! { static RECEIPT: std::cell::Cell<(u64,u64)> = const { std::cell::Cell::new((0xcbf29ce484222325,0)) }; }

fn setup() -> (Cpu, PowerBus) {
    let mut cpu = Cpu {
        registers: Registers {
            r: std::array::from_fn(|index| 0x1234_0000 + index as u32),
            pc: 0x100,
            sr: 0x313,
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
    for (address, opcode) in [
        (0x100, 0x001b),
        (0x102, 0x0009),
        (0x104, 0x0009),
        (0x200, 0x002b),
        (0x202, 0x0009),
    ] {
        bus.put_word(address, opcode);
    }
    bus.put_long(0x80 + 11 * 4, 0x200);
    bus.put_long(0x80 + 64 * 4, 0x200);
    bus.put_long(8, 0x100);
    bus.put_long(12, 0x300);
    (
        cpu,
        PowerBus {
            bus,
            mode: SleepMode::Normal,
        },
    )
}

fn checkpoint(cpu: &Cpu, bus: &PowerBus) -> Cpu {
    let bytes = cpu.encode_state().unwrap();
    assert_eq!(&bytes[8..12], &[1, 0, 0, 0]);
    let mut copy = Cpu::default();
    copy.decode_state(&bytes).unwrap();
    assert_eq!(&copy, cpu);
    assert_eq!(copy.encode_state().unwrap(), bytes);
    RECEIPT.with(|slot| {
        let (mut hash, count) = slot.get();
        for byte in bytes.iter().chain(&bus.bus.bytes) {
            hash = (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3);
        }
        slot.set((hash, count + 1));
    });
    copy
}

fn enter(cpu: &mut Cpu, bus: &mut PowerBus) {
    assert_eq!(
        cpu.step(bus),
        Ok(Step::Instruction {
            opcode: 0x001b,
            minimum_cycles: 3
        })
    );
    assert!(cpu.sleeping());
    assert!(!cpu.halted());
    assert!(!cpu.instruction_pending());
    assert!(!cpu.interrupt_inhibited);
    checkpoint(cpu, bus);
}

fn idle_and_fetch_wait() {
    let (mut cpu, mut bus) = setup();
    let mut expected = cpu.registers;
    expected.pc = 0x102;
    enter(&mut cpu, &mut bus);
    assert_eq!(cpu.registers, expected);
    assert_eq!(cpu.instruction_minima(), 3);
    assert_eq!(cpu.wait_ticks(), 0);
    let before = cpu.clone();
    let bus_before = bus.clone();
    assert_eq!(
        cpu.begin_interrupt(
            &bus,
            Interrupt::Irq {
                level: 0,
                vector: 64
            }
        ),
        Err(Fault::InvalidInterrupt)
    );
    assert_eq!(cpu, before);
    assert_eq!(bus, bus_before);
    cpu.registers.sr |= 0x4000;
    let invalid = cpu.clone();
    assert_eq!(
        cpu.begin_interrupt(&bus, Interrupt::Nmi),
        Err(Fault::InvalidRegisters)
    );
    assert_eq!(cpu.step(&mut bus), Err(Fault::InvalidRegisters));
    assert_eq!(cpu, invalid);
    assert_eq!(bus, bus_before);
    cpu.registers.sr = before.registers.sr;
    assert_eq!(cpu, before);
    bus.mode = SleepMode::Standby;
    for _ in 0..4 {
        let before = cpu.clone();
        let bus_before = bus.clone();
        assert_eq!(cpu.step(&mut bus), Ok(Step::Sleeping));
        assert_eq!(cpu, before);
        assert_eq!(bus, bus_before);
        assert_eq!(
            cpu.begin_interrupt(
                &bus,
                Interrupt::Irq {
                    level: 1,
                    vector: 64
                }
            ),
            Ok(false)
        );
        assert_eq!(cpu, before);
    }
    let (mut cpu, mut bus) = setup();
    bus.bus.wait = Some(Wait {
        begin: 1,
        polls: 1,
        ticks: 2,
    });
    assert!(matches!(cpu.step(&mut bus), Ok(Step::Waiting { .. })));
    assert!(!cpu.sleeping());
    let mut copy = checkpoint(&cpu, &bus);
    let mut copy_bus = bus.clone();
    for _ in 0..3 {
        let result = cpu.step(&mut bus);
        assert_eq!(copy.step(&mut copy_bus), result);
        assert_eq!(copy, cpu);
        assert_eq!(copy_bus, bus);
        if matches!(result, Ok(Step::Instruction { .. })) {
            break;
        }
    }
    assert!(cpu.sleeping());
    assert_eq!(cpu.wait_ticks(), 4);
    assert_eq!(bus.bus.begins.len(), 1);
    assert_eq!(bus.bus.completed.len(), 1);
    checkpoint(&cpu, &bus);
}

fn wake_and_return() {
    for event in [
        Interrupt::Nmi,
        Interrupt::Irq {
            level: 2,
            vector: 64,
        },
    ] {
        let (mut cpu, mut bus) = setup();
        enter(&mut cpu, &mut bus);
        let asleep = cpu.clone();
        bus.bus.wait = Some(Wait {
            begin: 3,
            polls: 0,
            ticks: 2,
        });
        assert_eq!(cpu.begin_interrupt(&bus, event), Ok(true));
        let mut prebus = checkpoint(&cpu, &bus);
        let mut prebus_bus = bus.clone();
        assert!(!cpu.sleeping());
        assert_eq!(cpu.registers, asleep.registers);
        assert_eq!(cpu.begin_interrupt(&bus, Interrupt::Nmi), Ok(false));
        let result = cpu.step(&mut bus);
        assert!(matches!(result, Ok(Step::Waiting { .. })));
        assert_eq!(prebus.step(&mut prebus_bus), result);
        assert_eq!(prebus, cpu);
        assert_eq!(prebus_bus, bus);
        let mut copy = checkpoint(&cpu, &bus);
        let mut copy_bus = bus.clone();
        let result = cpu.step(&mut bus);
        assert_eq!(
            result,
            Ok(Step::Interrupt {
                interrupt: event,
                minimum_cycles: 9
            })
        );
        assert_eq!(copy.step(&mut copy_bus), result);
        assert_eq!(copy, cpu);
        assert_eq!(copy_bus, bus);
        assert_eq!(bus.bus.long(0x2f8), 0x102);
        assert_eq!(bus.bus.long(0x2fc), 0x313);
        assert!(matches!(
            cpu.step(&mut bus),
            Ok(Step::Instruction { opcode: 0x002b, .. })
        ));
        assert_eq!(cpu.begin_interrupt(&bus, Interrupt::Nmi), Ok(false));
        assert!(matches!(
            cpu.step(&mut bus),
            Ok(Step::Instruction { opcode: 0x0009, .. })
        ));
        assert_eq!(cpu.registers, asleep.registers);
        assert!(!cpu.sleeping());
        assert!(matches!(
            cpu.step(&mut bus),
            Ok(Step::Instruction { opcode: 0x0009, .. })
        ));
        assert_eq!(cpu.registers.pc, 0x104);
        assert_eq!(
            bus.bus
                .begins
                .iter()
                .filter(|request| request.address == 0x100)
                .count(),
            1
        );
        checkpoint(&cpu, &bus);
    }
    for (opcode, sr) in [(0x400e, 0x313), (0x8f01, 0x313), (0x8d01, 0x312)] {
        let (mut cpu, mut bus) = setup();
        cpu.registers.sr = sr;
        cpu.registers.r[0] = 0x313;
        bus.bus.put_word(0x100, opcode);
        bus.bus.put_word(0x102, 0x001b);
        assert!(matches!(cpu.step(&mut bus), Ok(Step::Instruction { .. })));
        assert_eq!(cpu.pending_branch(), None);
        assert!(cpu.interrupt_inhibited);
        assert_eq!(cpu.begin_interrupt(&bus, Interrupt::Nmi), Ok(false));
        enter(&mut cpu, &mut bus);
        assert_eq!(cpu.registers.pc, 0x104);
        assert_eq!(cpu.begin_interrupt(&bus, Interrupt::Nmi), Ok(true));
    }
}

fn binding_and_reset() {
    let (mut cpu, mut bus) = setup();
    enter(&mut cpu, &mut bus);
    let binding = bus.bus.binding;
    bus.bus.binding += 1;
    let before = cpu.clone();
    let bus_before = bus.clone();
    assert_eq!(
        cpu.step(&mut bus),
        Err(Fault::BusBinding {
            expected: binding,
            actual: binding + 1
        })
    );
    assert_eq!(
        cpu.begin_interrupt(&bus, Interrupt::Nmi),
        Err(Fault::BusBinding {
            expected: binding,
            actual: binding + 1
        })
    );
    assert_eq!(cpu, before);
    assert_eq!(bus, bus_before);
    bus.bus.binding = binding;
    cpu.begin_reset(ResetKind::Manual).unwrap();
    assert!(!cpu.sleeping());
    let mut copy = checkpoint(&cpu, &bus);
    bus.bus.binding += 1;
    let before = cpu.clone();
    let bus_before = bus.clone();
    assert_eq!(
        cpu.step(&mut bus),
        Err(Fault::BusBinding {
            expected: binding,
            actual: binding + 1
        })
    );
    assert_eq!(cpu, before);
    assert_eq!(bus, bus_before);
    assert_eq!(cpu.begin_reset(ResetKind::Manual), Err(Fault::ResetBusy));
    bus.bus.binding = binding;
    bus.bus.wait = Some(Wait {
        begin: 2,
        polls: 0,
        ticks: 1,
    });
    let mut copy_bus = bus.clone();
    assert_eq!(copy.step(&mut copy_bus), cpu.step(&mut bus));
    assert_eq!(copy, cpu);
    assert_eq!(copy_bus, bus);
    copy = checkpoint(&cpu, &bus);
    assert_eq!(copy.step(&mut copy_bus), cpu.step(&mut bus));
    assert_eq!(copy, cpu);
    assert_eq!(copy_bus, bus);
    assert_eq!(cpu.registers.pc, 0x100);
    assert!(!cpu.sleeping());
}

fn unsupported_and_overflow() {
    for mode in [SleepMode::Unavailable, SleepMode::Standby] {
        let (mut cpu, mut bus) = setup();
        bus.mode = mode;
        let initial = cpu.registers;
        assert_eq!(
            cpu.step(&mut bus),
            Err(Fault::SleepHandlingUnavailable {
                pc: 0x100,
                mode,
                delay_slot: false
            })
        );
        assert_eq!(cpu.registers, initial);
        assert_eq!(cpu.instruction_minima(), 0);
        assert!(!cpu.sleeping());
        assert_eq!(bus.bus.begins.len(), 1);
        checkpoint(&cpu, &bus);
        let bytes = cpu.encode_state().unwrap();
        let mut former = bytes.clone();
        former[123 + 64..123 + 68].copy_from_slice(&0x100_u32.to_le_bytes());
        let before = cpu.clone();
        assert!(cpu.decode_state(&former).is_err());
        assert_eq!(cpu, before);
    }
    let (mut cpu, mut bus) = setup();
    assert!(matches!(
        cpu.step(&mut bus.bus),
        Err(Fault::SleepHandlingUnavailable {
            mode: SleepMode::Unavailable,
            ..
        })
    ));
    let (mut cpu, mut bus) = setup();
    bus.bus.put_word(0x100, 0xa07e);
    bus.bus.put_word(0x102, 0x001b);
    assert!(matches!(cpu.step(&mut bus), Ok(Step::Instruction { .. })));
    let initial = cpu.registers;
    assert_eq!(
        cpu.step(&mut bus),
        Err(Fault::SleepHandlingUnavailable {
            pc: 0x102,
            mode: SleepMode::Normal,
            delay_slot: true
        })
    );
    assert_eq!(cpu.registers, initial);
    assert_eq!(cpu.pending_branch(), Some(0x200));
    assert_eq!(cpu.instruction_minima(), 2);
    assert!(!cpu.sleeping());
    checkpoint(&cpu, &bus);
    let (mut cpu, mut bus) = setup();
    let initial = cpu.registers;
    cpu.instruction_minima = u64::MAX;
    assert_eq!(cpu.step(&mut bus), Err(Fault::ClockOverflow));
    assert_eq!(cpu.registers, initial);
    assert!(!cpu.sleeping());
    checkpoint(&cpu, &bus);
}

fn codec() {
    let (mut cpu, mut bus) = setup();
    let awake = cpu.encode_state().unwrap();
    assert_eq!(&awake[awake.len() - 9..awake.len() - 1], b"SH2CTL01");
    assert_eq!(awake[awake.len() - 1], 0);
    enter(&mut cpu, &mut bus);
    let bytes = cpu.encode_state().unwrap();
    let at = bytes.len() - 17;
    assert_eq!(&bytes[at..at + 8], b"SH2CTL01");
    assert_eq!(bytes[at + 8], 2);
    assert_eq!(
        u64::from_le_bytes(bytes[at + 9..].try_into().unwrap()),
        bus.bus.binding
    );
    for length in at..bytes.len() {
        let before = cpu.clone();
        assert!(cpu.decode_state(&bytes[..length]).is_err());
        assert_eq!(cpu, before);
    }
    for (offset, value) in [(at, 0), (at + 8, 3), (at + 8, 4), (105, 1)] {
        let mut forged = bytes.clone();
        forged[offset] = value;
        let before = cpu.clone();
        assert!(cpu.decode_state(&forged).is_err());
        assert_eq!(cpu, before);
    }
    let mut forged = bytes.clone();
    forged[104] = 1;
    forged.splice(105..105, 0x200_u32.to_le_bytes());
    let before = cpu.clone();
    assert!(cpu.decode_state(&forged).is_err());
    assert_eq!(cpu, before);
    let mut forged = bytes.clone();
    forged.push(0);
    assert_eq!(cpu.decode_state(&forged), Err(StateError::TrailingBytes));
    assert_eq!(cpu, before);
    cpu.begin_interrupt(&bus, Interrupt::Nmi).unwrap();
    let mut forged = cpu.encode_state().unwrap();
    let last = forged.len() - 1;
    forged[last] = 2;
    forged.extend_from_slice(&bus.bus.binding.to_le_bytes());
    let before = cpu.clone();
    assert_eq!(cpu.decode_state(&forged), Err(StateError::InvalidState));
    assert_eq!(cpu, before);
    let mut before_sleep = Cpu::default();
    before_sleep.decode_state(&awake).unwrap();
    assert_eq!(before_sleep.encode_state().unwrap(), awake);
    assert!(!before_sleep.sleeping());
}

fn handler_abandons_frame() {
    let (mut cpu, mut bus) = setup();
    enter(&mut cpu, &mut bus);
    assert_eq!(cpu.begin_interrupt(&bus, Interrupt::Nmi), Ok(true));
    assert!(matches!(cpu.step(&mut bus), Ok(Step::Interrupt { .. })));
    bus.bus.put_word(0x200, 0xa00e);
    bus.bus.put_word(0x220, 0x0009);
    for _ in 0..3 {
        assert!(matches!(cpu.step(&mut bus), Ok(Step::Instruction { .. })));
        assert!(!cpu.sleeping());
    }
    assert_eq!(cpu.registers.pc, 0x222);
    assert_eq!(cpu.registers.r[15], 0x2f8);
    checkpoint(&cpu, &bus);
}

pub(super) fn run() {
    RECEIPT.with(|slot| slot.set((0xcbf29ce484222325, 0)));
    idle_and_fetch_wait();
    wake_and_return();
    handler_abandons_frame();
    binding_and_reset();
    unsupported_and_overflow();
    codec();
    RECEIPT.with(|slot| {
        let (hash, count) = slot.get();
        #[cfg(not(target_arch = "wasm32"))]
        println!("SH2_427_SLEEP={hash:016x}/{count}");
        #[cfg(target_arch = "wasm32")]
        wasm_bindgen_test::console_log!("SH2_427_SLEEP={hash:016x}/{count}");
    });
}
