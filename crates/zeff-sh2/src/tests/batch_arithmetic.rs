use super::bus::{TestBus, read};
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

fn registers(sr: u32) -> Registers {
    Registers {
        r: std::array::from_fn(|index| 0x1020_3040 + index as u32),
        pc: 0x100,
        sr,
        mach: 0x99aa_bbcc,
        macl: 0xddee_ff00,
        gbr: 0x1122_3344,
        vbr: 0x5566_7788,
        pr: 0x220,
    }
}

fn instruction(cpu: &mut Cpu, bus: &mut TestBus, opcode: u16, minimum: u8) {
    assert_eq!(
        cpu.step(bus),
        Ok(Step::Instruction {
            opcode,
            minimum_cycles: minimum,
        })
    );
    assert!(!cpu.halted());
    assert!(!cpu.instruction_pending());
}

fn restored(cpu: &Cpu) -> Cpu {
    let bytes = cpu.encode_state().unwrap();
    let mut copy = Cpu::default();
    copy.decode_state(&bytes).unwrap();
    assert_eq!(&copy, cpu);
    assert_eq!(copy.encode_state().unwrap(), bytes);
    copy
}

fn case(opcode: u16, initial: Registers, minimum: u8, change: impl FnOnce(&mut Registers)) {
    let mut expected = initial;
    expected.pc = 0x102;
    change(&mut expected);
    let mut cpu = Cpu {
        registers: initial,
        ..Cpu::default()
    };
    let mut bus = TestBus::default();
    bus.put_word(0x100, opcode);
    instruction(&mut cpu, &mut bus, opcode, minimum);
    assert_eq!(cpu.registers, expected, "opcode={opcode:04x}");
    assert_eq!(cpu.pending_branch(), None);
    assert_eq!(cpu.instruction_minima(), u64::from(minimum));
    assert_eq!(cpu.wait_ticks(), 0);
    assert_eq!(
        bus.begins,
        vec![read(0x100, Width::Word, AccessKind::Fetch)]
    );
    assert_eq!(bus.completed, bus.begins);
    restored(&cpu);
    receipt(&cpu);
}

fn divide_steps() {
    for (left, right, flags, result, next_flags) in [
        (0, 1, 0x000, 0xffff_ffff, 0x100),
        (0, 1, 0x001, 0, 0x001),
        (0, 1, 0x200, 1, 0x301),
        (0, 1, 0x201, 2, 0x301),
        (0, 1, 0x100, 1, 0x001),
        (0, 1, 0x101, 2, 0x001),
        (0, 1, 0x300, 0xffff_ffff, 0x200),
        (0, 1, 0x301, 0, 0x301),
        (0x8000_0000, 1, 0, 0xffff_ffff, 0x001),
        (0x7fff_ffff, 0xffff_ffff, 0, 0xffff_ffff, 0x100),
        (0, 0xffff_ffff, 0x200, 0xffff_ffff, 0x301),
        (0x7fff_ffff, 1, 0x201, 0, 0x200),
        (0, 0xffff_ffff, 0x100, 0xffff_ffff, 0x001),
        (0x7fff_ffff, 1, 0x101, 0, 0x100),
        (0x8000_0000, 0xffff_ffff, 0x301, 2, 0x301),
        (0x8000_0001, 0, 0x000, 2, 0x100),
        (0x8000_0001, 0, 0x001, 3, 0x100),
        (0x8000_0001, 0, 0x100, 2, 0x100),
        (0x8000_0001, 0, 0x101, 3, 0x100),
        (0x8000_0001, 0, 0x200, 2, 0x200),
        (0x8000_0001, 0, 0x201, 3, 0x200),
        (0x8000_0001, 0, 0x300, 2, 0x200),
        (0x8000_0001, 0, 0x301, 3, 0x200),
    ] {
        let mut initial = registers(0xf2 | flags);
        initial.r[1] = left;
        initial.r[2] = right;
        case(0x3124, initial, 1, |expected| {
            expected.r[1] = result;
            expected.sr = 0xf2 | next_flags;
        });
    }
    for (value, flags, result, next_flags) in [
        (1, 0, 0, 0x001),
        (0x4000_0000, 0x100, 0, 0x100),
        (0x8000_0000, 0x301, 0, 0x200),
        (0x4000_0000, 0x201, 2, 0x200),
    ] {
        let mut initial = registers(0xf2 | flags);
        initial.r[1] = value;
        case(0x3114, initial, 1, |expected| {
            expected.r[1] = result;
            expected.sr = 0xf2 | next_flags;
        });
    }
}

fn divide_sequences() {
    for (dividend, divisor, quotient) in [
        (100, 7, 14),
        (65535, 1, 65535),
        (65535, 65535, 1),
        (0, 1, 0),
    ] {
        let mut cpu = Cpu {
            registers: registers(0x3f3),
            ..Cpu::default()
        };
        cpu.registers.r[1] = dividend;
        cpu.registers.r[2] = divisor << 16;
        let mut bus = TestBus::default();
        let mut opcodes = vec![0x0019];
        opcodes.extend([0x3124; 16]);
        opcodes.extend([0x4124, 0x611d]);
        for (index, opcode) in opcodes.iter().copied().enumerate() {
            bus.put_word(0x100 + index * 2, opcode);
        }
        let mut continuation: Option<(Cpu, TestBus)> = None;
        for (index, opcode) in opcodes.into_iter().enumerate() {
            instruction(&mut cpu, &mut bus, opcode, 1);
            if let Some((copy, copy_bus)) = &mut continuation {
                instruction(copy, copy_bus, opcode, 1);
                assert_eq!(cpu, *copy);
                assert_eq!(bus, *copy_bus);
            }
            if index == 8 {
                continuation = Some((restored(&cpu), bus.clone()));
            }
        }
        assert_eq!(cpu.registers.r[1], quotient);
        assert_eq!(cpu.registers.r[2], divisor << 16);
        assert_eq!(cpu.registers.sr & !0x301, 0xf2);
        assert_eq!(cpu.registers.pc, 0x126);
        assert_eq!(cpu.instruction_minima(), 19);
    }
}

fn multiply() {
    for (base, left, right, high, low, minimum) in [
        (0x300d, 0x8000_0000, 0x8000_0000, Some(0x4000_0000), 0, 2),
        (0x300d, 0x8000_0000, 0xffff_ffff, Some(0), 0x8000_0000, 2),
        (0x300d, 0xffff_ffff, 0xffff_ffff, Some(0), 1, 2),
        (0x300d, 0x8000_0000, 1, Some(0xffff_ffff), 0x8000_0000, 2),
        (0x3005, 0xffff_ffff, 0xffff_ffff, Some(0xffff_fffe), 1, 2),
        (0x3005, 0x8000_0000, 2, Some(1), 0, 2),
        (0x0007, 0xffff_ffff, 0xffff_ffff, None, 1, 2),
        (0x0007, 0x8000_0000, 2, None, 0, 2),
        (0x200f, 0xabcd_8000, 0x1234_8000, None, 0x4000_0000, 1),
        (0x200f, 0xabcd_ffff, 0x1234_0002, None, 0xffff_fffe, 1),
        (0x200e, 0xabcd_ffff, 0x1234_ffff, None, 0xfffe_0001, 1),
    ] {
        for sr in [0, 0x3f3] {
            let mut initial = registers(sr);
            initial.r[1] = left;
            initial.r[2] = right;
            case(base | 0x120, initial, minimum, |expected| {
                expected.macl = low;
                if let Some(high) = high {
                    expected.mach = high;
                }
            });
        }
    }
    for (base, value, high, low, minimum) in [
        (0x300d, 0xffff_ffff, Some(0), 1, 2),
        (0x3005, 0xffff_ffff, Some(0xffff_fffe), 1, 2),
        (0x0007, 0xffff_ffff, None, 1, 2),
        (0x200f, 0xabcd_8000, None, 0x4000_0000, 1),
        (0x200e, 0xabcd_ffff, None, 0xfffe_0001, 1),
    ] {
        let mut initial = registers(0x3f3);
        initial.r[1] = value;
        case(base | 0x110, initial, minimum, |expected| {
            expected.macl = low;
            if let Some(high) = high {
                expected.mach = high;
            }
        });
    }
}

pub(super) fn run() {
    RECEIPT.with(|slot| slot.set((0xcbf29ce484222325, 0)));
    divide_steps();
    divide_sequences();
    multiply();
    for flags in [0, 1, 0x100, 0x101, 0x200, 0x201, 0x300, 0x301] {
        case(0x0019, registers(0xf2 | flags), 1, |expected| {
            expected.sr = 0xf2
        });
        for (left, right, next) in [
            (0, 0, 0),
            (0, 0x8000_0000, 0x201),
            (0x8000_0000, 0, 0x101),
            (0xffff_ffff, 0x8000_0000, 0x300),
        ] {
            let mut initial = registers(0xf2 | flags);
            initial.r[1] = left;
            initial.r[2] = right;
            case(0x2127, initial, 1, |expected| expected.sr = 0xf2 | next);
        }
    }
    for (right, t) in [
        (0x5566_7788, 0),
        (0x11aa_bbcc, 1),
        (0xaa22_bbcc, 1),
        (0xaabb_33cc, 1),
        (0xaabb_cc44, 1),
        (0x2233_4411, 0),
    ] {
        for sr in [0, 0x3f3] {
            let mut initial = registers(sr);
            initial.r[1] = 0x1122_3344;
            initial.r[2] = right;
            case(0x212c, initial, 1, |expected| expected.sr = (sr & !1) | t);
        }
    }
    let initial = registers(0x3f2);
    case(0x211c, initial, 1, |expected| expected.sr = 0x3f3);
    RECEIPT.with(|slot| {
        let (hash, count) = slot.get();
        let message = format!("SH2_416_ARITHMETICPREFIX={hash:016x}/{count}");
        #[cfg(not(target_arch = "wasm32"))]
        println!("{message}");
        #[cfg(target_arch = "wasm32")]
        wasm_bindgen_test::console_log!("{message}");
    });
}
