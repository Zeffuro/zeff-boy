use super::*;
use crate::x32::{
    startup,
    video_owner::{fm_request, fm_value},
};
use system::System;
use zeff_sh2::bus::{Bus, Reply};

pub(in crate::x32) struct Port<'a> {
    pub inner: startup::Port<'a>,
    pub video: &'a mut Video,
    pub system: &'a System,
    pub dreq_available: bool,
    pub processor: usize,
    pub upper: u8,
    pub handover: bool,
}
impl Port<'_> {
    fn read_dreq(&mut self, request: Request) -> Reply<BusError> {
        let bus = &mut self.inner.inner.inner.inner;
        let rv = bus.rom_rv || bus.save.as_ref().is_some_and(|view| view.rv);
        let value = match self.system.read_sh2_dreq(request, rv) {
            Ok(value) => value,
            Err(error) => return Reply::Fault(error),
        };
        if !bus.granted {
            *bus.pending = Some(request);
            return Reply::Pending {
                token: 1,
                wait_ticks: 0,
            };
        }
        bus.granted = false;
        *bus.pending = None;
        Reply::Ready(value)
    }
    pub(in crate::x32) fn preflight(&self, request: Request) -> Result<(), BusError> {
        if fm_request(request) {
            if let Some(value) = request.write {
                let byte = if request.width == Width::Word {
                    value >> 8
                } else {
                    value
                };
                if byte > 255 {
                    return Err(BusError::VideoUnavailable);
                }
                if fm_value(request) != self.video.fm() && !self.handover {
                    return Err(BusError::VideoBusy);
                }
            }
            Ok(())
        } else {
            self.video.preflight(Side::Sh2, request)
        }
    }
    pub(in crate::x32) fn register(&mut self, request: Request) -> Reply<BusError> {
        if self.video.active_config().is_some()
            && crate::x32::cache::Cache::framebuffer_read_request(request)
        {
            let reply = self.inner.inner.inner.inner.cache.read_framebuffer(
                self.video,
                request,
                &mut self.inner.inner.inner.inner.granted,
                self.video.pending[self.processor],
            );
            match reply {
                Reply::Pending { .. } => {
                    self.video.pending[self.processor] = true;
                    *self.inner.inner.inner.inner.pending = Some(request);
                }
                Reply::Ready(_) => {
                    self.video.pending[self.processor] = false;
                    *self.inner.inner.inner.inner.pending = None;
                }
                Reply::Fault(_) => {}
            }
            return reply;
        }
        if let Err(error) = self.preflight(request) {
            return Reply::Fault(error);
        }
        let framebuffer_write = self.video.active_config().is_some()
            && request.write.is_some()
            && ((0x04000000..0x04040000).contains(&request.address)
                || (0x24000000..0x24040000).contains(&request.address));
        if framebuffer_write
            && let Err(error) = self
                .inner
                .inner
                .inner
                .inner
                .cache
                .preflight_video_write(request)
        {
            return Reply::Fault(error);
        }
        let palette_wait = self.video.fm()
            && self.video.active_config().is_some()
            && self.video.is_palette(Side::Sh2, request)
            && (self.video.busy()
                || !self
                    .video
                    .palette_ready_at(self.video.master_clock().unwrap()));
        if !self.inner.inner.inner.inner.granted
            || palette_wait
            || self.video.active_fill_waits(Side::Sh2, request)
        {
            self.video.pending[self.processor] = true;
            *self.inner.inner.inner.inner.pending = Some(request);
            return Reply::Pending {
                token: 1,
                wait_ticks: 0,
            };
        }
        let result = if fm_request(request) {
            if request.write.is_some() {
                let pending = self.video.pending[self.processor];
                self.video.pending[self.processor] = false;
                let result = self.video.set_fm(fm_value(request));
                if result.is_err() {
                    self.video.pending[self.processor] = pending;
                }
                result.map(|()| 0)
            } else {
                Ok(u32::from(self.upper) | (u32::from(self.video.fm()) << 7))
            }
        } else if self.video.active_config().is_some() {
            match self.video.active_beat(self.processor, request) {
                Ok(Some(value)) => Ok(value),
                Ok(None) => {
                    self.inner.inner.inner.inner.granted = false;
                    self.video.pending[self.processor] = true;
                    *self.inner.inner.inner.inner.pending = Some(request);
                    return Reply::Pending {
                        token: 1,
                        wait_ticks: 0,
                    };
                }
                Err(error) => Err(error),
            }
        } else {
            self.video.access(Side::Sh2, request)
        };
        match result {
            Ok(value) => {
                if framebuffer_write {
                    self.inner
                        .inner
                        .inner
                        .inner
                        .cache
                        .complete_video_write(request);
                }
                self.inner.inner.inner.inner.granted = false;
                self.video.pending[self.processor] = false;
                *self.inner.inner.inner.inner.pending = None;
                Reply::Ready(value)
            }
            Err(error) => Reply::Fault(error),
        }
    }
}
impl Bus for Port<'_> {
    type Error = BusError;
    fn binding(&self) -> u64 {
        self.inner.binding()
    }
    fn begin(&mut self, request: Request) -> Reply<BusError> {
        if self.inner.inner.inner.inner.pending.is_some() {
            return Reply::Fault(BusError::InvalidContinuation);
        }
        if System::sh2_dreq_address(request.address) {
            return self.read_dreq(request);
        }
        if let Some(reply) = self
            .inner
            .inner
            .inner
            .begin_dmac(request, self.dreq_available)
        {
            return reply;
        }
        if request.address == 0x20004000 || self.video.owns_address(Side::Sh2, request.address) {
            return self.register(request);
        }
        self.inner.begin(request)
    }
    fn poll(&mut self, request: Request, token: u64) -> Reply<BusError> {
        if System::sh2_dreq_address(request.address) {
            if token != 1 || *self.inner.inner.inner.inner.pending != Some(request) {
                return Reply::Fault(BusError::InvalidContinuation);
            }
            return self.read_dreq(request);
        }
        if self.video.pending[self.processor] {
            if token != 1 || *self.inner.inner.inner.inner.pending != Some(request) {
                return Reply::Fault(BusError::InvalidContinuation);
            }
            return self.register(request);
        }
        self.inner.poll(request, token)
    }
}
