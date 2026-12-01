mod arithmetic;
mod control;
mod memory;
use crate::bus::{AccessKind, Request, Width};
use crate::decode::Operation;
use crate::{Destination, Flight, SR_MASK};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Unsupported {
    pub pc: u32,
    pub opcode: u16,
}

impl Flight {
    pub(crate) fn exception(&mut self, vector: u8, return_pc: u32) {
        self.vector = Some(vector);
        self.next_branch = None;
        let sp = self.origin.r[15];
        self.staged.r[15] = sp.wrapping_sub(8);
        self.write(sp.wrapping_sub(4), self.origin.sr);
        self.write(sp.wrapping_sub(8), return_pc);
        self.read(
            self.origin.vbr.wrapping_add(u32::from(vector) * 4),
            Width::Long,
            AccessKind::Vector,
            Destination::Pc,
        );
    }

    pub(crate) fn decode_opcode(&mut self, opcode: u16) -> Result<(), Unsupported> {
        self.opcode = Some(opcode);
        let form = crate::decode::form(opcode);
        if let Some(target) = self.slot_target
            && form.is_none_or(|form| form.slot_illegal)
        {
            self.exception(6, target);
            return Ok(());
        }
        let Some(form) = form else {
            self.exception(4, self.origin.pc);
            return Ok(());
        };
        let Some(operation) = form.operation else {
            return Err(Unsupported {
                pc: self.origin.pc,
                opcode,
            });
        };
        if operation == Operation::MacLong && self.origin.sr & 2 != 0 {
            return Err(Unsupported {
                pc: self.origin.pc,
                opcode,
            });
        }
        self.exclude_next = crate::interrupt::excludes_following(operation);
        self.minimum_cycles = form.minimum_cycles;
        self.staged.pc = self.slot_target.unwrap_or(self.origin.pc.wrapping_add(2));
        let n = usize::from((opcode >> 8) & 15);
        let m = usize::from((opcode >> 4) & 15);
        let immediate = i32::from(opcode as u8 as i8) as u32;
        let r = self.origin.r;
        match operation {
            Operation::Nop => (),
            Operation::Sleep => self.sleep = true,
            Operation::MovImmediate => self.staged.r[n] = immediate,
            Operation::MovRegister => self.staged.r[n] = r[m],
            Operation::SwapByte => {
                self.staged.r[n] =
                    (r[m] & 0xffff_0000) | ((r[m] & 0xff) << 8) | ((r[m] >> 8) & 0xff);
            }
            Operation::SwapWord => self.staged.r[n] = r[m].rotate_left(16),
            Operation::Extract => self.staged.r[n] = (r[m] << 16) | (r[n] >> 16),
            Operation::ExtendSignedByte => self.staged.r[n] = i32::from(r[m] as u8 as i8) as u32,
            Operation::ExtendSignedWord => self.staged.r[n] = i32::from(r[m] as u16 as i16) as u32,
            Operation::ExtendUnsignedByte => self.staged.r[n] = r[m] & 0xff,
            Operation::ExtendUnsignedWord => self.staged.r[n] = r[m] & 0xffff,
            Operation::AddImmediate => self.staged.r[n] = r[n].wrapping_add(immediate),
            Operation::AddRegister => self.staged.r[n] = r[n].wrapping_add(r[m]),
            Operation::SubRegister => self.staged.r[n] = r[n].wrapping_sub(r[m]),
            Operation::AddCarry => {
                let (sum, first) = r[n].overflowing_add(r[m]);
                let (result, second) = sum.overflowing_add(self.origin.sr & 1);
                self.staged.r[n] = result;
                self.staged.sr = (self.origin.sr & !1) | u32::from(first || second);
            }
            Operation::AddOverflow => {
                let (result, overflow) = (r[n] as i32).overflowing_add(r[m] as i32);
                self.staged.r[n] = result as u32;
                self.staged.sr = (self.origin.sr & !1) | u32::from(overflow);
            }
            Operation::SubCarry | Operation::NegateCarry => {
                let left = if operation == Operation::SubCarry {
                    r[n]
                } else {
                    0
                };
                let (difference, first) = left.overflowing_sub(r[m]);
                let (result, second) = difference.overflowing_sub(self.origin.sr & 1);
                self.staged.r[n] = result;
                self.staged.sr = (self.origin.sr & !1) | u32::from(first || second);
            }
            Operation::SubOverflow => {
                let (result, overflow) = (r[n] as i32).overflowing_sub(r[m] as i32);
                self.staged.r[n] = result as u32;
                self.staged.sr = (self.origin.sr & !1) | u32::from(overflow);
            }
            Operation::Negate => self.staged.r[n] = r[m].wrapping_neg(),
            Operation::TestRegister => {
                self.staged.sr = (self.origin.sr & !1) | u32::from(r[n] & r[m] == 0);
            }
            Operation::AndRegister => self.staged.r[n] = r[n] & r[m],
            Operation::XorRegister => self.staged.r[n] = r[n] ^ r[m],
            Operation::OrRegister => self.staged.r[n] = r[n] | r[m],
            Operation::NotRegister => self.staged.r[n] = !r[m],
            Operation::TestImmediate => {
                self.staged.sr =
                    (self.origin.sr & !1) | u32::from(r[0] & u32::from(opcode as u8) == 0);
            }
            Operation::AndImmediate => self.staged.r[0] = r[0] & u32::from(opcode as u8),
            Operation::XorImmediate => self.staged.r[0] = r[0] ^ u32::from(opcode as u8),
            Operation::OrImmediate => self.staged.r[0] = r[0] | u32::from(opcode as u8),
            Operation::RotateLeft
            | Operation::RotateRight
            | Operation::RotateCarryLeft
            | Operation::RotateCarryRight
            | Operation::ShiftArithmeticLeft
            | Operation::ShiftArithmeticRight
            | Operation::ShiftLeft
            | Operation::ShiftRight => {
                let left = matches!(
                    operation,
                    Operation::RotateLeft
                        | Operation::RotateCarryLeft
                        | Operation::ShiftArithmeticLeft
                        | Operation::ShiftLeft
                );
                let t = if left { r[n] >> 31 } else { r[n] & 1 };
                self.staged.r[n] = match operation {
                    Operation::RotateLeft => r[n].rotate_left(1),
                    Operation::RotateRight => r[n].rotate_right(1),
                    Operation::RotateCarryLeft => (r[n] << 1) | (self.origin.sr & 1),
                    Operation::RotateCarryRight => (r[n] >> 1) | ((self.origin.sr & 1) << 31),
                    Operation::ShiftArithmeticRight => ((r[n] as i32) >> 1) as u32,
                    _ if left => r[n] << 1,
                    _ => r[n] >> 1,
                };
                self.staged.sr = (self.origin.sr & !1) | t;
            }
            Operation::ShiftLeft2 => self.staged.r[n] = r[n] << 2,
            Operation::ShiftRight2 => self.staged.r[n] = r[n] >> 2,
            Operation::ShiftLeft8 => self.staged.r[n] = r[n] << 8,
            Operation::ShiftRight8 => self.staged.r[n] = r[n] >> 8,
            Operation::ShiftLeft16 => self.staged.r[n] = r[n] << 16,
            Operation::ShiftRight16 => self.staged.r[n] = r[n] >> 16,
            Operation::CompareEqual => {
                self.staged.sr = (self.origin.sr & !1) | u32::from(r[n] == r[m])
            }
            Operation::CompareImmediate
            | Operation::CompareHigherOrSame
            | Operation::CompareGreaterOrEqual
            | Operation::CompareHigher
            | Operation::CompareGreater
            | Operation::CompareNonnegative
            | Operation::ComparePositive => {
                let condition = match operation {
                    Operation::CompareImmediate => r[0] == immediate,
                    Operation::CompareHigherOrSame => r[n] >= r[m],
                    Operation::CompareGreaterOrEqual => (r[n] as i32) >= (r[m] as i32),
                    Operation::CompareHigher => r[n] > r[m],
                    Operation::CompareGreater => (r[n] as i32) > (r[m] as i32),
                    Operation::CompareNonnegative => (r[n] as i32) >= 0,
                    Operation::ComparePositive => (r[n] as i32) > 0,
                    _ => unreachable!(),
                };
                self.staged.sr = (self.origin.sr & !1) | u32::from(condition);
            }
            Operation::ClearT => self.staged.sr &= !1,
            Operation::SetT => self.staged.sr |= 1,
            Operation::MoveT => self.staged.r[n] = self.origin.sr & 1,
            Operation::LoadByte
            | Operation::LoadWord
            | Operation::LoadLong
            | Operation::LoadPostincrementByte
            | Operation::LoadPostincrementWord
            | Operation::LoadPostincrementLong => {
                let width = match operation {
                    Operation::LoadByte | Operation::LoadPostincrementByte => Width::Byte,
                    Operation::LoadWord | Operation::LoadPostincrementWord => Width::Word,
                    _ => Width::Long,
                };
                if matches!(
                    operation,
                    Operation::LoadPostincrementByte
                        | Operation::LoadPostincrementWord
                        | Operation::LoadPostincrementLong
                ) && n != m
                {
                    self.staged.r[m] = r[m].wrapping_add(width.bytes());
                }
                self.read(
                    r[m],
                    width,
                    AccessKind::Data,
                    Destination::Register(n as u8),
                );
            }
            Operation::StoreByte
            | Operation::StoreWord
            | Operation::StoreLong
            | Operation::StorePredecrementByte
            | Operation::StorePredecrementWord
            | Operation::StorePredecrementLong => {
                let width = match operation {
                    Operation::StoreByte | Operation::StorePredecrementByte => Width::Byte,
                    Operation::StoreWord | Operation::StorePredecrementWord => Width::Word,
                    _ => Width::Long,
                };
                let address = if matches!(
                    operation,
                    Operation::StorePredecrementByte
                        | Operation::StorePredecrementWord
                        | Operation::StorePredecrementLong
                ) {
                    self.staged.r[n] = r[n].wrapping_sub(width.bytes());
                    self.staged.r[n]
                } else {
                    r[n]
                };
                self.push(
                    Request {
                        address,
                        width,
                        kind: AccessKind::Data,
                        write: Some(r[m] & width.mask()),
                    },
                    Destination::None,
                );
            }
            Operation::StoreDisplacementByte
            | Operation::StoreDisplacementWord
            | Operation::StoreDisplacementLong
            | Operation::LoadDisplacementByte
            | Operation::LoadDisplacementWord
            | Operation::LoadDisplacementLong => {
                let width = match operation {
                    Operation::StoreDisplacementByte | Operation::LoadDisplacementByte => {
                        Width::Byte
                    }
                    Operation::StoreDisplacementWord | Operation::LoadDisplacementWord => {
                        Width::Word
                    }
                    _ => Width::Long,
                };
                let displacement = u32::from(opcode & 15) * width.bytes();
                match operation {
                    Operation::LoadDisplacementByte
                    | Operation::LoadDisplacementWord
                    | Operation::LoadDisplacementLong => self.read(
                        r[m].wrapping_add(displacement),
                        width,
                        AccessKind::Data,
                        Destination::Register(if width == Width::Long { n as u8 } else { 0 }),
                    ),
                    _ => self.push(
                        Request {
                            address: r[if width == Width::Long { n } else { m }]
                                .wrapping_add(displacement),
                            width,
                            kind: AccessKind::Data,
                            write: Some(r[if width == Width::Long { m } else { 0 }] & width.mask()),
                        },
                        Destination::None,
                    ),
                }
            }
            Operation::StoreIndexedByte
            | Operation::StoreIndexedWord
            | Operation::StoreIndexedLong
            | Operation::LoadIndexedByte
            | Operation::LoadIndexedWord
            | Operation::LoadIndexedLong
            | Operation::StoreGlobalByte
            | Operation::StoreGlobalWord
            | Operation::StoreGlobalLong
            | Operation::LoadGlobalByte
            | Operation::LoadGlobalWord
            | Operation::LoadGlobalLong => {
                let width = match operation {
                    Operation::StoreIndexedByte
                    | Operation::LoadIndexedByte
                    | Operation::StoreGlobalByte
                    | Operation::LoadGlobalByte => Width::Byte,
                    Operation::StoreIndexedWord
                    | Operation::LoadIndexedWord
                    | Operation::StoreGlobalWord
                    | Operation::LoadGlobalWord => Width::Word,
                    _ => Width::Long,
                };
                let load = matches!(
                    operation,
                    Operation::LoadIndexedByte
                        | Operation::LoadIndexedWord
                        | Operation::LoadIndexedLong
                        | Operation::LoadGlobalByte
                        | Operation::LoadGlobalWord
                        | Operation::LoadGlobalLong
                );
                let global = matches!(
                    operation,
                    Operation::StoreGlobalByte
                        | Operation::StoreGlobalWord
                        | Operation::StoreGlobalLong
                        | Operation::LoadGlobalByte
                        | Operation::LoadGlobalWord
                        | Operation::LoadGlobalLong
                );
                let address = if global {
                    self.origin
                        .gbr
                        .wrapping_add(u32::from(opcode as u8) * width.bytes())
                } else {
                    r[0].wrapping_add(r[if load { m } else { n }])
                };
                if load {
                    self.read(
                        address,
                        width,
                        AccessKind::Data,
                        Destination::Register(if global { 0 } else { n as u8 }),
                    );
                } else {
                    self.push(
                        Request {
                            address,
                            width,
                            kind: AccessKind::Data,
                            write: Some(r[if global { 0 } else { m }] & width.mask()),
                        },
                        Destination::None,
                    );
                }
            }
            Operation::LoadPcWord | Operation::LoadPcLong | Operation::MoveAddress => {
                let base = self.slot_target.map_or_else(
                    || self.origin.pc.wrapping_add(4),
                    |target| target.wrapping_add(2),
                );
                let word = operation == Operation::LoadPcWord;
                let address = (if word { base } else { base & !3 })
                    .wrapping_add(u32::from(opcode as u8) * if word { 2 } else { 4 });
                if operation == Operation::MoveAddress {
                    self.staged.r[0] = address;
                } else {
                    self.read(
                        address,
                        if word { Width::Word } else { Width::Long },
                        AccessKind::Data,
                        Destination::Register(n as u8),
                    );
                }
            }
            Operation::Branch | Operation::BranchSubroutine => {
                let displacement = i32::from(((opcode & 0xfff) << 4) as i16) >> 3;
                self.next_branch = Some(
                    self.origin
                        .pc
                        .wrapping_add(4)
                        .wrapping_add_signed(displacement),
                );
                if operation == Operation::BranchSubroutine {
                    self.staged.pr = self.origin.pc.wrapping_add(4);
                }
            }
            Operation::Jump | Operation::JumpSubroutine => {
                self.next_branch = Some(r[n]);
                if operation == Operation::JumpSubroutine {
                    self.staged.pr = self.origin.pc.wrapping_add(4);
                }
            }
            Operation::Return => self.next_branch = Some(self.origin.pr),
            Operation::LoadStatus => self.staged.sr = r[n] & SR_MASK,
            Operation::LoadVectorBase => self.staged.vbr = r[n],
            Operation::ReturnException => {
                self.read(r[15], Width::Long, AccessKind::Stack, Destination::ReturnPc);
                self.read(
                    r[15].wrapping_add(4),
                    Width::Long,
                    AccessKind::Stack,
                    Destination::ReturnSr,
                );
                self.staged.r[15] = r[15].wrapping_add(8);
            }
            Operation::Trap => self.exception(opcode as u8, self.origin.pc.wrapping_add(2)),
            _ => assert!(
                self.execute_memory(opcode, operation)
                    || self.execute_control(opcode, operation)
                    || self.execute_arithmetic(opcode, operation)
            ),
        }
        Ok(())
    }

    pub(crate) fn receive(
        &mut self,
        transfer: crate::Transfer,
        value: u32,
    ) -> Result<(), Unsupported> {
        match transfer.destination {
            Destination::None => (),
            Destination::Tas => {
                self.operands[0] = Some(value);
                self.staged.sr = (self.origin.sr & !1) | u32::from(value == 0);
            }
            Destination::Operand(index) => self.receive_operand(index, value),
            Destination::Special(special) => special.set(&mut self.staged, value),
            Destination::Opcode => self.decode_opcode(value as u16)?,
            Destination::Register(index) => {
                self.staged.r[usize::from(index)] = match transfer.request.width {
                    Width::Byte => i32::from(value as u8 as i8) as u32,
                    Width::Word => i32::from(value as u16 as i16) as u32,
                    Width::Long => value,
                };
            }
            Destination::Pc => self.staged.pc = value,
            Destination::Sp => self.staged.r[15] = value,
            Destination::ReturnPc => self.next_branch = Some(value),
            Destination::ReturnSr => self.staged.sr = value & SR_MASK,
        }
        Ok(())
    }
}
