use super::*;
use zeff_sh2::bus::{Bus, Reply};

pub(in crate::x32) struct Port<'a> {
    pub inner: control::Port<'a>,
    pub startup: &'a mut Startup,
    pub processor: usize,
}
impl Port<'_> {
    fn register(&mut self, request: Request) -> Reply<BusError> {
        if let Err(error) = self.startup.preflight_register(request) {
            return Reply::Fault(error);
        }
        let ready =
            !Startup::pwm_address(request) || self.startup.pwm.as_ref().unwrap().ready(request);
        if self.inner.inner.inner.granted && ready {
            let value = match self.startup.complete_register(request) {
                Ok(value) => value,
                Err(error) => return Reply::Fault(error),
            };
            self.inner.inner.inner.granted = false;
            self.startup.pending[self.processor] = false;
            *self.inner.inner.inner.pending = None;
            Reply::Ready(value)
        } else {
            self.startup.pending[self.processor] = true;
            *self.inner.inner.inner.pending = Some(request);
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
        if self.inner.inner.inner.pending.is_some() {
            return Reply::Fault(BusError::InvalidContinuation);
        }
        // A9 is ignored by the timer register decode in the adjacent mirror.
        let timer_address = request.address | 0x200;
        if (0xfffffe10..=0xfffffe19).contains(&timer_address) {
            return match self.startup.timers[self.processor].access(
                Request {
                    address: timer_address,
                    ..request
                },
                self.startup.policy.tag() == 1,
            ) {
                Ok(value) => Reply::Ready(value),
                Err(error) => Reply::Fault(error),
            };
        }
        if Startup::register_request(request)
            || self.startup.pwm.is_some() && Startup::pwm_address(request)
        {
            return self.register(request);
        }
        if (0x20004014..=0x2000401c).contains(&request.address) || request.address == 0x20004001 {
            return Reply::Fault(BusError::StartupBoundaryUnavailable);
        }
        self.inner.begin(request)
    }
    fn poll(&mut self, request: Request, token: u64) -> Reply<BusError> {
        if self.startup.pending[self.processor] {
            if token != 1
                || *self.inner.inner.inner.pending != Some(request)
                || !self.startup.owns_request(request)
            {
                return Reply::Fault(BusError::InvalidContinuation);
            }
            return self.register(request);
        }
        self.inner.poll(request, token)
    }
}
