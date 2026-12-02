use crate::{Cpu, Destination, Flight, Registers, ResetKind, SR_MASK};

pub const MAX_STATE_BYTES: usize = 512;
const MAGIC: &[u8; 8] = b"ZEFFSH2\0";
const CONTROL: &[u8; 8] = b"SH2CTL01";
const OPERANDS: &[u8; 8] = b"SH2MEM01";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StateError {
    TooLarge,
    Truncated,
    WrongFormat,
    TrailingBytes,
    InvalidState,
}

struct Reader<'a> {
    bytes: &'a [u8],
    cursor: usize,
}

impl Reader<'_> {
    fn take<const N: usize>(&mut self) -> Result<[u8; N], StateError> {
        let end = self.cursor.checked_add(N).ok_or(StateError::Truncated)?;
        let bytes = self
            .bytes
            .get(self.cursor..end)
            .ok_or(StateError::Truncated)?;
        self.cursor = end;
        Ok(bytes.try_into().unwrap())
    }

    fn byte(&mut self) -> Result<u8, StateError> {
        Ok(self.take::<1>()?[0])
    }
    fn word(&mut self) -> Result<u16, StateError> {
        Ok(u16::from_le_bytes(self.take()?))
    }
    fn long(&mut self) -> Result<u32, StateError> {
        Ok(u32::from_le_bytes(self.take()?))
    }
    fn wide(&mut self) -> Result<u64, StateError> {
        Ok(u64::from_le_bytes(self.take()?))
    }

    fn flag(&mut self) -> Result<bool, StateError> {
        match self.byte()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(StateError::InvalidState),
        }
    }

    fn optional<T>(
        &mut self,
        read: impl FnOnce(&mut Self) -> Result<T, StateError>,
    ) -> Result<Option<T>, StateError> {
        if self.flag()? {
            Ok(Some(read(self)?))
        } else {
            Ok(None)
        }
    }

    fn registers(&mut self) -> Result<Registers, StateError> {
        let mut r = [0; 16];
        for value in &mut r {
            *value = self.long()?;
        }
        let registers = Registers {
            r,
            pc: self.long()?,
            sr: self.long()?,
            gbr: self.long()?,
            vbr: self.long()?,
            mach: self.long()?,
            macl: self.long()?,
            pr: self.long()?,
        };
        if registers.sr & !SR_MASK != 0 {
            return Err(StateError::InvalidState);
        }
        Ok(registers)
    }
}

fn registers(out: &mut Vec<u8>, value: Registers) {
    for word in value.r.into_iter().chain([
        value.pc, value.sr, value.gbr, value.vbr, value.mach, value.macl, value.pr,
    ]) {
        out.extend_from_slice(&word.to_le_bytes());
    }
}

fn optional<T>(out: &mut Vec<u8>, value: Option<T>, write: impl FnOnce(&mut Vec<u8>, T)) {
    out.push(u8::from(value.is_some()));
    if let Some(value) = value {
        write(out, value);
    }
}

fn long(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}
fn wide(out: &mut Vec<u8>, value: u64) {
    out.extend_from_slice(&value.to_le_bytes());
}

impl Cpu {
    // A pending CPU snapshot must travel with its owning bus snapshot and binding.
    pub fn encode_state(&self) -> Result<Vec<u8>, StateError> {
        self.validate_state()?;
        let mut out = Vec::with_capacity(MAX_STATE_BYTES);
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&[1, 0, 0, 0]);
        registers(&mut out, self.registers);
        optional(&mut out, self.branch, long);
        out.push(u8::from(self.halted));
        wide(&mut out, self.wait_ticks);
        wide(&mut out, self.instruction_minima);
        optional(&mut out, self.flight, |out, flight| {
            registers(out, flight.staged);
            match (flight.reset, flight.interrupt) {
                (Some(ResetKind::PowerOn), None) => out.push(1),
                (Some(ResetKind::Manual), None) => out.push(2),
                (None, Some(crate::Interrupt::Nmi)) => out.push(3),
                (None, Some(crate::Interrupt::Irq { level, vector })) => {
                    out.extend_from_slice(&[4, level, vector]);
                }
                (None, None) => out.push(0),
                _ => unreachable!(),
            }
            optional(out, flight.opcode, |out, opcode| {
                out.extend_from_slice(&opcode.to_le_bytes())
            });
            out.push(flight.cursor);
            optional(out, flight.pending_token, wide);
            optional(out, flight.binding, wide);
            optional(out, flight.next_branch, long);
            if flight.uses_operands() {
                out.extend_from_slice(OPERANDS);
                for operand in flight.operands {
                    optional(out, operand, long);
                }
            }
        });
        out.extend_from_slice(CONTROL);
        out.push(u8::from(self.interrupt_inhibited) | (u8::from(self.sleeping.is_some()) << 1));
        if let Some(binding) = self.sleeping {
            wide(&mut out, binding);
        }
        if out.len() > MAX_STATE_BYTES {
            return Err(StateError::TooLarge);
        }
        Ok(out)
    }

    pub fn decode_state(&mut self, bytes: &[u8]) -> Result<(), StateError> {
        if bytes.len() > MAX_STATE_BYTES {
            return Err(StateError::TooLarge);
        }
        let mut input = Reader { bytes, cursor: 0 };
        if &input.take::<8>()? != MAGIC || input.take::<4>()? != [1, 0, 0, 0] {
            return Err(StateError::WrongFormat);
        }
        let mut candidate = Self {
            registers: input.registers()?,
            branch: input.optional(Reader::long)?,
            halted: input.flag()?,
            wait_ticks: input.wide()?,
            instruction_minima: input.wide()?,
            flight: None,
            interrupt_inhibited: false,
            sleeping: None,
        };
        if input.flag()? {
            let staged = input.registers()?;
            let (reset, interrupt) = match input.byte()? {
                0 => (None, None),
                1 => (Some(ResetKind::PowerOn), None),
                2 => (Some(ResetKind::Manual), None),
                3 => (None, Some(crate::Interrupt::Nmi)),
                4 => (
                    None,
                    Some(crate::Interrupt::Irq {
                        level: input.byte()?,
                        vector: input.byte()?,
                    }),
                ),
                _ => return Err(StateError::InvalidState),
            };
            let opcode = input.optional(Reader::word)?;
            let cursor = input.byte()?;
            let pending_token = input.optional(Reader::wide)?;
            let binding = input.optional(Reader::wide)?;
            let next_branch = input.optional(Reader::long)?;
            let mut shape = Flight::instruction(candidate.registers, candidate.branch);
            shape.opcode = opcode;
            let operands = if shape.uses_operands() {
                if input.take::<8>()? != *OPERANDS {
                    return Err(StateError::InvalidState);
                }
                [input.optional(Reader::long)?, input.optional(Reader::long)?]
            } else {
                [None; 2]
            };
            let mut flight = rebuild(
                candidate.registers,
                candidate.branch,
                reset,
                interrupt,
                opcode,
                cursor,
                staged,
                next_branch,
                candidate.halted,
                operands,
            )?;
            flight.pending_token = pending_token;
            flight.binding = binding;
            candidate.flight = Some(flight);
        }
        if input.take::<8>()? != *CONTROL {
            return Err(StateError::InvalidState);
        }
        let flags = input.byte()?;
        if flags & !3 != 0 {
            return Err(StateError::InvalidState);
        }
        candidate.interrupt_inhibited = flags & 1 != 0;
        candidate.sleeping = if flags & 2 != 0 {
            Some(input.wide()?)
        } else {
            None
        };
        if input.cursor != bytes.len() {
            return Err(StateError::TrailingBytes);
        }
        candidate.validate_state()?;
        *self = candidate;
        Ok(())
    }

    fn validate_state(&self) -> Result<(), StateError> {
        if self.registers.sr & !SR_MASK != 0 || self.halted && self.flight.is_none() {
            return Err(StateError::InvalidState);
        }
        if self.sleeping.is_some()
            && (self.halted
                || self.flight.is_some()
                || self.branch.is_some()
                || self.interrupt_inhibited)
        {
            return Err(StateError::InvalidState);
        }
        if let Some(flight) = self.flight {
            let expected = rebuild(
                self.registers,
                self.branch,
                flight.reset,
                flight.interrupt,
                flight.opcode,
                flight.cursor,
                flight.staged,
                flight.next_branch,
                self.halted,
                flight.operands,
            )?;
            let mut normalized = flight;
            normalized.pending_token = None;
            normalized.binding = None;
            if flight.interrupt.is_some() && (self.interrupt_inhibited || flight.binding.is_none())
                || normalized != expected
                || flight.binding.is_none()
                    && (flight.cursor != 0 || flight.pending_token.is_some() || self.halted)
                || flight.pending_token.is_some() && flight.cursor == flight.count
                || !self.halted && flight.cursor == flight.count
                || flight.reset.is_none() && flight.interrupt.is_none() && flight.binding.is_none()
                || !self.halted
                    && flight.pending_token.is_none()
                    && !(flight.cursor == 0
                        && (flight.reset.is_some()
                            || (flight.interrupt.is_some() && flight.binding.is_some())))
            {
                return Err(StateError::InvalidState);
            }
        }
        Ok(())
    }
}

#[allow(clippy::too_many_arguments)]
fn rebuild(
    origin: Registers,
    branch: Option<u32>,
    reset: Option<ResetKind>,
    interrupt: Option<crate::Interrupt>,
    opcode: Option<u16>,
    cursor: u8,
    staged: Registers,
    next_branch: Option<u32>,
    halted: bool,
    operands: [Option<u32>; 2],
) -> Result<Flight, StateError> {
    if staged.sr & !SR_MASK != 0 {
        return Err(StateError::InvalidState);
    }
    let mut flight = if let Some(interrupt) = interrupt {
        if branch.is_some() || reset.is_some() || opcode.is_some() {
            return Err(StateError::InvalidState);
        }
        Flight::interrupt(origin, interrupt).ok_or(StateError::InvalidState)?
    } else if let Some(kind) = reset {
        if branch.is_some() || opcode.is_some() {
            return Err(StateError::InvalidState);
        }
        Flight::reset(origin, kind)
    } else {
        Flight::instruction(origin, branch)
    };
    if let Some(opcode) = opcode {
        if cursor == 0 {
            return Err(StateError::InvalidState);
        }
        let unsupported = flight.decode_opcode(opcode).is_err();
        if unsupported && (!halted || cursor != 1) {
            return Err(StateError::InvalidState);
        }
    } else if reset.is_none() && interrupt.is_none() && cursor != 0 {
        return Err(StateError::InvalidState);
    }
    if usize::from(cursor) > flight.transfers.len() {
        return Err(StateError::InvalidState);
    }
    for index in 0..cursor {
        let transfer = flight.transfers[usize::from(index)].ok_or(StateError::InvalidState)?;
        let value = match transfer.destination {
            Destination::None | Destination::Opcode => continue,
            Destination::Tas => {
                let value = operands[0].ok_or(StateError::InvalidState)?;
                if value > 0xff {
                    return Err(StateError::InvalidState);
                }
                value
            }
            Destination::Operand(index) => {
                let value = operands[usize::from(index)].ok_or(StateError::InvalidState)?;
                if value & !transfer.request.width.mask() != 0 {
                    return Err(StateError::InvalidState);
                }
                value
            }
            Destination::Register(register) => {
                staged.r[usize::from(register)] & transfer.request.width.mask()
            }
            Destination::Pc => staged.pc,
            Destination::Sp => staged.r[15],
            Destination::ReturnPc => next_branch.ok_or(StateError::InvalidState)?,
            Destination::ReturnSr => staged.sr,
            Destination::Special(special) => special.get(&staged),
        };
        flight
            .receive(transfer, value)
            .map_err(|_| StateError::InvalidState)?;
    }
    if cursor > flight.count {
        return Err(StateError::InvalidState);
    }
    flight.cursor = cursor;
    if flight.staged != staged || flight.next_branch != next_branch || flight.operands != operands {
        return Err(StateError::InvalidState);
    }
    Ok(flight)
}
