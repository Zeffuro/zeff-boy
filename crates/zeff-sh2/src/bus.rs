#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Width {
    Byte,
    Word,
    Long,
}

impl Width {
    pub const fn bytes(self) -> u32 {
        match self {
            Self::Byte => 1,
            Self::Word => 2,
            Self::Long => 4,
        }
    }

    pub const fn mask(self) -> u32 {
        match self {
            Self::Byte => 0xff,
            Self::Word => 0xffff,
            Self::Long => u32::MAX,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccessKind {
    Fetch,
    Data,
    Stack,
    Vector,
    ResetVector,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request {
    pub address: u32,
    pub width: Width,
    pub kind: AccessKind,
    pub write: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reply<E> {
    Ready(u32),
    Pending { token: u64, wait_ticks: u32 },
    Fault(E),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TasReply<E> {
    Unsupported,
    Ready(u8),
    Pending { token: u64, wait_ticks: u32 },
    Fault(E),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SleepMode {
    Unavailable,
    Normal,
    Standby,
}

// Values use CPU big-endian byte order; Pending owns the original request.
pub trait Bus {
    type Error;
    // Pure query of the owner's power mode; an absent owner grants no sleep support.
    fn sleep_mode(&self) -> SleepMode {
        SleepMode::Unavailable
    }

    // Return the old byte after an excluded cache-through read and write of old | 0x80.
    // The write updates a cache hit; Pending retains transaction ownership.
    // Ready/Fault release ownership; Unsupported has no data/cache/lock effects.
    // Restore requires the paired bus state.
    fn begin_tas(&mut self, _address: u32) -> TasReply<Self::Error> {
        TasReply::Unsupported
    }
    fn poll_tas(&mut self, _address: u32, _token: u64) -> TasReply<Self::Error> {
        TasReply::Unsupported
    }
    fn binding(&self) -> u64;
    fn begin(&mut self, request: Request) -> Reply<Self::Error>;
    fn poll(&mut self, request: Request, token: u64) -> Reply<Self::Error>;
}
