use super::bus::{TestBus, TestError};
use super::*;
use crate::bus::{AccessKind, Bus, Reply, Request, TasReply, Width};

#[derive(Clone, Debug, PartialEq, Eq)]
struct AtomicBus {
    memory: TestBus,
    owner: Option<(u32, Option<u8>)>,
    cache: Option<(u32, u8)>,
    read_wait: bool,
    write_wait: bool,
    fail_read: bool,
    fail_write: bool,
    bad_token: bool,
    unsupported_poll: bool,
    starts: u32,
    reads: u32,
    writes: u32,
    polls: u32,
    blocked: u32,
}

impl AtomicBus {
    fn advance(&mut self) -> TasReply<TestError> {
        let (address, mut old) = self.owner.unwrap();
        if old.is_none() {
            if self.read_wait {
                self.read_wait = false;
                return TasReply::Pending {
                    token: 0x425,
                    wait_ticks: 3,
                };
            }
            if self.fail_read {
                self.owner = None;
                return TasReply::Fault(TestError::Injected);
            }
            let Some(byte) = self.memory.bytes.get(address as usize).copied() else {
                self.owner = None;
                return TasReply::Fault(TestError::OutsideMemory);
            };
            self.reads += 1;
            old = Some(byte);
            self.owner = Some((address, old));
        }
        if self.write_wait {
            self.write_wait = false;
            return TasReply::Pending {
                token: 0x425,
                wait_ticks: 3,
            };
        }
        if self.fail_write {
            self.owner = None;
            return TasReply::Fault(TestError::Injected);
        }
        let old = old.unwrap();
        self.memory.bytes[address as usize] = old | 0x80;
        if let Some((cached, byte)) = &mut self.cache
            && *cached == address
        {
            *byte = old | 0x80;
        }
        self.writes += 1;
        self.owner = None;
        TasReply::Ready(old)
    }

    fn competing_write(&mut self, address: usize, value: u8) -> bool {
        if self.owner.is_some() {
            self.blocked += 1;
            return false;
        }
        self.memory.bytes[address] = value;
        true
    }
}

impl Bus for AtomicBus {
    type Error = TestError;
    fn binding(&self) -> u64 {
        self.memory.binding
    }
    fn begin(&mut self, request: Request) -> Reply<TestError> {
        assert!(self.owner.is_none());
        self.memory.begin(request)
    }
    fn poll(&mut self, request: Request, token: u64) -> Reply<TestError> {
        assert!(self.owner.is_none());
        self.memory.poll(request, token)
    }
    fn begin_tas(&mut self, address: u32) -> TasReply<TestError> {
        if self.owner.is_some() {
            return TasReply::Unsupported;
        }
        self.starts += 1;
        self.owner = Some((address, None));
        self.advance()
    }
    fn poll_tas(&mut self, address: u32, token: u64) -> TasReply<TestError> {
        assert_eq!(self.owner.unwrap().0, address);
        assert_eq!(token, 0x425);
        if self.unsupported_poll {
            return TasReply::Unsupported;
        }
        self.polls += 1;
        if self.bad_token {
            return TasReply::Pending {
                token: token + 1,
                wait_ticks: 3,
            };
        }
        self.advance()
    }
}

thread_local! { static RECEIPT: std::cell::Cell<(u64,u64)> = const { std::cell::Cell::new((0xcbf29ce484222325,0)) }; }

fn setup(n: usize, old: u8, sr: u32) -> (Cpu, AtomicBus, u16) {
    let opcode = 0x401b | ((n as u16) << 8);
    let mut cpu = Cpu::default();
    cpu.registers.pc = 0x100;
    cpu.registers.sr = sr;
    cpu.registers.r = std::array::from_fn(|index| 0x1234_0000 + index as u32);
    cpu.registers.r[n] = 0x201;
    let mut memory = TestBus::default();
    memory.put_word(0x100, opcode);
    memory.bytes[0x201] = old;
    (
        cpu,
        AtomicBus {
            memory,
            owner: None,
            cache: Some((0x201, 0x55)),
            read_wait: false,
            write_wait: false,
            fail_read: false,
            fail_write: false,
            bad_token: false,
            unsupported_poll: false,
            starts: 0,
            reads: 0,
            writes: 0,
            polls: 0,
            blocked: 0,
        },
        opcode,
    )
}

fn checkpoint(cpu: &Cpu, bus: &AtomicBus) -> Cpu {
    let bytes = cpu.encode_state().unwrap();
    assert_eq!(&bytes[8..12], &[1, 0, 0, 0]);
    let mut copy = Cpu::default();
    copy.decode_state(&bytes).unwrap();
    assert_eq!(copy, *cpu);
    assert_eq!(copy.encode_state().unwrap(), bytes);
    RECEIPT.with(|slot| {
        let (mut hash, count) = slot.get();
        for byte in super::legacy_bytes(cpu).iter().chain(&bus.memory.bytes) {
            hash = (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3);
        }
        slot.set((hash, count + 1));
    });
    copy
}

fn completed(cpu: &mut Cpu, bus: &mut AtomicBus, opcode: u16) {
    assert_eq!(
        cpu.step(bus),
        Ok(Step::Instruction {
            opcode,
            minimum_cycles: 4
        })
    );
    assert!(!cpu.halted());
    assert!(!cpu.instruction_pending());
    assert!(bus.owner.is_none());
    checkpoint(cpu, bus);
}

fn numeric_and_cache() {
    for n in [0, 3, 15] {
        for old in [0, 1, 0x7f, 0x80, 0xff] {
            for sr in [0x3f2, 0x3f3] {
                let (mut cpu, mut bus, opcode) = setup(n, old, sr);
                let mut expected = cpu.registers;
                expected.pc += 2;
                expected.sr = (sr & !1) | u32::from(old == 0);
                let mut memory = bus.memory.bytes.clone();
                memory[0x201] = old | 0x80;
                completed(&mut cpu, &mut bus, opcode);
                assert_eq!(cpu.registers, expected);
                assert_eq!(bus.memory.bytes, memory);
                assert_eq!(bus.cache, Some((0x201, old | 0x80)));
                assert_eq!((bus.starts, bus.reads, bus.writes), (1, 1, 1));
                assert_eq!(bus.memory.begins.len(), 1);
                assert_eq!(bus.memory.begins[0].kind, AccessKind::Fetch);
            }
        }
    }
}

fn waits_and_competitors() {
    for old in [0, 0x80] {
        for (read_wait, write_wait) in [(true, false), (false, true), (true, true)] {
            let (mut cpu, mut bus, opcode) = setup(3, old, 0x3f3);
            let initial = cpu.registers;
            bus.read_wait = read_wait;
            bus.write_wait = write_wait;
            let expected_request = Request {
                address: 0x201,
                width: Width::Byte,
                kind: AccessKind::Data,
                write: None,
            };
            assert_eq!(
                cpu.step(&mut bus),
                Ok(Step::Waiting {
                    request: expected_request,
                    token: 0x425
                })
            );
            let mut other = checkpoint(&cpu, &bus);
            let mut other_bus = bus.clone();
            for _ in 0..3 {
                assert_eq!(cpu.registers, initial);
                let before = bus.clone();
                assert_eq!(cpu.begin_reset(ResetKind::Manual), Err(Fault::ResetBusy));
                assert_eq!(bus, before);
                assert!(!bus.competing_write(0x201, 0x77));
                assert!(!other_bus.competing_write(0x201, 0x77));
                assert_eq!(bus.memory.bytes[0x201], old);
                let result = cpu.step(&mut bus);
                assert_eq!(other.step(&mut other_bus), result);
                assert_eq!(other, cpu);
                assert_eq!(other_bus, bus);
                checkpoint(&cpu, &bus);
                if matches!(result, Ok(Step::Instruction { .. })) {
                    break;
                }
            }
            assert!(!cpu.instruction_pending());
            assert_eq!((bus.starts, bus.reads, bus.writes), (1, 1, 1));
            assert_eq!(
                cpu.wait_ticks(),
                if read_wait && write_wait { 6 } else { 3 }
            );
            assert_eq!(bus.cache, Some((0x201, old | 0x80)));
            assert!(bus.competing_write(0x201, 0x77));
            assert_eq!(bus.memory.bytes[0x201], 0x77);
            assert_eq!(cpu.instruction_minima(), 4);
            assert_eq!(cpu.registers.pc, 0x102);
            assert_eq!(cpu.registers.sr & 1, u32::from(old == 0));
            assert_eq!(opcode, 0x431b);
        }
    }
    let (mut cpu, mut bus, opcode) = setup(3, 0, 0x3f3);
    bus.memory.put_word(0x100, 0xa07e);
    bus.memory.put_word(0x102, opcode);
    assert!(matches!(
        cpu.step(&mut bus),
        Ok(Step::Instruction { opcode: 0xa07e, .. })
    ));
    bus.write_wait = true;
    assert!(matches!(cpu.step(&mut bus), Ok(Step::Waiting { .. })));
    let mut other = checkpoint(&cpu, &bus);
    let mut other_bus = bus.clone();
    completed(&mut cpu, &mut bus, opcode);
    completed(&mut other, &mut other_bus, opcode);
    assert_eq!(other, cpu);
    assert_eq!(other_bus, bus);
    assert_eq!(cpu.registers.pc, 0x200);
    assert_eq!(cpu.pending_branch(), None);
}

fn failures() {
    for write_fault in [false, true] {
        let (mut cpu, mut bus, _) = setup(3, 0, 0x3f3);
        let initial = cpu.registers;
        if write_fault {
            bus.fail_write = true;
            bus.write_wait = true;
        } else {
            bus.fail_read = true;
            bus.read_wait = true;
        }
        assert!(matches!(cpu.step(&mut bus), Ok(Step::Waiting { .. })));
        assert!(matches!(
            cpu.step(&mut bus),
            Err(Fault::Bus {
                source: TestError::Injected,
                ..
            })
        ));
        assert_eq!(cpu.registers, initial);
        assert!(bus.owner.is_none());
        assert_eq!((bus.reads, bus.writes), (u32::from(write_fault), 0));
        assert_eq!(bus.memory.bytes[0x201], 0);
        assert_eq!(bus.cache, Some((0x201, 0x55)));
        let mut copy = checkpoint(&cpu, &bus);
        let before = bus.clone();
        assert_eq!(copy.step(&mut bus), Err(Fault::Halted));
        assert_eq!(bus, before);
        copy.begin_reset(ResetKind::Manual).unwrap();
    }
    for unsupported in [false, true] {
        let (mut cpu, mut bus, _) = setup(3, 0, 0x3f3);
        bus.write_wait = true;
        assert!(matches!(cpu.step(&mut bus), Ok(Step::Waiting { .. })));
        let paired = checkpoint(&cpu, &bus);
        let paired_bus = bus.clone();
        if unsupported {
            bus.unsupported_poll = true;
        } else {
            bus.bad_token = true;
        }
        if unsupported {
            assert!(matches!(
                cpu.step(&mut bus),
                Err(Fault::AtomicHandlingUnavailable(_))
            ));
        } else {
            assert_eq!(
                cpu.step(&mut bus),
                Err(Fault::ChangedToken {
                    expected: 0x425,
                    actual: 0x426
                })
            );
        }
        assert!(bus.owner.is_some());
        assert_eq!(cpu.begin_reset(ResetKind::Manual), Err(Fault::ResetBusy));
        let mut copy = checkpoint(&cpu, &bus);
        let before = bus.clone();
        assert_eq!(copy.step(&mut bus), Err(Fault::Halted));
        assert_eq!(bus, before);
        let mut copy = paired;
        let mut bus = paired_bus;
        completed(&mut copy, &mut bus, 0x431b);
        assert_eq!((bus.reads, bus.writes), (1, 1));
    }
    let (mut cpu, mut bus, _) = setup(3, 0, 0x3f3);
    bus.write_wait = true;
    assert!(matches!(cpu.step(&mut bus), Ok(Step::Waiting { .. })));
    let old_binding = bus.memory.binding;
    bus.memory.binding += 1;
    let before = bus.clone();
    assert_eq!(
        cpu.step(&mut bus),
        Err(Fault::BusBinding {
            expected: old_binding,
            actual: old_binding + 1
        })
    );
    assert_eq!(bus, before);
    assert_eq!(cpu.begin_reset(ResetKind::Manual), Err(Fault::ResetBusy));
    bus.memory.binding = old_binding;
    let original = cpu.registers;
    cpu.registers.r[1] ^= 1;
    let before = bus.clone();
    assert_eq!(cpu.step(&mut bus), Err(Fault::BoundaryChanged));
    assert_eq!(bus, before);
    cpu.registers = original;
    completed(&mut cpu, &mut bus, 0x431b);
}

fn unavailable_and_completed_state() {
    let (mut cpu, mut bus, opcode) = setup(3, 0, 0x3f3);
    let initial = cpu.registers;
    let before = bus.memory.bytes.clone();
    assert!(matches!(
        cpu.step(&mut bus.memory),
        Err(Fault::AtomicHandlingUnavailable(_))
    ));
    assert_eq!(cpu.registers, initial);
    assert_eq!(bus.memory.bytes, before);
    assert_eq!(bus.memory.begins.len(), 1);
    checkpoint(&cpu, &bus);
    cpu.begin_reset(ResetKind::Manual).unwrap();

    let (mut cpu, mut bus, _) = setup(3, 0, 0x3f3);
    let initial = cpu.registers;
    cpu.instruction_minima = u64::MAX;
    assert_eq!(cpu.step(&mut bus), Err(Fault::ClockOverflow));
    assert_eq!(cpu.registers, initial);
    assert_eq!(bus.memory.bytes[0x201], 0x80);
    assert!(bus.owner.is_none());
    let mut copy = checkpoint(&cpu, &bus);
    let before = bus.clone();
    assert_eq!(copy.step(&mut bus), Err(Fault::Halted));
    assert_eq!(bus, before);
    let bytes = cpu.encode_state().unwrap();
    let at = bytes
        .windows(8)
        .position(|part| part == b"SH2MEM01")
        .unwrap();
    let mut forged = bytes.clone();
    forged[at + 9..at + 13].copy_from_slice(&0x100_u32.to_le_bytes());
    assert_eq!(copy.decode_state(&forged), Err(StateError::InvalidState));
    assert_eq!(copy, cpu);
    copy.begin_reset(ResetKind::Manual).unwrap();

    let (mut cpu, mut bus, _) = setup(3, 0, 0x3f3);
    bus.write_wait = true;
    assert!(matches!(cpu.step(&mut bus), Ok(Step::Waiting { .. })));
    let bytes = cpu.encode_state().unwrap();
    let at = bytes
        .windows(8)
        .position(|part| part == b"SH2MEM01")
        .unwrap();
    let mut forged = bytes[..at + 8].to_vec();
    forged.push(1);
    forged.extend_from_slice(&0_u32.to_le_bytes());
    forged.push(0);
    forged.extend_from_slice(&bytes[bytes.len() - 9..]);
    let before = cpu.clone();
    assert_eq!(cpu.decode_state(&forged), Err(StateError::InvalidState));
    assert_eq!(cpu, before);
    for length in at..bytes.len() {
        assert!(cpu.decode_state(&bytes[..length]).is_err());
        assert_eq!(cpu, before);
    }
    assert_eq!(opcode, 0x431b);
}

pub(super) fn run() {
    RECEIPT.with(|slot| slot.set((0xcbf29ce484222325, 0)));
    numeric_and_cache();
    waits_and_competitors();
    failures();
    unavailable_and_completed_state();
    RECEIPT.with(|slot| {
        let (hash, count) = slot.get();
        #[cfg(not(target_arch = "wasm32"))]
        println!("SH2_425_ATOMICPREFIX={hash:016x}/{count}");
        #[cfg(target_arch = "wasm32")]
        wasm_bindgen_test::console_log!("SH2_425_ATOMICPREFIX={hash:016x}/{count}");
    });
}
