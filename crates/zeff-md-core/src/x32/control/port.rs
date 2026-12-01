use super::*;
use zeff_sh2::bus::{Bus, Reply};

pub(in crate::x32) struct Port<'a> {
    pub inner: super::super::initialization::Port<'a>,
    pub control: &'a mut Control,
    pub processor: usize,
}
impl Port<'_> {
    // One granted logical Long spans two ports; physical bus beats remain unmodeled.
    fn register(&mut self, request: Request) -> Reply<BusError> {
        if self.inner.inner.granted {
            self.inner.inner.granted = false;
            self.control.pending_register[self.processor] = false;
            *self.inner.inner.pending = None;
            let value = if let Some(offset) = Control::communication_long(request) {
                let bytes = &mut self.inner.inner.communication[..];
                if let Some(value) = request.write {
                    memory::write(bytes, offset, Width::Long, value);
                    0
                } else {
                    memory::read(bytes, offset, Width::Long)
                }
            } else {
                self.control.upper()
            };
            Reply::Ready(value)
        } else {
            self.control.pending_register[self.processor] = true;
            *self.inner.inner.pending = Some(request);
            Reply::Pending {
                token: 1,
                wait_ticks: 0,
            }
        }
    }
}

impl Bus for Port<'_> {
    type Error = BusError;
    fn binding(&self) -> u64 {
        self.inner.binding()
    }
    fn begin(&mut self, request: Request) -> Reply<BusError> {
        if self.inner.inner.pending.is_some() {
            return Reply::Fault(BusError::InvalidContinuation);
        }
        if Control::register_request(request) {
            return self.register(request);
        }
        if request.address == 0xfffffe91
            && request.width == Width::Byte
            && request.kind == AccessKind::Data
            && request.write.is_some_and(|value| value as u8 == 0)
        {
            self.control.active[self.processor] = true;
            return Reply::Ready(0);
        }
        if request.address == 0xfffffe92
            && request.width == Width::Byte
            && request.kind == AccessKind::Data
            && request.write.is_some_and(|value| value & 1 != 0)
            && !self.control.active[self.processor]
        {
            return Reply::Fault(BusError::ActiveModuleOwnerUnavailable);
        }
        self.inner.begin(request)
    }
    fn poll(&mut self, request: Request, token: u64) -> Reply<BusError> {
        if self.control.pending_register[self.processor] {
            if token != 1
                || *self.inner.inner.pending != Some(request)
                || !Control::register_request(request)
            {
                return Reply::Fault(BusError::InvalidContinuation);
            }
            return self.register(request);
        }
        self.inner.poll(request, token)
    }
}
