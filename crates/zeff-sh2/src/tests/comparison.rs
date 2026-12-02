use super::bus::{TestBus, TestError, Wait, read, write};
use super::*;
use crate::bus::{AccessKind, Bus, Reply, Request, Width};

mod flow;

const ORDERED: [u16; 4] = [0x3002, 0x3003, 0x3006, 0x3007];
const FORMS: [u16; 7] = [0x8800, 0x3002, 0x3003, 0x3006, 0x3007, 0x4011, 0x4015];
const VALUES: [u32; 12] = [
    0,
    1,
    0xffff_ffff,
    0x7fff_ffff,
    0x8000_0000,
    0x7fff_fffe,
    0x8000_0001,
    0xaaaa_aaaa,
    0x5555_5555,
    2,
    0xffff_fffe,
    0x7fff_ff00,
];

fn setup(opcode: u16, sr: u32) -> (Cpu, TestBus) {
    let cpu = Cpu {
        registers: Registers {
            r: std::array::from_fn(|index| 0x1020_3040 + index as u32),
            pc: 0x100,
            sr,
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

fn signed(value: u32) -> i64 {
    let wide = i64::from(value);
    if wide < 2_147_483_648 {
        wide
    } else {
        wide - 4_294_967_296
    }
}

fn immediate_bits(raw: u16) -> u32 {
    let value = i64::from(raw);
    let signed = if raw < 128 { value } else { value - 256 };
    if signed < 0 {
        (signed + 4_294_967_296) as u32
    } else {
        signed as u32
    }
}

fn predicate(base: u16, opcode: u16, registers: Registers) -> bool {
    let left = registers.r[usize::from((opcode >> 8) & 15)];
    let right = registers.r[usize::from((opcode >> 4) & 15)];
    match base {
        0x8800 => registers.r[0] == immediate_bits(opcode & 255),
        0x3002 => u64::from(left) >= u64::from(right),
        0x3003 => signed(left) >= signed(right),
        0x3006 => u64::from(left) > u64::from(right),
        0x3007 => signed(left) > signed(right),
        0x4011 => signed(left) >= 0,
        0x4015 => signed(left) > 0,
        _ => unreachable!(),
    }
}

fn expected(base: u16, opcode: u16, mut registers: Registers, pc: u32) -> Registers {
    let truth = predicate(base, opcode, registers);
    registers.sr = (registers.sr & !1) | u32::from(truth);
    registers.pc = pc;
    registers
}

fn instruction<B: Bus>(cpu: &mut Cpu, bus: &mut B, opcode: u16, cycles: u8)
where
    B::Error: std::fmt::Debug + PartialEq,
{
    assert_eq!(
        cpu.step(bus),
        Ok(Step::Instruction {
            opcode,
            minimum_cycles: cycles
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

fn representative(base: u16) -> u16 {
    match base {
        0x8800 => 0x8880,
        0x4011 | 0x4015 => base | 0x100,
        _ => base | 0x120,
    }
}

struct Receipt {
    cases: u32,
    hash: u64,
}

impl Receipt {
    fn new() -> Self {
        Self {
            cases: 0,
            hash: 0xcbf2_9ce4_8422_2325,
        }
    }

    fn record(&mut self, opcode: u16, cpu: &Cpu) {
        let registers = cpu.registers;
        for word in [u32::from(opcode)].into_iter().chain(registers.r).chain([
            registers.pc,
            registers.sr,
            registers.gbr,
            registers.vbr,
            registers.mach,
            registers.macl,
            registers.pr,
            cpu.instruction_minima() as u32,
            cpu.wait_ticks() as u32,
        ]) {
            for byte in word.to_le_bytes() {
                self.hash = (self.hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3);
            }
        }
        self.cases += 1;
    }

    fn finish(self, suite: &str, cases: u32) {
        assert_eq!(self.cases, cases);
        let message = format!(
            "{{\"schema\":1,\"suite\":\"sh2-comparison-{suite}-v1\",\"cases\":{cases},\"fnv64\":\"{:016x}\"}}",
            self.hash
        );
        #[cfg(not(target_arch = "wasm32"))]
        println!("{message}");
        #[cfg(target_arch = "wasm32")]
        wasm_bindgen_test::console_log!("{}", message);
    }
}

fn scalar_case(base: u16, opcode: u16, mut cpu: Cpu, mut bus: TestBus, receipt: &mut Receipt) {
    let registers = expected(
        base,
        opcode,
        cpu.registers,
        cpu.registers.pc.wrapping_add(2),
    );
    let request = read(cpu.registers.pc, Width::Word, AccessKind::Fetch);
    instruction(&mut cpu, &mut bus, opcode, 1);
    assert_eq!(cpu.registers, registers, "opcode={opcode:04x}");
    assert_eq!(cpu.pending_branch(), None);
    assert_eq!(cpu.instruction_minima(), 1);
    assert_eq!(cpu.wait_ticks(), 0);
    assert_eq!(bus.begins, vec![request]);
    assert_eq!(bus.completed, bus.begins);
    assert!(bus.polls.is_empty());
    receipt.record(opcode, &cpu);
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn ordered_register_predicates_all_pairs_and_boundaries() {
    for (left, right, truths) in [
        (0x8000_0000, 0x7fff_ffff, [true, false, true, false]),
        (0, 0xffff_ffff, [false, true, false, true]),
        (7, 7, [true, true, false, false]),
        (1, 2, [false, false, false, false]),
        (0xffff_ffff, 0xffff_fffe, [true, true, true, true]),
    ] {
        let (mut cpu, _) = setup(0, 0);
        cpu.registers.r[1] = left;
        cpu.registers.r[2] = right;
        for (base, truth) in ORDERED.into_iter().zip(truths) {
            assert_eq!(predicate(base, base | 0x120, cpu.registers), truth);
        }
    }
    let mut receipt = Receipt::new();
    for n in 0..16 {
        for m in 0..16 {
            for left in VALUES {
                for right in VALUES {
                    for t in 0..=1 {
                        for base in ORDERED {
                            let opcode = base | (n as u16) << 8 | (m as u16) << 4;
                            let (mut cpu, bus) = setup(opcode, 0x3f2 | t);
                            cpu.registers.r[n] = left;
                            cpu.registers.r[m] = right;
                            if n == m {
                                assert_eq!(
                                    predicate(base, opcode, cpu.registers),
                                    base == 0x3002 || base == 0x3003
                                );
                            }
                            scalar_case(base, opcode, cpu, bus, &mut receipt);
                        }
                    }
                }
            }
        }
    }
    receipt.finish("register", 294_912);
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn every_immediate_sign_extension_r0_and_t_preservation() {
    assert_eq!(immediate_bits(0x80), 0xffff_ff80);
    assert_eq!(immediate_bits(0xff), 0xffff_ffff);
    assert_eq!(immediate_bits(0x7f), 127);
    let mut receipt = Receipt::new();
    let mut patterns = 0;
    for non_t in 0..=SR_MASK {
        if non_t & !(SR_MASK & !1) != 0 {
            continue;
        }
        patterns += 1;
        for immediate in 0..=255_u16 {
            let bits = immediate_bits(immediate);
            for value in [bits, bits ^ 1, u32::from(immediate)] {
                for t in 0..=1 {
                    let opcode = 0x8800 | immediate;
                    let (mut cpu, bus) = setup(opcode, non_t | t);
                    cpu.registers.r[0] = value;
                    if immediate >= 128 && value == u32::from(immediate) {
                        assert!(!predicate(0x8800, opcode, cpu.registers));
                    }
                    scalar_case(0x8800, opcode, cpu, bus, &mut receipt);
                }
            }
        }
    }
    assert_eq!(patterns, 128);
    receipt.finish("immediate", 196_608);
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn positive_and_nonnegative_all_registers() {
    let mut receipt = Receipt::new();
    for n in 0..16 {
        for value in VALUES {
            for t in 0..=1 {
                for base in [0x4011, 0x4015] {
                    let opcode = base | (n as u16) << 8;
                    let (mut cpu, bus) = setup(opcode, 0x3f2 | t);
                    cpu.registers.r[n] = value;
                    let truth = if value == 0 {
                        base == 0x4011
                    } else {
                        value < 0x8000_0000
                    };
                    assert_eq!(predicate(base, opcode, cpu.registers), truth);
                    scalar_case(base, opcode, cpu, bus, &mut receipt);
                }
            }
        }
    }
    receipt.finish("unary", 768);
}
