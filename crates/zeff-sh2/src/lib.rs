#![forbid(unsafe_code)]

pub mod bus;
pub mod decode;
mod execute;
mod interrupt;
mod sequence;
mod state;

use bus::{Request, Width};
pub use interrupt::Interrupt;
pub use state::{MAX_STATE_BYTES, StateError};

pub const SR_MASK: u32 = 0x3f3;
pub const INTERRUPT_MASK: u32 = 0xf0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Registers {
    pub r: [u32; 16],
    pub pc: u32,
    pub sr: u32,
    pub gbr: u32,
    pub vbr: u32,
    pub mach: u32,
    pub macl: u32,
    pub pr: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResetKind {
    PowerOn,
    Manual,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Instruction {
        opcode: u16,
        minimum_cycles: u8,
    },
    Exception {
        opcode: u16,
        vector: u8,
    },
    Reset(ResetKind),
    Sleeping,
    Interrupt {
        interrupt: Interrupt,
        minimum_cycles: u8,
    },
    Waiting {
        request: Request,
        token: u64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PendingTransfer {
    Access { request: Request, token: u64 },
    Tas { address: u32, token: u64 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fault<E> {
    Halted,
    ResetBusy,
    InvalidRegisters,
    InvalidInterrupt,
    SleepHandlingUnavailable {
        pc: u32,
        mode: bus::SleepMode,
        delay_slot: bool,
    },
    BoundaryChanged,
    BusBinding {
        expected: u64,
        actual: u64,
    },
    Bus {
        request: Request,
        source: E,
    },
    ChangedToken {
        expected: u64,
        actual: u64,
    },
    UnsupportedInstruction {
        pc: u32,
        opcode: u16,
    },
    AddressHandlingUnavailable(Request),
    AtomicHandlingUnavailable(Request),
    ClockOverflow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Special {
    Sr,
    Gbr,
    Vbr,
    Mach,
    Macl,
    Pr,
}
impl Special {
    fn get(self, registers: &Registers) -> u32 {
        match self {
            Self::Sr => registers.sr,
            Self::Gbr => registers.gbr,
            Self::Vbr => registers.vbr,
            Self::Mach => registers.mach,
            Self::Macl => registers.macl,
            Self::Pr => registers.pr,
        }
    }
    fn set(self, registers: &mut Registers, value: u32) {
        match self {
            Self::Sr => registers.sr = value & SR_MASK,
            Self::Gbr => registers.gbr = value,
            Self::Vbr => registers.vbr = value,
            Self::Mach => registers.mach = value,
            Self::Macl => registers.macl = value,
            Self::Pr => registers.pr = value,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Destination {
    None,
    Opcode,
    Register(u8),
    Pc,
    Sp,
    ReturnPc,
    ReturnSr,
    Special(Special),
    Operand(u8),
    Tas,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Transfer {
    request: Request,
    destination: Destination,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Flight {
    origin: Registers,
    staged: Registers,
    transfers: [Option<Transfer>; 4],
    cursor: u8,
    count: u8,
    pending_token: Option<u64>,
    binding: Option<u64>,
    slot_target: Option<u32>,
    next_branch: Option<u32>,
    opcode: Option<u16>,
    reset: Option<ResetKind>,
    interrupt: Option<Interrupt>,
    exclude_next: bool,
    sleep: bool,
    vector: Option<u8>,
    minimum_cycles: u8,
    operands: [Option<u32>; 2],
}

impl Flight {
    fn new(registers: Registers) -> Self {
        Self {
            origin: registers,
            staged: registers,
            transfers: [None; 4],
            cursor: 0,
            count: 0,
            pending_token: None,
            binding: None,
            slot_target: None,
            next_branch: None,
            opcode: None,
            reset: None,
            interrupt: None,
            exclude_next: false,
            sleep: false,
            vector: None,
            minimum_cycles: 0,
            operands: [None; 2],
        }
    }

    fn push(&mut self, request: Request, destination: Destination) {
        assert!(usize::from(self.count) < self.transfers.len());
        self.transfers[usize::from(self.count)] = Some(Transfer {
            request,
            destination,
        });
        self.count += 1;
    }

    fn read(&mut self, address: u32, width: Width, kind: bus::AccessKind, dest: Destination) {
        self.push(
            Request {
                address,
                width,
                kind,
                write: None,
            },
            dest,
        );
    }

    fn write(&mut self, address: u32, value: u32) {
        self.push(
            Request {
                address,
                width: Width::Long,
                kind: bus::AccessKind::Stack,
                write: Some(value),
            },
            Destination::None,
        );
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cpu {
    pub registers: Registers,
    branch: Option<u32>,
    flight: Option<Flight>,
    halted: bool,
    interrupt_inhibited: bool,
    sleeping: Option<u64>,
    wait_ticks: u64,
    instruction_minima: u64,
}

impl Cpu {
    pub fn accepted_interrupt(&self) -> Option<Interrupt> {
        self.flight.and_then(|flight| flight.interrupt)
    }

    pub fn bus_binding(&self) -> Option<u64> {
        self.flight
            .and_then(|flight| flight.binding)
            .or(self.sleeping)
    }

    pub fn pending_transfer(&self) -> Option<PendingTransfer> {
        let flight = self.flight?;
        let token = flight.pending_token?;
        let transfer = flight.transfers[usize::from(flight.cursor)]?;
        Some(if transfer.destination == Destination::Tas {
            PendingTransfer::Tas {
                address: transfer.request.address,
                token,
            }
        } else {
            PendingTransfer::Access {
                request: transfer.request,
                token,
            }
        })
    }

    pub fn pending_branch(&self) -> Option<u32> {
        self.branch
    }
    pub fn sleeping(&self) -> bool {
        self.sleeping.is_some()
    }

    pub fn halted(&self) -> bool {
        self.halted
    }
    pub fn wait_ticks(&self) -> u64 {
        self.wait_ticks
    }
    pub fn instruction_minima(&self) -> u64 {
        self.instruction_minima
    }
    pub fn instruction_pending(&self) -> bool {
        self.flight.is_some()
    }
}

#[cfg(test)]
mod tests;
