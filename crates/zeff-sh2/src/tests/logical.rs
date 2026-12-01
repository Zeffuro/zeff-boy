use super::bus::{TestBus, TestError, Wait, read, write};
use super::*;
use crate::bus::{AccessKind, Bus, Reply, Request, Width};

const REGISTER_FORMS: [u16; 5] = [0x2008, 0x2009, 0x200a, 0x200b, 0x6007];
const DATA_FORMS: [u16; 7] = [0x6008, 0x6009, 0x200d, 0x600e, 0x600f, 0x600c, 0x600d];
const IMMEDIATE_FORMS: [u16; 4] = [0xc800, 0xc900, 0xca00, 0xcb00];
const SHIFT_FORMS: [u16; 14] = [
    0x4004, 0x4005, 0x4024, 0x4025, 0x4020, 0x4021, 0x4000, 0x4001, 0x4008, 0x4009, 0x4018, 0x4019,
    0x4028, 0x4029,
];
const VALUES: [u32; 12] = [
    0,
    1,
    0x80,
    0xff,
    0x100,
    0x8000,
    0x8000_0000,
    0x7fff_ffff,
    0xffff_ffff,
    0xaaaa_aaaa,
    0x5555_5555,
    0x1234_5678,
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

fn bit_table(base: u16, mut left: u32, mut right: u32) -> u32 {
    let table = match base {
        0x2008 | 0x2009 | 0xc800 | 0xc900 => [0, 0, 0, 1],
        0x200a | 0xca00 => [0, 1, 1, 0],
        0x200b | 0xcb00 => [0, 1, 1, 1],
        0x6007 => [1, 0, 1, 0],
        _ => unreachable!(),
    };
    let mut result = 0_u64;
    let mut weight = 1_u64;
    for _ in 0..32 {
        let index = (left % 2) * 2 + right % 2;
        result += table[index as usize] * weight;
        weight *= 2;
        left /= 2;
        right /= 2;
    }
    result as u32
}

fn expected(base: u16, opcode: u16, mut registers: Registers, pc: u32) -> Registers {
    if DATA_FORMS.contains(&base) {
        let n = usize::from((opcode >> 8) & 15);
        let source = registers.r[usize::from((opcode >> 4) & 15)];
        let low_byte = source % 256;
        let low_word = source % 65_536;
        registers.r[n] = match base {
            0x6008 => source / 65_536 * 65_536 + low_byte * 256 + low_word / 256,
            0x6009 => low_word * 65_536 + source / 65_536,
            0x200d => low_word * 65_536 + registers.r[n] / 65_536,
            0x600e => low_byte + if low_byte >= 128 { 4_294_967_040 } else { 0 },
            0x600f => low_word + if low_word >= 32_768 { 4_294_901_760 } else { 0 },
            0x600c => low_byte,
            0x600d => low_word,
            _ => unreachable!(),
        };
        registers.pc = pc;
        return registers;
    }
    if SHIFT_FORMS.contains(&base) {
        let n = usize::from((opcode >> 8) & 15);
        let value = u64::from(registers.r[n]);
        let high = value / 2_147_483_648;
        let low = value % 2;
        let old_t = u64::from(registers.sr % 2);
        let result = match base {
            0x4004 => value * 2 + high,
            0x4005 => value / 2 + low * 2_147_483_648,
            0x4024 => value * 2 + old_t,
            0x4025 => value / 2 + old_t * 2_147_483_648,
            0x4020 | 0x4000 => value * 2,
            0x4021 => value / 2 + high * 2_147_483_648,
            0x4001 => value / 2,
            0x4008 => value * 4,
            0x4009 => value / 4,
            0x4018 => value * 256,
            0x4019 => value / 256,
            0x4028 => value * 65_536,
            0x4029 => value / 65_536,
            _ => unreachable!(),
        };
        registers.r[n] = (result % 4_294_967_296) as u32;
        if matches!(base, 0x4004 | 0x4024 | 0x4020 | 0x4000) {
            registers.sr = registers.sr / 2 * 2 + high as u32;
        } else if matches!(base, 0x4005 | 0x4025 | 0x4021 | 0x4001) {
            registers.sr = registers.sr / 2 * 2 + low as u32;
        }
        registers.pc = pc;
        return registers;
    }
    let n = if base >= 0xc000 {
        0
    } else {
        usize::from((opcode >> 8) & 15)
    };
    let right = if base >= 0xc000 {
        u32::from(opcode as u8)
    } else {
        registers.r[usize::from((opcode >> 4) & 15)]
    };
    let result = bit_table(base, registers.r[n], right);
    if matches!(base, 0x2008 | 0xc800) {
        registers.sr = registers.sr / 2 * 2 + u32::from(result == 0);
    } else {
        registers.r[n] = result;
    }
    registers.pc = pc;
    registers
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

fn representative(base: u16) -> u16 {
    base | if SHIFT_FORMS.contains(&base) {
        0x100
    } else if base >= 0xc000 {
        0x80
    } else {
        0x120
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct WrappingFetch {
    inner: TestBus,
    requests: Vec<Request>,
}

impl Bus for WrappingFetch {
    type Error = TestError;

    fn binding(&self) -> u64 {
        self.inner.binding
    }

    fn begin(&mut self, mut request: Request) -> Reply<TestError> {
        self.requests.push(request);
        request.address = match request.address {
            0xffff_fffc => 0x100,
            0xffff_fffe => 0x102,
            0 => 0x104,
            0x100 => 0x106,
            _ => return Reply::Fault(TestError::OutsideMemory),
        };
        self.inner.begin(request)
    }

    fn poll(&mut self, _: Request, _: u64) -> Reply<TestError> {
        Reply::Fault(TestError::UnownedPoll)
    }
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn logical_register_pairs_boundaries_and_original_t_use_bit_truth_tables() {
    let mut cases = 0_u32;
    let mut fingerprint = 0xcbf2_9ce4_8422_2325_u64;
    for n in 0..16 {
        for m in 0..16 {
            for left in VALUES {
                for right in VALUES {
                    for t in 0..=1 {
                        for base in REGISTER_FORMS {
                            let sr = (if (n + m) % 2 == 0 { 0x3f2 } else { 0 }) | t;
                            let opcode = base | (n as u16) << 8 | (m as u16) << 4;
                            let (mut cpu, mut bus) = setup(opcode, sr);
                            cpu.registers.r[n] = left;
                            cpu.registers.r[m] = right;
                            let registers = expected(base, opcode, cpu.registers, 0x102);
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
                            for word in [u32::from(opcode), registers.r[n], registers.sr] {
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
    assert_eq!(cases, 368640);
    println!("sh2-logical-register-v1 {fingerprint:016x} cases={cases}");
    let mut cases = 0_u32;
    let mut fingerprint = 0xcbf2_9ce4_8422_2325_u64;
    let values = [
        0,
        1,
        0x7f,
        0x80,
        0xff,
        0x100,
        0x7fff,
        0x8000,
        0xffff,
        0x1_0000,
        0x8000_0000,
        0xffff_ffff,
        0x1234_5678,
        0x89ab_cdef,
    ];
    for all_status in [false, true] {
        for sr in 0..=SR_MASK {
            if sr & !SR_MASK != 0 || !all_status && ![0x3f2, 0x3f3].contains(&sr) {
                continue;
            }
            for n in 0..(if all_status { 1 } else { 16 }) {
                for m in 0..(if all_status { 2 } else { 16 }) {
                    for base in DATA_FORMS {
                        let pairs = if all_status {
                            1
                        } else if base == 0x200d && n != m {
                            28
                        } else {
                            14
                        };
                        for pair in 0..pairs {
                            let left = values[(pair + 5) % 14];
                            let right = if pair < 14 { values[pair] } else { 0x89ab_cdef };
                            let opcode = base | (n as u16) << 8 | (m as u16) << 4;
                            let (mut cpu, mut bus) = setup(opcode, sr);
                            cpu.registers.r[n] = left;
                            cpu.registers.r[m] = right;
                            let registers = expected(base, opcode, cpu.registers, 0x102);
                            let memory = bus.bytes.clone();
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
                            assert!(bus.polls.is_empty());
                            assert_eq!(bus.bytes, memory);
                            for word in [u32::from(opcode)].into_iter().chain(registers.r).chain([
                                registers.pc,
                                registers.sr,
                                registers.gbr,
                                registers.vbr,
                                registers.mach,
                                registers.macl,
                                registers.pr,
                            ]) {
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
    assert_eq!(cases, 60_480);
    assert_eq!(fingerprint, 0xd1f9_82a3_5e44_b045);
    let message = format!("sh2-register-data-v1 {fingerprint:016x} cases={cases}");
    #[cfg(not(target_arch = "wasm32"))]
    println!("{message}");
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_test::console_log!("{message}");
    let mut cases = 0_u32;
    let mut fingerprint = 0xcbf2_9ce4_8422_2325_u64;
    let mut patterns = 0;
    for all_status in [false, true] {
        for non_t in 0..=SR_MASK {
            if non_t & !(SR_MASK & !1) != 0 {
                continue;
            }
            if !all_status && non_t != 0x3f2 {
                continue;
            }
            patterns += u32::from(all_status);
            for t in 0..=1 {
                for n in 0..(if all_status { 1 } else { 16 }) {
                    for value in VALUES
                        .into_iter()
                        .chain([0x8000_0001, 0xffff_fffe, 2, 0x7fff_fffe])
                        .chain((0..32).map(|bit| 2_u32.pow(bit)))
                        .take(if all_status { 1 } else { 48 })
                    {
                        let value = if all_status { 0x8000_0001 } else { value };
                        for base in SHIFT_FORMS {
                            let opcode = base | (n as u16) << 8;
                            let (mut cpu, mut bus) = setup(opcode, non_t | t);
                            cpu.registers.r[n] = value;
                            let registers = expected(base, opcode, cpu.registers, 0x102);
                            let memory = bus.bytes.clone();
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
                            assert!(bus.polls.is_empty());
                            assert_eq!(bus.bytes, memory);
                            for word in [u32::from(opcode)].into_iter().chain(registers.r).chain([
                                registers.pc,
                                registers.sr,
                                registers.gbr,
                                registers.vbr,
                                registers.mach,
                                registers.macl,
                                registers.pr,
                            ]) {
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
    assert_eq!(patterns, 128);
    assert_eq!(cases, 25_088);
    let message = format!("sh2-fixed-shifts-v1 {fingerprint:016x} cases={cases}");
    #[cfg(not(target_arch = "wasm32"))]
    println!("{message}");
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_test::console_log!("{message}");
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn logical_every_immediate_is_zero_extended_and_only_r0_can_change() {
    let mut cases = 0_u32;
    let mut fingerprint = 0xcbf2_9ce4_8422_2325_u64;
    for immediate in 0..=255_u16 {
        for value in VALUES {
            for t in 0..=1 {
                for base in IMMEDIATE_FORMS {
                    let sr = (if immediate % 2 == 0 { 0x3f2 } else { 0 }) | t;
                    let opcode = base | immediate;
                    let (mut cpu, mut bus) = setup(opcode, sr);
                    cpu.registers.r[0] = value;
                    let registers = expected(base, opcode, cpu.registers, 0x102);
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
                    for word in [u32::from(opcode), registers.r[0], registers.sr] {
                        fingerprint = (fingerprint ^ u64::from(word)).wrapping_mul(0x100_0000_01b3);
                    }
                    cases += 1;
                }
            }
        }
    }
    assert_eq!(cases, 24576);
    println!("sh2-logical-immediate-v1 {fingerprint:016x} cases={cases}");
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn literal_logical_chain_continues_through_each_cpu_codec_cut() {
    let chain = [
        (0x2128, 0xffff_ff80, 0xaaaa_5555),
        (0x2129, 0xffff_ff80, 0x0000_5555),
        (0x212a, 0xffff_ff80, 0x5555_aaaa),
        (0x212b, 0xffff_ff80, 0x5555_ffff),
        (0x6117, 0xffff_ff80, 0xaaaa_0000),
        (0xc880, 0xffff_ff80, 0xaaaa_0000),
        (0xc980, 0x0000_0080, 0xaaaa_0000),
        (0xcaff, 0x0000_007f, 0xaaaa_0000),
        (0xcb80, 0x0000_00ff, 0xaaaa_0000),
    ];
    for t in 0..=1 {
        let (mut cpu, mut bus) = setup(chain[0].0, 0x3f2 | t);
        cpu.registers.r[0] = 0xffff_ff80;
        cpu.registers.r[1] = 0xaaaa_5555;
        cpu.registers.r[2] = 0x5555_ffff;
        for (index, &(opcode, _, _)) in chain.iter().enumerate() {
            bus.put_word(0x100 + index * 2, opcode);
        }
        for (index, &(opcode, r0, r1)) in chain.iter().enumerate() {
            let mut restored = roundtrip(&cpu);
            let mut restored_bus = bus.clone();
            instruction(&mut cpu, &mut bus, opcode);
            instruction(&mut restored, &mut restored_bus, opcode);
            assert_eq!(cpu, restored);
            assert_eq!(bus, restored_bus);
            assert_eq!(cpu.registers.r[0], r0);
            assert_eq!(cpu.registers.r[1], r1);
            assert_eq!(cpu.registers.r[2], 0x5555_ffff);
            assert_eq!(cpu.registers.sr, 0x3f2);
            assert_eq!(cpu.registers.pc, 0x102 + index as u32 * 2);
            assert_eq!(cpu.instruction_minima(), index as u64 + 1);
        }
        assert_eq!(bus.begins.len(), 9);
        assert_eq!(bus.completed, bus.begins);
        roundtrip(&cpu);
    }
    for t in 0..=1 {
        let chain = [
            (0x6128, 0x89ab_efcd),
            (0x6119, 0xefcd_89ab),
            (0x211d, 0x89ab_efcd),
            (0x611e, 0xffff_ffcd),
            (0x611f, 0xffff_ffcd),
            (0x611c, 0xcd),
            (0x611d, 0xcd),
        ];
        let (mut cpu, mut bus) = setup(chain[0].0, 0x3f2 | t);
        cpu.registers.r[1] = 0x1234_5678;
        cpu.registers.r[2] = 0x89ab_cdef;
        let mut registers = cpu.registers;
        for (index, &(opcode, _)) in chain.iter().enumerate() {
            bus.put_word(0x100 + index * 2, opcode);
        }
        for (index, &(opcode, value)) in chain.iter().enumerate() {
            let mut restored = roundtrip(&cpu);
            let mut restored_bus = bus.clone();
            instruction(&mut cpu, &mut bus, opcode);
            instruction(&mut restored, &mut restored_bus, opcode);
            registers.r[1] = value;
            registers.pc = 0x102 + index as u32 * 2;
            assert_eq!(cpu.registers, registers);
            assert_eq!(cpu, restored);
            assert_eq!(bus, restored_bus);
            assert_eq!(cpu.instruction_minima(), index as u64 + 1);
        }
        assert_eq!(bus.begins.len(), 7);
        assert_eq!(bus.completed, bus.begins);
        assert!(bus.polls.is_empty());
        roundtrip(&cpu);
    }
    for initial_t in 0..=1 {
        let chain = [
            (0x4124, 2 + initial_t, 1),
            (0x4125, 0x8000_0001, initial_t),
            (0x4104, 3, 1),
            (0x4105, 0x8000_0001, 1),
            (0x4120, 2, 1),
            (0x4121, 1, 0),
            (0x4100, 2, 0),
            (0x4101, 1, 0),
            (0x4108, 4, 0),
            (0x4109, 1, 0),
            (0x4118, 256, 0),
            (0x4119, 1, 0),
            (0x4128, 65_536, 0),
            (0x4129, 1, 0),
        ];
        let (mut cpu, mut bus) = setup(chain[0].0, 0x3f2 | initial_t);
        cpu.registers.r[1] = 0x8000_0001;
        cpu.registers.r[5] = 0x300;
        cpu.registers.r[6] = 0x200;
        let mut registers = cpu.registers;
        for (index, &(opcode, _, _)) in chain.iter().enumerate() {
            bus.put_word(0x100 + index * 2, opcode);
        }
        for (index, &(opcode, value, t)) in chain.iter().enumerate() {
            let mut restored = roundtrip(&cpu);
            let mut restored_bus = bus.clone();
            instruction(&mut cpu, &mut bus, opcode);
            instruction(&mut restored, &mut restored_bus, opcode);
            registers.r[1] = value;
            registers.sr = 0x3f2 | t;
            registers.pc = 0x102 + index as u32 * 2;
            assert_eq!(cpu.registers, registers);
            assert_eq!(cpu, restored);
            assert_eq!(bus, restored_bus);
        }
        bus.put_word(0x11c, 0x462b);
        bus.put_word(0x11e, 0x4600);
        bus.put_word(0x200, 0x0229);
        bus.put_word(0x202, 0x2512);
        for (opcode, cycles, pc) in [
            (0x462b, 2, 0x11e),
            (0x4600, 1, 0x200),
            (0x0229, 1, 0x202),
            (0x2512, 1, 0x204),
        ] {
            let mut restored = roundtrip(&cpu);
            let mut restored_bus = bus.clone();
            let expected = Ok(Step::Instruction {
                opcode,
                minimum_cycles: cycles,
            });
            assert_eq!(cpu.step(&mut bus), expected);
            assert_eq!(restored.step(&mut restored_bus), expected);
            assert_eq!(cpu, restored);
            assert_eq!(bus, restored_bus);
            assert_eq!(cpu.registers.pc, pc);
            assert_eq!(
                cpu.pending_branch(),
                if opcode == 0x462b { Some(0x200) } else { None }
            );
        }
        registers.r[6] = 0x400;
        registers.r[2] = 0;
        registers.pc = 0x204;
        assert_eq!(cpu.registers, registers);
        assert_eq!(cpu.instruction_minima(), 19);
        assert_eq!(&bus.bytes[0x300..0x304], &[0, 0, 0, 1]);
        let mut requests: Vec<_> = (0..16)
            .map(|index| read(0x100 + index * 2, Width::Word, AccessKind::Fetch))
            .collect();
        requests.push(read(0x200, Width::Word, AccessKind::Fetch));
        requests.push(read(0x202, Width::Word, AccessKind::Fetch));
        requests.push(write(0x300, 1, AccessKind::Data));
        assert_eq!(bus.begins, requests);
        assert_eq!(bus.completed, requests);
        assert!(bus.polls.is_empty());
        roundtrip(&cpu);
    }
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn logical_delay_slots_commit_captured_target_with_codec_continuation() {
    let mut cases = 0;
    for base in REGISTER_FORMS
        .into_iter()
        .chain(IMMEDIATE_FORMS)
        .chain(SHIFT_FORMS)
        .chain(DATA_FORMS)
    {
        for t in 0..=1 {
            let opcode = representative(base);
            let (mut cpu, mut bus) = setup(0xa07e, 0x3f2 | t);
            cpu.registers.r[0] = 0xffff_ff7f;
            cpu.registers.r[1] = 0xaaaa_5555;
            cpu.registers.r[2] = 0x5555_aaaa;
            bus.put_word(0x102, opcode);
            assert_eq!(
                cpu.step(&mut bus),
                Ok(Step::Instruction {
                    opcode: 0xa07e,
                    minimum_cycles: 2
                })
            );
            assert_eq!(cpu.pending_branch(), Some(0x200));
            let registers = expected(base, opcode, cpu.registers, 0x200);
            let mut restored = roundtrip(&cpu);
            let mut restored_bus = bus.clone();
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
            cases += 1;
        }
    }
    assert_eq!(cases, 60);
    let mut wrapping = 0;
    for base in SHIFT_FORMS.into_iter().chain(DATA_FORMS) {
        for t in 0..=1 {
            for delayed in [false, true] {
                let opcode = representative(base);
                let (mut cpu, mut inner) = setup(0xa080, 0x3f2 | t);
                cpu.registers.pc = if delayed { 0xffff_fffc } else { 0xffff_fffe };
                inner.put_word(0x102, opcode);
                inner.put_word(0x104, 0x0009);
                inner.put_word(0x106, 0x0009);
                let mut bus = WrappingFetch {
                    inner,
                    requests: Vec::new(),
                };
                if delayed {
                    assert_eq!(
                        cpu.step(&mut bus),
                        Ok(Step::Instruction {
                            opcode: 0xa080,
                            minimum_cycles: 2
                        })
                    );
                    assert_eq!(cpu.pending_branch(), Some(0x100));
                }
                let target = if delayed { 0x100 } else { 0 };
                let registers = expected(base, opcode, cpu.registers, target);
                let mut restored = roundtrip(&cpu);
                let mut restored_bus = bus.clone();
                for (next, pc) in [(opcode, target), (0x0009, target + 2)] {
                    let result = Ok(Step::Instruction {
                        opcode: next,
                        minimum_cycles: 1,
                    });
                    assert_eq!(cpu.step(&mut bus), result);
                    assert_eq!(restored.step(&mut restored_bus), result);
                    assert_eq!(cpu, restored);
                    assert_eq!(bus, restored_bus);
                    let mut expected = registers;
                    expected.pc = pc;
                    assert_eq!(cpu.registers, expected);
                    assert_eq!(cpu.pending_branch(), None);
                }
                let mut requests = Vec::new();
                if delayed {
                    requests.push(read(0xffff_fffc, Width::Word, AccessKind::Fetch));
                }
                requests.push(read(0xffff_fffe, Width::Word, AccessKind::Fetch));
                requests.push(read(target, Width::Word, AccessKind::Fetch));
                assert_eq!(bus.requests, requests);
                assert_eq!(bus.inner.completed, bus.inner.begins);
                assert_eq!(cpu.instruction_minima(), if delayed { 4 } else { 2 });
                roundtrip(&cpu);
                wrapping += 1;
            }
        }
    }
    assert_eq!(wrapping, 84);
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn logical_fetch_waits_and_begin_or_poll_faults_never_commit_early() {
    let mut cases = 0;
    let mut continuations = 0;
    for base in REGISTER_FORMS
        .into_iter()
        .chain(IMMEDIATE_FORMS)
        .chain(SHIFT_FORMS)
        .chain(DATA_FORMS)
    {
        for t in 0..=1 {
            let opcode = representative(base);
            let (mut cpu, mut bus) = setup(opcode, 0x3f2 | t);
            let registers = expected(base, opcode, cpu.registers, 0x102);
            let initial = cpu.registers;
            bus.wait = Some(Wait {
                begin: 1,
                polls: 2,
                ticks: 7,
            });
            let mut completed = None;
            for cut in 0..3 {
                assert!(matches!(cpu.step(&mut bus), Ok(Step::Waiting { .. })));
                assert_eq!(cpu.registers, initial);
                assert_eq!(cpu.instruction_minima(), 0);
                assert!(bus.completed.is_empty());
                let mut restored = roundtrip(&cpu);
                let mut restored_bus = bus.clone();
                let mut original = cpu.clone();
                let mut original_bus = bus.clone();
                for _ in 0..2 - cut {
                    let reply = restored.step(&mut restored_bus);
                    assert!(matches!(reply, Ok(Step::Waiting { .. })));
                    assert_eq!(original.step(&mut original_bus), reply);
                    assert_eq!(restored.registers, initial);
                    assert_eq!(original.registers, initial);
                }
                instruction(&mut restored, &mut restored_bus, opcode);
                instruction(&mut original, &mut original_bus, opcode);
                assert_eq!(restored, original);
                assert_eq!(restored_bus, original_bus);
                assert_eq!(restored.registers, registers);
                assert_eq!(restored.instruction_minima(), 1);
                assert_eq!(restored.wait_ticks(), 21);
                assert_eq!(restored_bus.begins.len(), 1);
                assert_eq!(restored_bus.completed, restored_bus.begins);
                if let Some((previous_cpu, previous_bus)) = &completed {
                    assert_eq!(&restored, previous_cpu);
                    assert_eq!(&restored_bus, previous_bus);
                }
                completed = Some((restored.clone(), restored_bus));
                roundtrip(&restored);
                continuations += 1;
            }
            instruction(&mut cpu, &mut bus, opcode);
            assert_eq!(cpu.registers, registers);
            assert_eq!(cpu.wait_ticks(), 21);
            assert_eq!(bus.begins.len(), 1);
            assert_eq!(bus.polls.len(), 3);
            assert_eq!(bus.completed, bus.begins);
            let (completed_cpu, completed_bus) = completed.unwrap();
            assert_eq!(cpu, completed_cpu);
            assert_eq!(bus, completed_bus);
            roundtrip(&cpu);
            cases += 1;

            for poll_fault in [false, true] {
                let (mut cpu, mut bus) = setup(opcode, 0x3f2 | t);
                let initial = cpu.registers;
                if poll_fault {
                    bus.wait = Some(Wait {
                        begin: 1,
                        polls: 0,
                        ticks: 7,
                    });
                    bus.fail_poll = Some(1);
                    assert!(matches!(cpu.step(&mut bus), Ok(Step::Waiting { .. })));
                    assert_eq!(cpu.registers, initial);
                    cpu = roundtrip(&cpu);
                } else {
                    bus.fail_begin = Some(1);
                }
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
                cases += 1;
            }
            let (mut cpu, mut bus) = setup(opcode, 0x3f2 | t);
            let initial = cpu.registers;
            bus.wait = Some(Wait {
                begin: 1,
                polls: 2,
                ticks: 7,
            });
            let request = read(0x100, Width::Word, AccessKind::Fetch);
            assert_eq!(
                cpu.step(&mut bus),
                Ok(Step::Waiting {
                    request,
                    token: 0x8001
                })
            );
            cpu = roundtrip(&cpu);
            let original = cpu.clone();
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
            assert_eq!(cpu, original);
            assert_eq!(wrong_bus, wrong_snapshot);
            bus.change_token_poll = Some(1);
            let mut restored = roundtrip(&cpu);
            let mut restored_bus = bus.clone();
            let expected = Err(Fault::ChangedToken {
                expected: 0x8001,
                actual: 0x8002,
            });
            assert_eq!(cpu.step(&mut bus), expected);
            assert_eq!(restored.step(&mut restored_bus), expected);
            assert_eq!(cpu, restored);
            assert_eq!(bus, restored_bus);
            assert_eq!(cpu.registers, initial);
            assert_eq!(cpu.instruction_minima(), 0);
            assert_eq!(cpu.wait_ticks(), 7);
            assert_eq!(bus.begins, vec![request]);
            assert_eq!(bus.polls, vec![(request, 0x8001)]);
            assert!(bus.completed.is_empty());
            let frozen = bus.clone();
            assert_eq!(roundtrip(&cpu).step(&mut bus), Err(Fault::Halted));
            assert_eq!(bus, frozen);
        }
    }
    assert_eq!(cases, 180);
    assert_eq!(continuations, 180);
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn former_logical_and_fixed_shift_capability_halt_wire_shapes_reject_transactionally() {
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
    let mut cases = 0;
    for base in REGISTER_FORMS
        .into_iter()
        .chain(IMMEDIATE_FORMS)
        .chain(SHIFT_FORMS)
        .chain(DATA_FORMS)
    {
        let mut former = bytes.clone();
        former[217..219].copy_from_slice(&representative(base).to_le_bytes());
        let mut target = Cpu::default();
        let original = target.clone();
        assert_eq!(target.decode_state(&former), Err(StateError::InvalidState));
        assert_eq!(target, original);
        cases += 1;
    }
    assert_eq!(cases, 30);
}
