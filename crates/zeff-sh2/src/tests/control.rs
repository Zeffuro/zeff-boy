use super::bus::{TestBus, read, write};
use super::*;
use crate::bus::{AccessKind, Width};

fn setup(opcode: u16) -> (Cpu, TestBus) {
    let mut cpu = Cpu::default();
    cpu.registers.pc = 0x100;
    cpu.registers.r[15] = 0x300;
    cpu.registers.sr = 0x3f3;
    let mut bus = TestBus::default();
    bus.put_word(0x100, opcode);
    bus.put_word(0x102, 0x0009);
    (cpu, bus)
}

fn instruction(cpu: &mut Cpu, bus: &mut TestBus, opcode: u16, minimum_cycles: u8) {
    assert_eq!(
        cpu.step(bus),
        Ok(Step::Instruction {
            opcode,
            minimum_cycles
        })
    );
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn complete_decode_space_has_literal_counts_no_overlap_and_slot_denominator() {
    use crate::decode::{Classification, FORMS, classify};
    let expected = [
        [2200, 0, 1896],
        [4096, 0, 0],
        [3840, 0, 256],
        [3584, 0, 512],
        [864, 0, 3232],
        [4096, 0, 0],
        [4096, 0, 0],
        [4096, 0, 0],
        [2304, 0, 1792],
        [4096, 0, 0],
        [4096, 0, 0],
        [4096, 0, 0],
        [4096, 0, 0],
        [4096, 0, 0],
        [4096, 0, 0],
        [0, 0, 4096],
    ];
    let mut counts = [[0_u32; 3]; 16];
    let mut slot = [0_u32; 16];
    let mut memory_words = 0;
    let mut addressing_words = 0;
    let mut fingerprint = 0xcbf2_9ce4_8422_2325_u64;
    for opcode in 0..=u16::MAX {
        let matches: Vec<_> = FORMS
            .iter()
            .filter(|form| opcode & form.mask == form.value)
            .collect();
        assert!(matches.len() <= 1, "overlap at {opcode:04x}");
        let class = classify(opcode);
        let column = match class {
            Classification::Supported => 0,
            Classification::ValidUnsupported => 1,
            Classification::Illegal => 2,
        };
        counts[usize::from(opcode >> 12)][column] += 1;
        for byte in [
            column as u8,
            u8::from(matches.first().is_some_and(|form| form.slot_illegal)),
        ] {
            fingerprint = (fingerprint ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3);
        }
        if matches.first().is_some_and(|form| form.slot_illegal) {
            slot[usize::from(opcode >> 12)] += 1;
        }
        assert_eq!(matches.is_empty(), class == Classification::Illegal);
        if matches!(
            opcode & 0xf00f,
            0x2004 | 0x2005 | 0x2006 | 0x6004 | 0x6005 | 0x6006
        ) || matches!(opcode & 0xff00, 0x8000 | 0x8100 | 0x8400 | 0x8500)
            || matches!(opcode & 0xf000, 0x1000 | 0x5000)
        {
            assert_eq!(class, Classification::Supported);
            assert_eq!(matches[0].minimum_cycles, 1);
            assert!(!matches[0].slot_illegal);
            memory_words += 1;
        }
        if matches!(opcode & 0xf000, 0x9000 | 0xd000)
            || matches!(
                opcode & 0xf00f,
                0x0004 | 0x0005 | 0x0006 | 0x000c | 0x000d | 0x000e
            )
            || matches!(
                opcode & 0xff00,
                0xc000 | 0xc100 | 0xc200 | 0xc400 | 0xc500 | 0xc600 | 0xc700
            )
        {
            assert_eq!(class, Classification::Supported);
            assert_eq!(matches[0].minimum_cycles, 1);
            assert!(!matches[0].slot_illegal);
            addressing_words += 1;
        }
    }
    assert_eq!(counts, expected);
    assert_eq!(
        [0, 1, 2].map(|column| counts.iter().map(|row| row[column]).sum::<u32>()),
        [53752, 0, 11784]
    );
    assert_eq!(
        slot,
        [34, 0, 0, 0, 32, 0, 0, 0, 1024, 0, 4096, 4096, 256, 0, 0, 0]
    );
    assert_eq!(FORMS.len(), 142);
    assert_eq!(
        FORMS.iter().filter(|form| form.operation.is_some()).count(),
        142
    );
    assert_eq!(FORMS.iter().filter(|form| form.slot_illegal).count(), 13);
    assert_eq!(memory_words, 10752);
    assert_eq!(addressing_words, 11520);
    assert_eq!(fingerprint, 0x32cce5c4588e3479);
    println!("ADDRESSING160_DECODE={fingerprint:016x}");
    assert_eq!(slot.iter().sum::<u32>(), 9538);
    assert_eq!(
        slot.iter().sum::<u32>() + counts.iter().map(|row| row[2]).sum::<u32>(),
        21322
    );
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn every_signed_twelve_bit_branch_and_subroutine_displacement() {
    for raw in 0..4096_u16 {
        let signed = if raw < 2048 {
            i32::from(raw)
        } else {
            i32::from(raw) - 4096
        };
        let target = (0x104_i64 + i64::from(signed) * 2) as u32;
        for base in [0xa000, 0xb000] {
            let opcode = base | raw;
            let (mut cpu, mut bus) = setup(opcode);
            cpu.registers.pr = 0x456;
            let mut expected = cpu.registers;
            expected.pc = 0x102;
            if base == 0xb000 {
                expected.pr = 0x104;
            }
            instruction(&mut cpu, &mut bus, opcode, 2);
            assert_eq!(cpu.registers, expected);
            assert_eq!(cpu.pending_branch(), Some(target));
            instruction(&mut cpu, &mut bus, 0x0009, 1);
            expected.pc = target;
            assert_eq!(cpu.registers, expected);
            assert_eq!(cpu.pending_branch(), None);
            assert_eq!(
                bus.begins,
                vec![
                    read(0x100, Width::Word, AccessKind::Fetch),
                    read(0x102, Width::Word, AccessKind::Fetch),
                ]
            );
            assert_eq!(bus.completed, bus.begins);
        }
    }
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn register_jump_subroutine_and_return_capture_target_before_slot_mutation() {
    for n in 0..16 {
        for base in [0x402b, 0x400b] {
            let opcode = base | (n as u16) << 8;
            let (mut cpu, mut bus) = setup(opcode);
            cpu.registers.r[n] = 0x200;
            cpu.registers.pr = 0x222;
            let slot = 0xe001 | (n as u16) << 8;
            bus.put_word(0x102, slot);
            let mut expected = cpu.registers;
            expected.pc = 0x102;
            if base == 0x400b {
                expected.pr = 0x104;
            }
            instruction(&mut cpu, &mut bus, opcode, 2);
            assert_eq!(cpu.registers, expected);
            assert_eq!(cpu.pending_branch(), Some(0x200));
            instruction(&mut cpu, &mut bus, slot, 1);
            expected.r[n] = 1;
            expected.pc = 0x200;
            assert_eq!(cpu.registers, expected);
            assert_eq!(cpu.pending_branch(), None);
            assert_eq!(
                bus.begins,
                vec![
                    read(0x100, Width::Word, AccessKind::Fetch),
                    read(0x102, Width::Word, AccessKind::Fetch)
                ]
            );
        }
    }
    let (mut cpu, mut bus) = setup(0x000b);
    cpu.registers.pr = 0x200;
    instruction(&mut cpu, &mut bus, 0x000b, 2);
    cpu.registers.pr = 0x222;
    instruction(&mut cpu, &mut bus, 0x0009, 1);
    assert_eq!(cpu.registers.pc, 0x200);
    assert_eq!(cpu.registers.pr, 0x222);
    assert_eq!(cpu.pending_branch(), None);
    assert_eq!(
        bus.begins,
        vec![
            read(0x100, Width::Word, AccessKind::Fetch),
            read(0x102, Width::Word, AccessKind::Fetch)
        ]
    );
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn exception_return_masks_status_before_slot_and_restores_stack_pointer() {
    for status in [0_u32, 1, 0xffff_ffff, 0x8000_0000, 0x300] {
        let (mut cpu, mut bus) = setup(0x002b);
        bus.put_long(0x300, 0x200);
        bus.put_long(0x304, status);
        bus.put_word(0x102, 0x0029);
        let mut expected = cpu.registers;
        expected.pc = 0x102;
        expected.sr = status & 0x3f3;
        expected.r[15] = 0x308;
        instruction(&mut cpu, &mut bus, 0x002b, 4);
        assert_eq!(cpu.registers, expected);
        assert_eq!(cpu.pending_branch(), Some(0x200));
        instruction(&mut cpu, &mut bus, 0x0029, 1);
        expected.pc = 0x200;
        expected.r[0] = status & 1;
        assert_eq!(cpu.registers, expected);
        assert_eq!(cpu.pending_branch(), None);
        assert_eq!(
            bus.begins,
            vec![
                read(0x100, Width::Word, AccessKind::Fetch),
                read(0x300, Width::Long, AccessKind::Stack),
                read(0x304, Width::Long, AccessKind::Stack),
                read(0x102, Width::Word, AccessKind::Fetch),
            ]
        );
    }
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn all_trap_vectors_stack_following_pc_and_status_in_order() {
    for vector in 0..=255_u8 {
        let opcode = 0xc300 | u16::from(vector);
        let (mut cpu, mut bus) = setup(opcode);
        bus.bytes.resize(0x1000, 0);
        cpu.registers.vbr = 0x400;
        let vector_address = 0x400 + u32::from(vector) * 4;
        bus.put_long(vector_address as usize, 0x900);
        let mut expected = cpu.registers;
        expected.pc = 0x900;
        expected.r[15] = 0x2f8;
        assert_eq!(cpu.step(&mut bus), Ok(Step::Exception { opcode, vector }));
        assert_eq!(cpu.registers, expected);
        assert_eq!(cpu.instruction_minima(), 8);
        assert_eq!(bus.long(0x2fc), 0x3f3);
        assert_eq!(bus.long(0x2f8), 0x102);
        assert_eq!(
            bus.begins,
            vec![
                read(0x100, Width::Word, AccessKind::Fetch),
                write(0x2fc, 0x3f3, AccessKind::Stack),
                write(0x2f8, 0x102, AccessKind::Stack),
                read(vector_address, Width::Long, AccessKind::Vector),
            ]
        );
        assert_eq!(bus.completed, bus.begins);
    }
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn illegal_and_slot_illegal_stack_distinct_pcs_before_capability_dispatch() {
    for opcode in [0x0000, 0x003b, 0xffff, 0x4014, 0x0042, 0x8c00, 0x8e00] {
        let (mut cpu, mut bus) = setup(opcode);
        bus.put_long(0x10, 0x200);
        let mut expected = cpu.registers;
        expected.pc = 0x200;
        expected.r[15] = 0x2f8;
        assert_eq!(
            cpu.step(&mut bus),
            Ok(Step::Exception { opcode, vector: 4 })
        );
        assert_eq!(cpu.registers, expected);
        assert_eq!(
            bus.begins,
            vec![
                read(0x100, Width::Word, AccessKind::Fetch),
                write(0x2fc, 0x3f3, AccessKind::Stack),
                write(0x2f8, 0x100, AccessKind::Stack),
                read(0x10, Width::Long, AccessKind::Vector),
            ]
        );
    }
    for opcode in [
        0x402b, 0x400b, 0xa000, 0xb000, 0x000b, 0x002b, 0x8900, 0x8b00, 0x8d00, 0x8f00, 0xc300,
        0x0003, 0x0023, 0x0000, 0xffff,
    ] {
        let (mut cpu, mut bus) = setup(0xa07e);
        bus.put_word(0x102, opcode);
        bus.put_long(0x18, 0x220);
        instruction(&mut cpu, &mut bus, 0xa07e, 2);
        assert_eq!(cpu.pending_branch(), Some(0x200));
        let mut expected = cpu.registers;
        expected.pc = 0x220;
        expected.r[15] = 0x2f8;
        assert_eq!(
            cpu.step(&mut bus),
            Ok(Step::Exception { opcode, vector: 6 })
        );
        assert_eq!(cpu.registers, expected);
        assert_eq!(cpu.pending_branch(), None);
        assert_eq!(
            bus.begins,
            vec![
                read(0x100, Width::Word, AccessKind::Fetch),
                read(0x102, Width::Word, AccessKind::Fetch),
                write(0x2fc, 0x3f3, AccessKind::Stack),
                write(0x2f8, 0x200, AccessKind::Stack),
                read(0x18, Width::Long, AccessKind::Vector),
            ]
        );
    }
}

#[cfg_attr(not(target_arch = "wasm32"), test)]
#[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
fn valid_unsupported_stops_without_guest_exception_and_pc_relative_stays_slot_allowed() {
    for (target, word_base, long_base) in [
        (0x200_u32, 0x202_u32, 0x200_u32),
        (0x202, 0x204, 0x204),
        (0xffff_fffc, 0xffff_fffe, 0xffff_fffc),
        (0xffff_fffe, 0, 0),
    ] {
        for (opcode, address, width) in [
            (0x9001, word_base.wrapping_add(2), Some(Width::Word)),
            (0xd001, long_base.wrapping_add(4), Some(Width::Long)),
            (0xc701, long_base.wrapping_add(4), None),
        ] {
            let (mut cpu, mut bus) = setup(0x402b);
            cpu.registers.r[0] = target;
            bus.put_word(0x102, opcode);
            if let Some(width) = width {
                let count = width.bytes() as usize;
                bus.bytes[address as usize..address as usize + count].fill(0x80);
            }
            instruction(&mut cpu, &mut bus, 0x402b, 2);
            let mut expected = cpu.registers;
            expected.pc = target;
            expected.r[0] = match width {
                Some(Width::Word) => 0xffff_8080,
                Some(Width::Long) => 0x8080_8080,
                _ => address,
            };
            instruction(&mut cpu, &mut bus, opcode, 1);
            assert_eq!(cpu.registers, expected);
            assert_eq!(cpu.pending_branch(), None);
            let mut requests = vec![
                read(0x100, Width::Word, AccessKind::Fetch),
                read(0x102, Width::Word, AccessKind::Fetch),
            ];
            if let Some(width) = width {
                requests.push(read(address, width, AccessKind::Data));
            }
            assert_eq!(bus.begins, requests);
            assert_eq!(bus.completed, requests);
        }
    }
    for (pc, word, long) in [(0xffff_fffc, 0, 0), (0xffff_fffe, 2, 0)] {
        for (opcode, address, width) in [
            (0x9000, word, Some(Width::Word)),
            (0xd000, long, Some(Width::Long)),
            (0xc700, long, None),
        ] {
            let origin = Registers {
                pc,
                ..Registers::default()
            };
            let mut flight = Flight::instruction(origin, None);
            flight.decode_opcode(opcode).unwrap();
            assert_eq!(flight.staged.pc, pc.wrapping_add(2));
            if let Some(width) = width {
                assert_eq!(
                    flight.transfers[1].unwrap().request,
                    read(address, width, AccessKind::Data)
                );
            } else {
                assert_eq!(flight.count, 1);
                assert_eq!(flight.staged.r[0], address);
            }
        }
    }
    for (target, opcode, address, width, aligned) in [
        (0x201, 0x9000, 0x203, Width::Word, false),
        (0xffff_fffc, 0x9000, 0xffff_fffe, Width::Word, true),
        (0xffff_fffc, 0xd000, 0xffff_fffc, Width::Long, true),
    ] {
        let (mut cpu, mut bus) = setup(0x402b);
        cpu.registers.r[0] = target;
        bus.put_word(0x102, opcode);
        instruction(&mut cpu, &mut bus, 0x402b, 2);
        let initial = cpu.registers;
        let request = read(address, width, AccessKind::Data);
        let fault = if aligned {
            Fault::Bus {
                request,
                source: super::bus::TestError::OutsideMemory,
            }
        } else {
            Fault::AddressHandlingUnavailable(request)
        };
        assert_eq!(cpu.step(&mut bus), Err(fault));
        assert_eq!(cpu.registers, initial);
        assert_eq!(cpu.pending_branch(), Some(target));
        assert_eq!(cpu.instruction_minima(), 2);
        let fetches = vec![
            read(0x100, Width::Word, AccessKind::Fetch),
            read(0x102, Width::Word, AccessKind::Fetch),
        ];
        assert_eq!(bus.completed, fetches);
        let mut begins = fetches;
        if aligned {
            begins.push(request);
        }
        assert_eq!(bus.begins, begins);
        let bytes = cpu.encode_state().unwrap();
        let mut restored = Cpu::default();
        restored.decode_state(&bytes).unwrap();
        assert_eq!(restored, cpu);
        let frozen = bus.clone();
        assert_eq!(restored.step(&mut bus), Err(Fault::Halted));
        assert_eq!(bus, frozen);
    }
    {
        let opcode = 0x000f;
        let (mut cpu, mut bus) = setup(opcode);
        let expected = cpu.registers;
        assert_eq!(
            cpu.step(&mut bus),
            Err(Fault::UnsupportedInstruction { pc: 0x100, opcode })
        );
        assert_eq!(cpu.registers, expected);
        assert_eq!(
            bus.begins,
            vec![read(0x100, Width::Word, AccessKind::Fetch)]
        );
        assert!(cpu.halted());
        let bus_before = bus.clone();
        assert_eq!(cpu.step(&mut bus), Err(Fault::Halted));
        assert_eq!(bus, bus_before);
    }
    for opcode in super::operations::ADDRESSING_OPCODES {
        let (mut cpu, mut bus, mut expected, mut request) =
            super::operations::addressing_fixture(opcode);
        bus.put_word(0x100, 0xa07e);
        bus.put_word(0x102, opcode);
        if opcode == 0x92ff {
            request.address = 0x400;
        }
        if opcode == 0xd2ff {
            request.address = 0x5fc;
        }
        let memory = super::operations::memory_after(&bus, request);
        instruction(&mut cpu, &mut bus, 0xa07e, 2);
        assert_eq!(cpu.pending_branch(), Some(0x200));
        expected.pc = 0x200;
        instruction(&mut cpu, &mut bus, opcode, 1);
        assert_eq!(cpu.registers, expected);
        assert_eq!(cpu.pending_branch(), None);
        assert_eq!(cpu.instruction_minima(), 3);
        assert_eq!(bus.bytes, memory);
        assert_eq!(
            bus.begins,
            vec![
                read(0x100, Width::Word, AccessKind::Fetch),
                read(0x102, Width::Word, AccessKind::Fetch),
                request
            ]
        );
        assert_eq!(bus.completed, bus.begins);
    }
}
