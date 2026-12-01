use crate::bus::{AccessKind, Request, Width};
use crate::decode::Operation;
use crate::{Destination, Flight};

impl Flight {
    pub(crate) fn uses_operands(&self) -> bool {
        self.opcode.is_some_and(|opcode| {
            let operation = crate::decode::form(opcode).and_then(|form| form.operation);
            (operation == Some(Operation::MacLong) && self.origin.sr & 2 == 0)
                || matches!(
                    operation,
                    Some(
                        Operation::MacWord
                            | Operation::TestAndSet
                            | Operation::AndMemory
                            | Operation::OrMemory
                            | Operation::TestMemory
                            | Operation::XorMemory
                    )
                )
        })
    }

    pub(super) fn execute_memory(&mut self, opcode: u16, operation: Operation) -> bool {
        match operation {
            Operation::TestAndSet => {
                self.read(
                    self.origin.r[usize::from((opcode >> 8) & 15)],
                    Width::Byte,
                    AccessKind::Data,
                    Destination::Tas,
                );
            }
            Operation::MacWord | Operation::MacLong => {
                let width = if operation == Operation::MacLong {
                    Width::Long
                } else {
                    Width::Word
                };
                let n = usize::from((opcode >> 8) & 15);
                let m = usize::from((opcode >> 4) & 15);
                for (index, register) in [n, m].into_iter().enumerate() {
                    self.read(
                        self.staged.r[register],
                        width,
                        AccessKind::Data,
                        Destination::Operand(index as u8),
                    );
                    self.staged.r[register] = self.staged.r[register].wrapping_add(width.bytes());
                }
            }
            Operation::AndMemory
            | Operation::OrMemory
            | Operation::TestMemory
            | Operation::XorMemory => {
                self.read(
                    self.origin.gbr.wrapping_add(self.origin.r[0]),
                    Width::Byte,
                    AccessKind::Data,
                    Destination::Operand(0),
                );
            }
            _ => return false,
        }
        true
    }

    pub(super) fn receive_operand(&mut self, index: u8, value: u32) {
        self.operands[usize::from(index)] = Some(value);
        let opcode = self.opcode.unwrap();
        let operation = crate::decode::form(opcode).unwrap().operation.unwrap();
        if matches!(operation, Operation::MacWord | Operation::MacLong) {
            if index == 1 {
                let product = if operation == Operation::MacLong {
                    i64::from(self.operands[0].unwrap() as i32) * i64::from(value as i32)
                } else {
                    i64::from(self.operands[0].unwrap() as u16 as i16)
                        * i64::from(value as u16 as i16)
                };
                if self.origin.sr & 2 == 0 {
                    let accumulator =
                        (u64::from(self.origin.mach) << 32) | u64::from(self.origin.macl);
                    let sum = accumulator.wrapping_add(product as u64);
                    self.staged.mach = (sum >> 32) as u32;
                    self.staged.macl = sum as u32;
                } else {
                    let sum = i64::from(self.origin.macl as i32) + product;
                    let saturated = sum.clamp(i64::from(i32::MIN), i64::from(i32::MAX));
                    self.staged.macl = saturated as u32;
                    self.staged.mach = self.origin.mach | u32::from(sum != saturated);
                }
            }
        } else if operation == Operation::TestMemory {
            self.staged.sr =
                (self.origin.sr & !1) | u32::from(value & u32::from(opcode as u8) == 0);
        } else {
            let immediate = u32::from(opcode as u8);
            let result = match operation {
                Operation::AndMemory => value & immediate,
                Operation::OrMemory => value | immediate,
                Operation::XorMemory => value ^ immediate,
                _ => unreachable!(),
            };
            self.push(
                Request {
                    address: self.origin.gbr.wrapping_add(self.origin.r[0]),
                    width: Width::Byte,
                    kind: AccessKind::Data,
                    write: Some(result),
                },
                Destination::None,
            );
        }
    }
}
