use super::*;
use zeff_sh2::bus::{Bus, Reply};

pub(in crate::x32) struct Port<'a> {
    pub inner: super::super::cache::Port<'a>,
    pub controller: &'a mut Controller,
    pub processor: usize,
}

impl Port<'_> {
    pub(in crate::x32) fn begin_dmac(
        &mut self,
        request: Request,
        dreq_available: bool,
    ) -> Option<Reply<BusError>> {
        if !dmac::owns(request.address) {
            return None;
        }
        if self.inner.pending.is_some() {
            return Some(Reply::Fault(BusError::InvalidContinuation));
        }
        Some(
            match self
                .controller
                .dmac_access_on_board(self.processor, request, dreq_available)
            {
                Ok(value) => Reply::Ready(value),
                Err(error) => Reply::Fault(error),
            },
        )
    }

    fn division(&mut self, request: Request, polling: bool) -> Reply<BusError> {
        match self.controller.division[self.processor].access(request, polling) {
            Ok(Some(value)) => {
                *self.inner.pending = None;
                Reply::Ready(value)
            }
            Ok(None) => {
                *self.inner.pending = Some(request);
                Reply::Pending {
                    token: 1,
                    wait_ticks: 0,
                }
            }
            Err(error) => Reply::Fault(error),
        }
    }

    fn mode(&mut self, request: Request) -> Reply<BusError> {
        if let Err(error) = self.controller.mode_request(self.processor, request) {
            return Reply::Fault(error);
        }
        if self.inner.granted {
            self.inner.granted = false;
            self.controller.mode = true;
            self.controller.pending_mode[self.processor] = false;
            *self.inner.pending = None;
            Reply::Ready(0)
        } else {
            self.controller.pending_mode[self.processor] = true;
            *self.inner.pending = Some(request);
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
        if self.inner.pending.is_some() {
            return Reply::Fault(BusError::InvalidContinuation);
        }
        if let Some(value) = self.controller.disabled_ubc_access(self.processor, request) {
            return Reply::Ready(value);
        }
        if sci::owns(request.address) {
            return match self.controller.sci_access(self.processor, request) {
                Ok(value) => Reply::Ready(value),
                Err(error) => Reply::Fault(error),
            };
        }
        if let Some(reply) = self.begin_dmac(request, false) {
            return reply;
        }
        if intc::owns(request.address) {
            return match self.controller.intc[self.processor].access(request) {
                Ok(value) => Reply::Ready(value),
                Err(error) => Reply::Fault(error),
            };
        }
        if watchdog::owns(request.address) {
            return match self.controller.watchdog(self.processor, request) {
                Ok(value) => Reply::Ready(value),
                Err(error) => Reply::Fault(error),
            };
        }
        if division::owns(request.address) {
            return self.division(request, false);
        }
        if request.address >= 0xffffffe0 {
            return match self.controller.register(self.processor, request) {
                Ok(value) => Reply::Ready(value),
                Err(error) => Reply::Fault(error),
            };
        }
        if (0xffff8000..0xffff9000).contains(&request.address) {
            return self.mode(request);
        }
        if let Err(error) = self.controller.gate(self.processor, request.address) {
            return Reply::Fault(error);
        }
        self.inner.begin(request)
    }
    fn poll(&mut self, request: Request, token: u64) -> Reply<BusError> {
        if token != 1 || *self.inner.pending != Some(request) {
            return Reply::Fault(BusError::InvalidContinuation);
        }
        if self.controller.division[self.processor].pending() {
            return self.division(request, true);
        }
        if self.controller.pending_mode[self.processor] {
            return self.mode(request);
        }
        if let Err(error) = self.controller.gate(self.processor, request.address) {
            return Reply::Fault(error);
        }
        self.inner.poll(request, token)
    }
}
