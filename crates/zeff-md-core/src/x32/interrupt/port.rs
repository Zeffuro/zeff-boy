use super::*;
use crate::x32::{Width, video};
use zeff_sh2::bus::{Bus, Reply};

pub(in crate::x32) fn combined(request: Request) -> bool {
    request.address == 0x20004000
        && request.width == Width::Word
        && request.kind == AccessKind::Data
}
pub(in crate::x32) fn owns(request: Request) -> bool {
    combined(request) || Controller::owns_request(request)
}
pub(in crate::x32) struct Port<'a> {
    pub inner: video::Port<'a>,
    pub controller: &'a mut Controller,
    pub processor: usize,
}
impl Port<'_> {
    fn owns(&self, request: Request) -> bool {
        owns(request) || self.inner.video.clear_read_value(request).is_some()
    }

    fn low(request: Request) -> Request {
        Request {
            address: 0x20004001,
            width: Width::Byte,
            write: request.write.map(|v| v & 255),
            ..request
        }
    }
    fn high(request: Request) -> Request {
        Request {
            width: Width::Byte,
            write: request.write.map(|v| v >> 8),
            ..request
        }
    }
    fn preflight(&self, request: Request) -> Result<(), BusError> {
        if self.inner.video.clear_read_value(request).is_some() {
            return Ok(());
        }
        if combined(request) {
            self.inner.preflight(Self::high(request))?;
            self.controller
                .preflight_mask(self.processor, Self::low(request))
        } else if request.address == 0x20004001 {
            self.controller.preflight_mask(self.processor, request)
        } else {
            self.controller.preflight_clear(self.processor, request)
        }
    }
    fn register(&mut self, request: Request) -> Reply<BusError> {
        if let Err(error) = self.preflight(request) {
            self.controller.pending[self.processor] = false;
            *self.inner.inner.inner.inner.inner.pending = None;
            return Reply::Fault(error);
        }
        if !self.inner.inner.inner.inner.inner.granted {
            self.controller.pending[self.processor] = true;
            *self.inner.inner.inner.inner.inner.pending = Some(request);
            return Reply::Pending {
                token: 1,
                wait_ticks: 0,
            };
        }
        let value = if let Some(value) = self.inner.video.clear_read_value(request) {
            self.inner.inner.inner.inner.inner.granted = false;
            value
        } else if combined(request) {
            let high = match self.inner.register(Self::high(request)) {
                Reply::Ready(value) => value,
                Reply::Fault(error) => return Reply::Fault(error),
                Reply::Pending { .. } => return Reply::Fault(BusError::InvalidContinuation),
            };
            let low = self
                .controller
                .access_mask(self.processor, Self::low(request))
                .unwrap();
            high << 8 | low
        } else {
            self.inner.inner.inner.inner.inner.granted = false;
            if request.address == 0x20004001 {
                self.controller
                    .access_mask(self.processor, request)
                    .unwrap()
            } else {
                self.controller
                    .access_clear(self.processor, request)
                    .unwrap()
            }
        };
        self.controller.pending[self.processor] = false;
        *self.inner.inner.inner.inner.inner.pending = None;
        Reply::Ready(value)
    }
}
impl Bus for Port<'_> {
    type Error = BusError;
    fn binding(&self) -> u64 {
        self.inner.binding()
    }
    fn begin(&mut self, request: Request) -> Reply<BusError> {
        if self.inner.inner.inner.inner.inner.pending.is_some() {
            return Reply::Fault(BusError::InvalidContinuation);
        }
        if self.owns(request)
            || request.address == 0x20004001
            || (0x20004014..=0x2000401d).contains(&request.address)
            || request.address == 0x20004000 && request.width != Width::Byte
        {
            return self.register(request);
        }
        self.inner.begin(request)
    }
    fn poll(&mut self, request: Request, token: u64) -> Reply<BusError> {
        if self.controller.pending[self.processor] {
            if token != 1
                || *self.inner.inner.inner.inner.inner.pending != Some(request)
                || !self.owns(request)
            {
                return Reply::Fault(BusError::InvalidContinuation);
            }
            return self.register(request);
        }
        self.inner.poll(request, token)
    }
}
