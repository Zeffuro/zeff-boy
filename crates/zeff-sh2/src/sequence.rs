use crate::bus::{AccessKind, Bus, Reply, TasReply, Width};
use crate::{Cpu, Destination, Fault, Flight, INTERRUPT_MASK, Registers, ResetKind, SR_MASK, Step};
use std::convert::Infallible;

impl Flight {
    pub(crate) fn reset(registers: Registers, kind: ResetKind) -> Self {
        let mut flight = Self::new(registers);
        flight.reset = Some(kind);
        if kind == ResetKind::PowerOn {
            flight.staged = Registers::default();
        }
        flight.staged.sr = (flight.staged.sr & !INTERRUPT_MASK) | INTERRUPT_MASK;
        flight.staged.vbr = 0;
        let base = if kind == ResetKind::PowerOn { 0 } else { 8 };
        flight.read(base, Width::Long, AccessKind::ResetVector, Destination::Pc);
        flight.read(
            base + 4,
            Width::Long,
            AccessKind::ResetVector,
            Destination::Sp,
        );
        flight
    }

    pub(crate) fn instruction(registers: Registers, branch: Option<u32>) -> Self {
        let mut flight = Self::new(registers);
        flight.slot_target = branch;
        flight.read(
            registers.pc,
            Width::Word,
            AccessKind::Fetch,
            Destination::Opcode,
        );
        flight
    }
}

impl Cpu {
    pub fn begin_reset(&mut self, kind: ResetKind) -> Result<(), Fault<Infallible>> {
        if self
            .flight
            .is_some_and(|flight| flight.pending_token.is_some())
            || self.flight.is_some() && !self.halted
        {
            return Err(Fault::ResetBusy);
        }
        if self.registers.sr & !SR_MASK != 0 {
            return Err(Fault::InvalidRegisters);
        }
        let mut flight = Flight::reset(self.registers, kind);
        flight.binding = self.sleeping;
        self.flight = Some(flight);
        self.sleeping = None;
        self.branch = None;
        self.halted = false;
        Ok(())
    }

    pub fn step<B: Bus>(&mut self, bus: &mut B) -> Result<Step, Fault<B::Error>> {
        if self.halted {
            return Err(Fault::Halted);
        }
        if self.registers.sr & !SR_MASK != 0 {
            return Err(Fault::InvalidRegisters);
        }
        if let Some(expected) = self.sleeping {
            let actual = bus.binding();
            if actual != expected {
                return Err(Fault::BusBinding { expected, actual });
            }
            return Ok(Step::Sleeping);
        }
        let mut flight = self
            .flight
            .unwrap_or_else(|| Flight::instruction(self.registers, self.branch));
        if flight.origin != self.registers {
            return Err(Fault::BoundaryChanged);
        }
        let binding = bus.binding();
        if let Some(expected) = flight.binding
            && binding != expected
        {
            return Err(Fault::BusBinding {
                expected,
                actual: binding,
            });
        }
        flight.binding = Some(binding);
        loop {
            if flight.cursor == flight.count {
                if flight.sleep {
                    let mode = bus.sleep_mode();
                    if mode != crate::bus::SleepMode::Normal || flight.slot_target.is_some() {
                        self.freeze(flight);
                        return Err(Fault::SleepHandlingUnavailable {
                            pc: flight.origin.pc,
                            mode,
                            delay_slot: flight.slot_target.is_some(),
                        });
                    }
                }
                let Some(minima) = self
                    .instruction_minima
                    .checked_add(u64::from(flight.minimum_cycles))
                else {
                    self.freeze(flight);
                    return Err(Fault::ClockOverflow);
                };
                self.interrupt_inhibited = flight.reset.is_none()
                    && flight.interrupt.is_none()
                    && flight.vector.is_none()
                    && flight.exclude_next;
                if flight.sleep {
                    self.sleeping = flight.binding;
                }
                self.registers = flight.staged;
                self.branch = flight.next_branch;
                self.flight = None;
                self.instruction_minima = minima;
                return Ok(if let Some(kind) = flight.reset {
                    Step::Reset(kind)
                } else if let Some(interrupt) = flight.interrupt {
                    Step::Interrupt {
                        interrupt,
                        minimum_cycles: flight.minimum_cycles,
                    }
                } else if let Some(vector) = flight.vector {
                    Step::Exception {
                        opcode: flight.opcode.unwrap(),
                        vector,
                    }
                } else {
                    Step::Instruction {
                        opcode: flight.opcode.unwrap(),
                        minimum_cycles: flight.minimum_cycles,
                    }
                });
            }
            let transfer = flight.transfers[usize::from(flight.cursor)].unwrap();
            let request = transfer.request;
            if !request.address.is_multiple_of(request.width.bytes()) {
                self.freeze(flight);
                return Err(Fault::AddressHandlingUnavailable(request));
            }
            if self.wait_ticks.checked_add(u64::from(u32::MAX)).is_none() {
                self.freeze(flight);
                return Err(Fault::ClockOverflow);
            }
            let response = if transfer.destination == Destination::Tas {
                let reply = match flight.pending_token {
                    Some(token) => bus.poll_tas(request.address, token),
                    None => bus.begin_tas(request.address),
                };
                match reply {
                    TasReply::Unsupported => {
                        self.freeze(flight);
                        return Err(Fault::AtomicHandlingUnavailable(request));
                    }
                    TasReply::Ready(value) => Reply::Ready(u32::from(value)),
                    TasReply::Pending { token, wait_ticks } => Reply::Pending { token, wait_ticks },
                    TasReply::Fault(error) => {
                        flight.pending_token = None;
                        Reply::Fault(error)
                    }
                }
            } else {
                match flight.pending_token {
                    Some(token) => bus.poll(request, token),
                    None => bus.begin(request),
                }
            };
            match response {
                Reply::Ready(value) => {
                    flight.pending_token = None;
                    flight.cursor += 1;
                    if let Err(fault) = flight.receive(transfer, value & request.width.mask()) {
                        self.freeze(flight);
                        return Err(Fault::UnsupportedInstruction {
                            pc: fault.pc,
                            opcode: fault.opcode,
                        });
                    }
                }
                Reply::Pending { token, wait_ticks } => {
                    if let Some(expected) = flight.pending_token
                        && expected != token
                    {
                        self.freeze(flight);
                        return Err(Fault::ChangedToken {
                            expected,
                            actual: token,
                        });
                    }
                    self.wait_ticks += u64::from(wait_ticks);
                    flight.pending_token = Some(token);
                    self.flight = Some(flight);
                    return Ok(Step::Waiting { request, token });
                }
                Reply::Fault(source) => {
                    self.freeze(flight);
                    return Err(Fault::Bus { request, source });
                }
            }
        }
    }

    fn freeze(&mut self, flight: Flight) {
        self.flight = Some(flight);
        self.halted = true;
    }
}
