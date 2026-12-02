use super::bus::{TestBus, read};
use super::*;
use crate::bus::{AccessKind, Request, Width};

fn setup(opcode: u16) -> (Cpu, TestBus) {
    let mut cpu = Cpu::default();
    cpu.registers.pc = 0x100;
    cpu.registers.sr = 0x3f2;
    let mut bus = TestBus::default();
    bus.put_word(0x100, opcode);
    (cpu, bus)
}

fn execute(cpu: &mut Cpu, bus: &mut TestBus, opcode: u16) {
    assert_eq!(
        cpu.step(bus),
        Ok(Step::Instruction {
            opcode,
            minimum_cycles: 1
        })
    );
    assert_eq!(cpu.pending_branch(), None);
    assert!(!cpu.instruction_pending());
    assert!(!cpu.halted());
}

fn trace(bus: &TestBus, extra: Option<Request>) {
    let mut expected = vec![read(0x100, Width::Word, AccessKind::Fetch)];
    expected.extend(extra);
    assert_eq!(bus.begins, expected);
    assert_eq!(bus.completed, expected);
}

fn signed_memory(value: u32, width: Width) -> u32 {
    let modulus = 1_u64 << (width.bytes() * 8);
    let raw = u64::from(value) % modulus;
    if raw >= modulus / 2 {
        (raw + 0x1_0000_0000 - modulus) as u32
    } else {
        raw as u32
    }
}

pub(super) const ADDRESSING_OPCODES: [u16; 38] = [
    0x2214, 0x2215, 0x2216, 0x2114, 0x2115, 0x2116, 0x6214, 0x6215, 0x6216, 0x6114, 0x6115, 0x6116,
    0x801f, 0x811f, 0x800f, 0x810f, 0x841f, 0x851f, 0x840f, 0x850f, 0x121f, 0x122f, 0x521f, 0x511f,
    0x0214, 0x0215, 0x0216, 0x021c, 0x021d, 0x021e, 0xc0ff, 0xc1ff, 0xc2ff, 0xc4ff, 0xc5ff, 0xc6ff,
    0x92ff, 0xd2ff,
];

pub(super) fn addressing_fixture(opcode: u16) -> (Cpu, TestBus, Registers, Request) {
    use Width::{Byte, Long, Word};
    let (mut cpu, mut bus) = setup(opcode);
    cpu.registers.r[0] = 0x200;
    cpu.registers.r[1] = 0x200;
    cpu.registers.r[2] = 0x204;
    cpu.registers.gbr = 0x200;
    bus.bytes.resize(0x800, 0);
    bus.bytes[0x1f0..0x600].fill(0x80);
    let (address, width, value, first, second) = match opcode {
        0x2214 => (0x203, Byte, Some(0), Some((2, 0x203)), None),
        0x2215 => (0x202, Word, Some(0x200), Some((2, 0x202)), None),
        0x2216 => (0x200, Long, Some(0x200), Some((2, 0x200)), None),
        0x2114 => (0x1ff, Byte, Some(0), Some((1, 0x1ff)), None),
        0x2115 => (0x1fe, Word, Some(0x200), Some((1, 0x1fe)), None),
        0x2116 => (0x1fc, Long, Some(0x200), Some((1, 0x1fc)), None),
        0x6214 => (0x200, Byte, None, Some((2, 0xffff_ff80)), Some((1, 0x201))),
        0x6215 => (0x200, Word, None, Some((2, 0xffff_8080)), Some((1, 0x202))),
        0x6216 => (0x200, Long, None, Some((2, 0x8080_8080)), Some((1, 0x204))),
        0x6114 => (0x200, Byte, None, Some((1, 0xffff_ff80)), None),
        0x6115 => (0x200, Word, None, Some((1, 0xffff_8080)), None),
        0x6116 => (0x200, Long, None, Some((1, 0x8080_8080)), None),
        0x801f | 0x800f => (0x20f, Byte, Some(0), None, None),
        0x811f | 0x810f => (0x21e, Word, Some(0x200), None, None),
        0x841f | 0x840f => (0x20f, Byte, None, Some((0, 0xffff_ff80)), None),
        0x851f | 0x850f => (0x21e, Word, None, Some((0, 0xffff_8080)), None),
        0x121f => (0x240, Long, Some(0x200), None, None),
        0x122f => (0x240, Long, Some(0x204), None, None),
        0x521f => (0x23c, Long, None, Some((2, 0x8080_8080)), None),
        0x511f => (0x23c, Long, None, Some((1, 0x8080_8080)), None),
        0x0214 => (0x404, Byte, Some(0), None, None),
        0x0215 => (0x404, Word, Some(0x200), None, None),
        0x0216 => (0x404, Long, Some(0x200), None, None),
        0x021c => (0x400, Byte, None, Some((2, 0xffff_ff80)), None),
        0x021d => (0x400, Word, None, Some((2, 0xffff_8080)), None),
        0x021e => (0x400, Long, None, Some((2, 0x8080_8080)), None),
        0xc0ff => (0x2ff, Byte, Some(0), None, None),
        0xc1ff => (0x3fe, Word, Some(0x200), None, None),
        0xc2ff => (0x5fc, Long, Some(0x200), None, None),
        0xc4ff => (0x2ff, Byte, None, Some((0, 0xffff_ff80)), None),
        0xc5ff => (0x3fe, Word, None, Some((0, 0xffff_8080)), None),
        0xc6ff => (0x5fc, Long, None, Some((0, 0x8080_8080)), None),
        0x92ff => (0x302, Word, None, Some((2, 0xffff_8080)), None),
        0xd2ff => (0x500, Long, None, Some((2, 0x8080_8080)), None),
        _ => panic!("unlisted addressing fixture"),
    };
    let mut expected = cpu.registers;
    for (register, value) in first.into_iter().chain(second) {
        expected.r[register] = value;
    }
    expected.pc = 0x102;
    (
        cpu,
        bus,
        expected,
        Request {
            address,
            width,
            kind: AccessKind::Data,
            write: value,
        },
    )
}

pub(super) fn memory_after(bus: &TestBus, request: Request) -> Vec<u8> {
    let mut bytes = bus.bytes.clone();
    if let Some(value) = request.write {
        let start = request.address as usize;
        let count = request.width.bytes() as usize;
        bytes[start..start + count].copy_from_slice(&value.to_be_bytes()[4 - count..]);
    }
    bytes
}

fn memory_case(
    mut cpu: Cpu,
    mut bus: TestBus,
    opcode: u16,
    request: Request,
    destination: Option<usize>,
    value: u32,
) {
    let count = request.width.bytes() as usize;
    bus.bytes.resize(0x800, 0);
    bus.bytes[request.address as usize..request.address as usize + count]
        .copy_from_slice(&value.to_be_bytes()[4 - count..]);
    let mut expected = cpu.registers;
    if let Some(destination) = destination {
        expected.r[destination] = signed_memory(value, request.width);
    }
    expected.pc += 2;
    let memory = memory_after(&bus, request);
    let fetch = read(cpu.registers.pc, Width::Word, AccessKind::Fetch);
    execute(&mut cpu, &mut bus, opcode);
    assert_eq!(cpu.registers, expected);
    assert_eq!(bus.bytes, memory);
    assert_eq!(bus.begins, vec![fetch, request]);
    assert_eq!(bus.completed, bus.begins);
    assert_eq!(cpu.instruction_minima(), 1);
}

fn indexed_global_pc_matrix() {
    let mut cases = 0;
    for n in 0..16 {
        for m in 0..16 {
            for value in [0, 0x7fff_7f7f, 0x8000_8080, u32::MAX] {
                for (suffix, width) in [(4, Width::Byte), (5, Width::Word), (6, Width::Long)] {
                    for load in [false, true] {
                        let opcode =
                            (n as u16) * 256 + (m as u16) * 16 + suffix + if load { 8 } else { 0 };
                        let (mut cpu, bus) = setup(opcode);
                        cpu.registers.sr |= value & 1;
                        cpu.registers.r.fill(0x180);
                        cpu.registers.r[m] = if load { 0x180 } else { value };
                        cpu.registers.r[0] = 0x100;
                        if !load {
                            cpu.registers.r[n] = 0x180;
                        }
                        let address = if load {
                            if m == 0 { 0x200 } else { 0x280 }
                        } else if n == 0 {
                            0x300
                        } else {
                            0x280
                        };
                        let request = Request {
                            address,
                            width,
                            kind: AccessKind::Data,
                            write: if load {
                                None
                            } else {
                                Some(cpu.registers.r[m] & width.mask())
                            },
                        };
                        memory_case(cpu, bus, opcode, request, load.then_some(n), value);
                        cases += 1;
                    }
                }
            }
        }
    }
    assert_eq!(cases, 6144);
    for displacement in 0..256_u16 {
        for value in [0, 0x7fff_7f7f, 0x8000_8080, u32::MAX] {
            for (store, load, width, scale) in [
                (0xc000, 0xc400, Width::Byte, 1),
                (0xc100, 0xc500, Width::Word, 2),
                (0xc200, 0xc600, Width::Long, 4),
            ] {
                let address = 0x200 + u32::from(displacement) * scale;
                for (base, destination) in [(store, None), (load, Some(0))] {
                    let opcode = base + displacement;
                    let (mut cpu, bus) = setup(opcode);
                    cpu.registers.sr |= value & 1;
                    cpu.registers.gbr = 0x200;
                    cpu.registers.r[0] = value;
                    let request = Request {
                        address,
                        width,
                        kind: AccessKind::Data,
                        write: destination.is_none().then_some(value & width.mask()),
                    };
                    memory_case(cpu, bus, opcode, request, destination, value);
                    cases += 1;
                }
            }
            for pc in [0x100, 0x102] {
                for n in 0..16 {
                    for (base, width, scale, start) in [
                        (0x9000, Width::Word, 2, pc + 4),
                        (0xd000, Width::Long, 4, 0x104),
                    ] {
                        let opcode = base + (n as u16) * 256 + displacement;
                        let (mut cpu, mut bus) = setup(opcode);
                        cpu.registers.sr |= value & 1;
                        cpu.registers.pc = pc;
                        bus.put_word(pc as usize, opcode);
                        memory_case(
                            cpu,
                            bus,
                            opcode,
                            read(
                                start + u32::from(displacement) * scale,
                                width,
                                AccessKind::Data,
                            ),
                            Some(n),
                            value,
                        );
                        cases += 1;
                    }
                }
            }
        }
        for pc in [0x100, 0x102] {
            let opcode = 0xc700 + displacement;
            let (mut cpu, mut bus) = setup(opcode);
            cpu.registers.pc = pc;
            cpu.registers.sr |= u32::from(displacement & 1);
            bus.put_word(pc as usize, opcode);
            let mut expected = cpu.registers;
            expected.pc += 2;
            expected.r[0] = 0x104 + u32::from(displacement) * 4;
            let memory = bus.bytes.clone();
            execute(&mut cpu, &mut bus, opcode);
            assert_eq!(cpu.registers, expected);
            assert_eq!(bus.bytes, memory);
            assert_eq!(bus.begins, vec![read(pc, Width::Word, AccessKind::Fetch)]);
            assert_eq!(bus.completed, bus.begins);
            cases += 1;
        }
    }
    assert_eq!(cases, 78336);
    println!("ADDRESSING160_MATRIX_CASES={cases}");
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn immediate_mov_add_cover_all_registers_and_signed_bytes() {
    let seeds = [0, 1, 0x7fff_ffff, 0x8000_0000, 0xffff_ffff, 0x1234_5678];
    for n in 0..16 {
        for immediate in 0..=255_u16 {
            for base in [0xe000, 0x7000] {
                let opcode = base | (n as u16) << 8 | immediate;
                let (mut cpu, mut bus) = setup(opcode);
                cpu.registers.r[n] = seeds[immediate as usize % seeds.len()];
                let mut expected = cpu.registers;
                let signed = if immediate < 128 {
                    u32::from(immediate)
                } else {
                    0xffff_ff00 | u32::from(immediate)
                };
                expected.r[n] = if base == 0xe000 {
                    signed
                } else {
                    expected.r[n].wrapping_add(signed)
                };
                expected.pc = 0x102;
                execute(&mut cpu, &mut bus, opcode);
                assert_eq!(cpu.registers, expected);
                trace(&bus, None);
            }
        }
    }
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn register_move_add_sub_compare_cover_every_operand_pair_and_boundaries() {
    let pairs = [
        (0, 0),
        (0xffff_ffff, 1),
        (0x7fff_ffff, 1),
        (0x8000_0000, 0xffff_ffff),
        (1, 0xffff_ffff),
        (0x1234_5678, 0x1234_5678),
    ];
    for n in 0..16 {
        for m in 0..16 {
            for (left, right) in pairs {
                for base in [0x6003, 0x300c, 0x3008, 0x3000] {
                    let opcode = base | (n as u16) << 8 | (m as u16) << 4;
                    let (mut cpu, mut bus) = setup(opcode);
                    cpu.registers.r[n] = left;
                    cpu.registers.r[m] = right;
                    let mut expected = cpu.registers;
                    let left = expected.r[n];
                    let right = expected.r[m];
                    match base {
                        0x6003 => expected.r[n] = right,
                        0x300c => expected.r[n] = left.wrapping_add(right),
                        0x3008 => expected.r[n] = left.wrapping_sub(right),
                        0x3000 => expected.sr = 0x3f2 | u32::from(left == right),
                        _ => unreachable!(),
                    }
                    expected.pc = 0x102;
                    execute(&mut cpu, &mut bus, opcode);
                    assert_eq!(cpu.registers, expected);
                    trace(&bus, None);
                }
            }
        }
    }
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn indirect_load_store_widths_sign_extension_and_same_register_operands() {
    let mut cases = 0;
    for n in 0..16 {
        for m in 0..16 {
            for value in [0_u32, 0x7fff_7f7f, 0x8000_8080, 0xffff_ffff] {
                for (suffix, width, address, mask) in [
                    (0, Width::Byte, 0x201, 0xff),
                    (1, Width::Word, 0x202, 0xffff),
                    (2, Width::Long, 0x200, u32::MAX),
                ] {
                    for update in [false, true] {
                        let mode = if update { 4 } else { 0 };
                        let opcode = 0x6000 | (n as u16) << 8 | (m as u16) << 4 | suffix | mode;
                        let (mut cpu, mut bus) = setup(opcode);
                        cpu.registers.r[m] = address;
                        let count = width.bytes() as usize;
                        let encoded = value.to_be_bytes();
                        bus.bytes[address as usize..address as usize + count]
                            .copy_from_slice(&encoded[4 - count..]);
                        let memory = bus.bytes.clone();
                        let mut expected = cpu.registers;
                        if update && n != m {
                            expected.r[m] = address + width.bytes();
                        }
                        expected.r[n] = signed_memory(value, width);
                        expected.pc = 0x102;
                        execute(&mut cpu, &mut bus, opcode);
                        assert_eq!(cpu.registers, expected);
                        assert_eq!(bus.bytes, memory);
                        trace(&bus, Some(read(address, width, AccessKind::Data)));

                        let opcode = 0x2000 | (n as u16) << 8 | (m as u16) << 4 | suffix | mode;
                        let (mut cpu, mut bus) = setup(opcode);
                        cpu.registers.r[m] = value;
                        cpu.registers.r[n] = address + if update { width.bytes() } else { 0 };
                        let stored = cpu.registers.r[m] & mask;
                        let mut expected = cpu.registers;
                        if update {
                            expected.r[n] = address;
                        }
                        expected.pc = 0x102;
                        bus.bytes[0x1ff..0x205].fill(0x5a);
                        let mut memory = bus.bytes.clone();
                        memory[address as usize..address as usize + count]
                            .copy_from_slice(&stored.to_be_bytes()[4 - count..]);
                        execute(&mut cpu, &mut bus, opcode);
                        assert_eq!(cpu.registers, expected);
                        assert_eq!(bus.bytes, memory);
                        trace(
                            &bus,
                            Some(Request {
                                address,
                                width,
                                kind: AccessKind::Data,
                                write: Some(stored),
                            }),
                        );
                        cases += 2;
                    }
                }
            }
        }
    }
    for base_register in 0..16 {
        for displacement in 0..16_u16 {
            for value in [0_u32, 0x7fff_7f7f, 0x8000_8080, 0xffff_ffff] {
                for (store, load, width) in
                    [(0x8000, 0x8400, Width::Byte), (0x8100, 0x8500, Width::Word)]
                {
                    let address = 0x240 + u32::from(displacement) * width.bytes();
                    let count = width.bytes() as usize;
                    let opcode = store | (base_register as u16) << 4 | displacement;
                    let (mut cpu, mut bus) = setup(opcode);
                    cpu.registers.r[0] = value;
                    cpu.registers.r[base_register] = 0x240;
                    let stored = cpu.registers.r[0] % (1 << (width.bytes() * 8));
                    let mut expected = cpu.registers;
                    expected.pc = 0x102;
                    let mut memory = bus.bytes.clone();
                    memory[address as usize..address as usize + count]
                        .copy_from_slice(&stored.to_be_bytes()[4 - count..]);
                    execute(&mut cpu, &mut bus, opcode);
                    assert_eq!(cpu.registers, expected);
                    assert_eq!(bus.bytes, memory);
                    trace(
                        &bus,
                        Some(Request {
                            address,
                            width,
                            kind: AccessKind::Data,
                            write: Some(stored),
                        }),
                    );
                    let opcode = load | (base_register as u16) << 4 | displacement;
                    let (mut cpu, mut bus) = setup(opcode);
                    cpu.registers.r[base_register] = 0x240;
                    bus.bytes[address as usize..address as usize + count]
                        .copy_from_slice(&value.to_be_bytes()[4 - count..]);
                    let memory = bus.bytes.clone();
                    let mut expected = cpu.registers;
                    expected.r[0] = signed_memory(value, width);
                    expected.pc = 0x102;
                    execute(&mut cpu, &mut bus, opcode);
                    assert_eq!(cpu.registers, expected);
                    assert_eq!(bus.bytes, memory);
                    trace(&bus, Some(read(address, width, AccessKind::Data)));
                    cases += 2;
                }
                for n in 0..16 {
                    let address = 0x240 + u32::from(displacement) * 4;
                    let opcode =
                        0x1000 | (n as u16) << 8 | (base_register as u16) << 4 | displacement;
                    let (mut cpu, mut bus) = setup(opcode);
                    cpu.registers.r[base_register] = value;
                    cpu.registers.r[n] = 0x240;
                    let stored = cpu.registers.r[base_register];
                    let mut expected = cpu.registers;
                    expected.pc = 0x102;
                    let mut memory = bus.bytes.clone();
                    memory[address as usize..address as usize + 4]
                        .copy_from_slice(&stored.to_be_bytes());
                    execute(&mut cpu, &mut bus, opcode);
                    assert_eq!(cpu.registers, expected);
                    assert_eq!(bus.bytes, memory);
                    trace(
                        &bus,
                        Some(Request {
                            address,
                            width: Width::Long,
                            kind: AccessKind::Data,
                            write: Some(stored),
                        }),
                    );
                    let opcode =
                        0x5000 | (n as u16) << 8 | (base_register as u16) << 4 | displacement;
                    let (mut cpu, mut bus) = setup(opcode);
                    cpu.registers.r[base_register] = 0x240;
                    bus.put_long(address as usize, value);
                    let memory = bus.bytes.clone();
                    let mut expected = cpu.registers;
                    expected.r[n] = value;
                    expected.pc = 0x102;
                    execute(&mut cpu, &mut bus, opcode);
                    assert_eq!(cpu.registers, expected);
                    assert_eq!(bus.bytes, memory);
                    trace(&bus, Some(read(address, Width::Long, AccessKind::Data)));
                    cases += 2;
                }
            }
        }
    }
    assert_eq!(cases, 49152);
    indexed_global_pc_matrix();
    for (opcode, base_register, base, address, destination) in [
        (0x801f, 1, 0xffff_fff8, 7, None),
        (0x811f, 1, 0xffff_fff0, 14, None),
        (0x121f, 2, 0xffff_fff0, 44, None),
        (0x841f, 1, 0xffff_fff8, 7, Some(0)),
        (0x851f, 1, 0xffff_fff0, 14, Some(0)),
        (0x521f, 1, 0xffff_fff0, 44, Some(2)),
        (0x0214, 0, 0xffff_fe00, 4, None),
        (0x0215, 0, 0xffff_fe00, 4, None),
        (0x0216, 0, 0xffff_fe00, 4, None),
        (0x021c, 0, 0xffff_fe00, 0, Some(2)),
        (0x021d, 0, 0xffff_fe00, 0, Some(2)),
        (0x021e, 0, 0xffff_fe00, 0, Some(2)),
        (0xc0ff, 16, 0xffff_ff80, 0x7f, None),
        (0xc1ff, 16, 0xffff_ff80, 0x17e, None),
        (0xc2ff, 16, 0xffff_ff80, 0x37c, None),
        (0xc4ff, 16, 0xffff_ff80, 0x7f, Some(0)),
        (0xc5ff, 16, 0xffff_ff80, 0x17e, Some(0)),
        (0xc6ff, 16, 0xffff_ff80, 0x37c, Some(0)),
    ] {
        let (mut cpu, mut bus, _, mut request) = addressing_fixture(opcode);
        if base_register == 16 {
            cpu.registers.gbr = base;
        } else {
            cpu.registers.r[base_register] = base;
        }
        request.address = address;
        let mut expected = cpu.registers;
        if let Some(destination) = destination {
            bus.bytes[address as usize..address as usize + request.width.bytes() as usize].fill(0);
            expected.r[destination] = 0;
        }
        expected.pc = 0x102;
        let memory = memory_after(&bus, request);
        execute(&mut cpu, &mut bus, opcode);
        assert_eq!(cpu.registers, expected);
        assert_eq!(bus.bytes, memory);
        trace(&bus, Some(request));
    }
    for (opcode, pointer) in [
        (0x2215, 2),
        (0x2216, 2),
        (0x6215, 1),
        (0x6216, 1),
        (0x811f, 1),
        (0x121f, 2),
        (0x851f, 1),
        (0x521f, 1),
        (0x0215, 0),
        (0x0216, 0),
        (0x021d, 0),
        (0x021e, 0),
        (0xc1ff, 16),
        (0xc2ff, 16),
        (0xc5ff, 16),
        (0xc6ff, 16),
    ] {
        let (mut cpu, mut bus, _, mut request) = addressing_fixture(opcode);
        if pointer == 16 {
            cpu.registers.gbr += 1;
        } else {
            cpu.registers.r[pointer] += 1;
        }
        request.address += 1;
        let initial = cpu.registers;
        let memory = bus.bytes.clone();
        assert_eq!(
            cpu.step(&mut bus),
            Err(Fault::AddressHandlingUnavailable(request))
        );
        assert_eq!(cpu.registers, initial);
        assert_eq!(bus.bytes, memory);
        assert_eq!(
            bus.begins,
            vec![read(0x100, Width::Word, AccessKind::Fetch)]
        );
        assert_eq!(bus.completed, bus.begins);
        let bytes = cpu.encode_state().unwrap();
        let mut restored = Cpu::default();
        restored.decode_state(&bytes).unwrap();
        assert_eq!(restored, cpu);
    }
    for (opcode, pointer, initial_pointer, final_pointer, address, write) in [
        (0x2114, 1, 0, 0xffff_ffff, 0xffff_ffff, Some(0)),
        (0x2115, 1, 0, 0xffff_fffe, 0xffff_fffe, Some(0)),
        (0x2116, 1, 0, 0xffff_fffc, 0xffff_fffc, Some(0)),
        (0x6214, 1, 0xffff_ffff, 0, 0xffff_ffff, None),
        (0x6215, 1, 0xffff_fffe, 0, 0xffff_fffe, None),
        (0x6216, 1, 0xffff_fffc, 0, 0xffff_fffc, None),
    ] {
        let (mut cpu, mut bus, _, mut request) = addressing_fixture(opcode);
        cpu.registers.r[pointer] = initial_pointer;
        request.address = address;
        request.write = write;
        let initial = cpu.registers;
        let memory = bus.bytes.clone();
        assert_eq!(
            cpu.step(&mut bus),
            Err(Fault::Bus {
                request,
                source: super::bus::TestError::OutsideMemory
            })
        );
        assert_eq!(cpu.registers, initial);
        assert_eq!(cpu.flight.unwrap().staged.r[pointer], final_pointer);
        assert_eq!(bus.bytes, memory);
        assert_eq!(
            bus.begins,
            vec![read(0x100, Width::Word, AccessKind::Fetch), request]
        );
        assert_eq!(
            bus.completed,
            vec![read(0x100, Width::Word, AccessKind::Fetch)]
        );
        let bytes = cpu.encode_state().unwrap();
        let mut restored = Cpu::default();
        restored.decode_state(&bytes).unwrap();
        assert_eq!(restored, cpu);
    }
    println!("MEMORY128_MATRIX_CASES={cases}");
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn status_vector_and_t_forms_preserve_unaffected_registers() {
    super::batch_control::run();
    for n in 0..16 {
        for value in [0_u32, 1, 0xf0, 0x3f3, 0xffff_ffff, 0x8000_0000] {
            for base in [0x0029, 0x400e, 0x402e] {
                let opcode = base | (n as u16) << 8;
                let (mut cpu, mut bus) = setup(opcode);
                cpu.registers.r[n] = value;
                cpu.registers.sr = 0x3f2 | (value & 1);
                let mut expected = cpu.registers;
                match base {
                    0x0029 => expected.r[n] = value & 1,
                    0x400e => expected.sr = value & 0x3f3,
                    0x402e => expected.vbr = value,
                    _ => unreachable!(),
                }
                expected.pc = 0x102;
                execute(&mut cpu, &mut bus, opcode);
                assert_eq!(cpu.registers, expected);
                trace(&bus, None);
            }
        }
    }
    for initial in [0x3f2, 0x3f3] {
        for opcode in [0x0008, 0x0018, 0x0009] {
            let (mut cpu, mut bus) = setup(opcode);
            cpu.registers.sr = initial;
            let mut expected = cpu.registers;
            expected.pc = 0x102;
            expected.sr = match opcode {
                0x0008 => 0x3f2,
                0x0018 => 0x3f3,
                _ => initial,
            };
            execute(&mut cpu, &mut bus, opcode);
            assert_eq!(cpu.registers, expected);
            trace(&bus, None);
        }
    }
}
