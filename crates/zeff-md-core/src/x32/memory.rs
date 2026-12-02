use zeff_sh2::bus::{AccessKind, Bus, Reply, Request, Width};

pub const SDRAM_BYTES: usize = 256 * 1024;
pub const COMM_BYTES: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BusError {
    UnmodeledAddress(u32),
    Misaligned(u32),
    ReadOnly(u32),
    CommunicationWidth,
    InvalidContinuation,
    ControlBoundaryUnavailable,
    TimerProfileUnavailable,
    StartupBoundaryUnavailable,
    PwmProfileUnavailable,
    CartridgeSaveUnavailable(u32),
    HintVectorUnavailable(u32),
    InterruptUnavailable,
    VideoUnavailable,
    VideoBusy,
    ControlBusy,
    ActiveModuleOwnerUnavailable,
    ControllerProfileUnavailable { register: u8, value: u16 },
    ControllerWidthUnavailable,
    DmacWidthUnavailable,
    DmacUninitialized(u32),
    DmacConfigurationUnavailable { address: u32, value: u32 },
    DmacTransferUnavailable,
    SciRegisterUnavailable(u32),
    SciWidthUnavailable,
    SciProfileUnavailable { register: u8, value: u8 },
    SciSequenceUnavailable,
    SciClockUnavailable,
    DivisionRegisterUnavailable(u32),
    DivisionWidthUnavailable,
    DivisionUninitialized,
    DivisionOverflowUnavailable,
    DivisionInterruptUnavailable,
    DivisionSequenceUnavailable,
    DivisionVectorUnavailable,

    ControllerUninitialized,
    RefreshInterruptUnavailable,
    SdramModeUnavailable,
    SdramMasterRequired,
    SdramUninitialized,
    CacheControlUnavailable,
    CacheNeedsPurge,
    CacheRamUninitialized(u32),
    CacheLineUnavailable(u32),
    CacheThroughWriteHitUnavailable,
}

pub(super) struct Port<'a> {
    pub boot: &'a [u8],
    pub cartridge: &'a [u8],
    pub binding: u64,
    pub sdram: &'a mut std::sync::Arc<[u8]>,
    pub communication: &'a mut [u8; COMM_BYTES],
    pub pending: &'a mut Option<Request>,
    pub granted: bool,
}

#[derive(Clone, Copy)]
enum Target {
    Boot(usize),
    Cartridge(usize),
    Sdram(usize),
    Communication(usize),
}

pub(super) fn communication_offset(
    address: u32,
    width: Width,
    base: u32,
) -> Result<usize, BusError> {
    if width == Width::Long {
        return Err(BusError::CommunicationWidth);
    }
    if !address.is_multiple_of(width.bytes()) {
        return Err(BusError::Misaligned(address));
    }
    address
        .checked_sub(base)
        .filter(|offset| *offset <= COMM_BYTES as u32 - width.bytes())
        .map(|offset| offset as usize)
        .ok_or(BusError::UnmodeledAddress(address))
}

pub(super) fn read(bytes: &[u8], offset: usize, width: Width) -> u32 {
    bytes[offset..offset + width.bytes() as usize]
        .iter()
        .fold(0, |value, byte| value << 8 | u32::from(*byte))
}

pub(super) fn write(bytes: &mut [u8], offset: usize, width: Width, value: u32) {
    let encoded = value.to_be_bytes();
    bytes[offset..offset + width.bytes() as usize]
        .copy_from_slice(&encoded[4 - width.bytes() as usize..]);
}

fn target(boot_len: usize, cartridge_len: usize, request: Request) -> Result<Target, BusError> {
    let address = request.address;
    if !address.is_multiple_of(request.width.bytes()) {
        return Err(BusError::Misaligned(address));
    }
    if address >= 0x40000000 {
        return Err(BusError::UnmodeledAddress(address));
    }
    let physical = address & !0x20000000;
    let bytes = request.width.bytes();
    if physical < boot_len as u32 && physical + bytes <= boot_len as u32
        || request.kind == AccessKind::Data && request.write.is_some() && physical + bytes <= 0x4000
    {
        if request.write.is_some() && request.kind != AccessKind::Data {
            return Err(BusError::ReadOnly(address));
        }
        return Ok(Target::Boot(physical as usize));
    }
    if (0x06000000..=0x06040000 - bytes).contains(&physical) {
        return Ok(Target::Sdram((physical - 0x06000000) as usize));
    }
    if (0x4020..0x4030).contains(&physical) {
        return communication_offset(physical, request.width, 0x4020).map(Target::Communication);
    }
    if (0x02000000..=0x02400000 - bytes).contains(&physical) {
        let offset = (physical - 0x02000000) as usize;
        if offset + bytes as usize <= cartridge_len {
            if request.write.is_some() {
                return Err(BusError::ReadOnly(address));
            }
            return Ok(Target::Cartridge(offset));
        }
    }
    Err(BusError::UnmodeledAddress(address))
}

pub(super) fn boot_write_ignored(boot_len: usize, request: Request) -> bool {
    request.write.is_some() && matches!(target(boot_len, 0, request), Ok(Target::Boot(_)))
}

pub(super) fn validate_request(
    boot_len: usize,
    cartridge_len: usize,
    request: Request,
) -> Result<(), BusError> {
    target(boot_len, cartridge_len, request).map(|_| ())
}

impl Port<'_> {
    fn transfer(&mut self, request: Request) -> Reply<BusError> {
        let target = match target(self.boot.len(), self.cartridge.len(), request) {
            Ok(target) => target,
            Err(error) => return Reply::Fault(error),
        };
        if !self.granted {
            *self.pending = Some(request);
            return Reply::Pending {
                token: 1,
                wait_ticks: 0,
            };
        }
        self.granted = false;
        *self.pending = None;
        let bytes = match target {
            Target::Boot(offset) => {
                return Reply::Ready(if request.write.is_some() {
                    0
                } else {
                    read(self.boot, offset, request.width)
                });
            }
            Target::Cartridge(offset) => {
                return Reply::Ready(read(self.cartridge, offset, request.width));
            }
            Target::Sdram(offset) => {
                return if let Some(value) = request.write {
                    write(
                        std::sync::Arc::make_mut(self.sdram),
                        offset,
                        request.width,
                        value,
                    );
                    Reply::Ready(0)
                } else {
                    Reply::Ready(read(self.sdram, offset, request.width))
                };
            }
            Target::Communication(offset) => (&mut self.communication[..], offset),
        };
        if let Some(value) = request.write {
            write(bytes.0, bytes.1, request.width, value);
            Reply::Ready(0)
        } else {
            Reply::Ready(read(bytes.0, bytes.1, request.width))
        }
    }
}

impl Bus for Port<'_> {
    type Error = BusError;

    fn binding(&self) -> u64 {
        self.binding
    }

    fn begin(&mut self, request: Request) -> Reply<BusError> {
        if self.pending.is_some() {
            return Reply::Fault(BusError::InvalidContinuation);
        }
        self.transfer(request)
    }

    fn poll(&mut self, request: Request, token: u64) -> Reply<BusError> {
        if token != 1 || *self.pending != Some(request) {
            return Reply::Fault(BusError::InvalidContinuation);
        }
        self.transfer(request)
    }
}
