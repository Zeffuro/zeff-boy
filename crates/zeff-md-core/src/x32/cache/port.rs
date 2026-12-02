use super::*;
use crate::x32::BusError;
use zeff_sh2::bus::{Bus, Reply};

pub(in crate::x32) struct Port<'a> {
    pub sdram_write_through: bool,
    pub boot: &'a [u8],
    pub cartridge: &'a [u8],
    pub save: Option<cartridge_save::SaveView<'a>>,
    pub rom_rv: bool,
    pub binding: u64,
    pub sdram: &'a mut std::sync::Arc<[u8]>,
    pub communication: &'a mut [u8; 16],
    pub pending: &'a mut Option<Request>,
    pub cache: &'a mut Cache,
    pub granted: bool,
}

impl Port<'_> {
    fn external(&mut self, request: Request) -> Reply<BusError> {
        if let Some(offset) = cartridge_save::cart_offset(request)
            && let Some(view) = &mut self.save
        {
            if self
                .cache
                .external
                .is_some_and(|pending| pending != request)
            {
                return Reply::Fault(BusError::InvalidContinuation);
            }
            let canonical = Request {
                address: offset,
                ..request
            };
            if let Err(error) =
                cartridge_save::preflight_shape(view.save, self.cartridge, canonical)
            {
                self.cache.external = None;
                return Reply::Fault(error);
            }
            if !view.rv
                && let Err(error) =
                    cartridge_save::preflight_sh2(view.save, self.cartridge, canonical)
            {
                self.cache.external = None;
                return Reply::Fault(error);
            }
            if view.rv || !self.granted {
                self.cache.external = Some(request);
                return Reply::Pending {
                    token: 1,
                    wait_ticks: 0,
                };
            }
            self.granted = false;
            self.cache.external = None;
            return match if request.write.is_some() {
                cartridge_save::write_sh2(view.save, self.cartridge, canonical).map(|()| 0)
            } else {
                cartridge_save::read_sh2(view.save, self.cartridge, canonical)
            } {
                Ok(value) => Reply::Ready(value),
                Err(error) => Reply::Fault(error),
            };
        }
        let pending = self.cache.external.is_some();
        let blocked = self.rom_rv && cartridge_save::cart_offset(request).is_some();
        let mut port = memory::Port {
            boot: self.boot,
            cartridge: self.cartridge,
            binding: self.binding,
            sdram: self.sdram,
            communication: self.communication,
            pending: &mut self.cache.external,
            granted: self.granted && !blocked,
        };
        let reply = if pending {
            port.poll(request, 1)
        } else {
            port.begin(request)
        };
        if !blocked {
            self.granted = port.granted;
        }
        reply
    }

    fn refill(&mut self, mut fill: Fill) -> Reply<BusError> {
        loop {
            let request = fill.next();
            match self.external(request) {
                Reply::Ready(value) => {
                    let offset = (request.address & 15) as usize;
                    fill.data[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
                    fill.count += 1;
                    if fill.count == 4 {
                        let set = &mut self.cache.sets[index(fill.request.address)];
                        let way = usize::from(fill.way);
                        let result = memory::read(
                            &fill.data,
                            (fill.request.address & 15) as usize,
                            fill.request.width,
                        );
                        // Full-line publication is a functional transaction, not physical tag timing.
                        set.lines[way] = Some(Line {
                            tag: tag(fill.request.address),
                            data: fill.data,
                        });
                        set.lru = touch(set.lru, way);
                        self.cache
                            .sync_ram_line(way, index(fill.request.address), fill.data);
                        return Reply::Ready(result);
                    }
                }
                Reply::Pending { .. } => {
                    self.cache.fill = Some(fill);
                    return Reply::Pending {
                        token: 1,
                        wait_ticks: 0,
                    };
                }
                Reply::Fault(error) => {
                    self.cache.external = None;
                    return Reply::Fault(error);
                }
            }
        }
    }

    fn validate_request(&self, request: Request) -> Result<(), BusError> {
        if let Some(offset) = cartridge_save::cart_offset(request)
            && let Some(view) = &self.save
        {
            return cartridge_save::preflight_shape(
                view.save,
                self.cartridge,
                Request {
                    address: offset,
                    ..request
                },
            );
        }
        memory::validate_request(self.boot.len(), self.cartridge.len(), request)
    }

    fn transfer(&mut self, request: Request) -> Reply<BusError> {
        if let Some(fill) = self.cache.fill.take() {
            return self.refill(fill);
        }
        if request.address == CCR
            && request.width == Width::Byte
            && request.kind == AccessKind::Data
        {
            return match request.write {
                Some(value) => match self.cache.control(value as u8) {
                    Ok(()) => Reply::Ready(0),
                    Err(error) => Reply::Fault(error),
                },
                None => Reply::Ready(u32::from(self.cache.ccr)),
            };
        }
        if ram::owns(request.address) {
            return match self.cache.ram_access(request) {
                Ok(value) => Reply::Ready(value),
                Err(error) => Reply::Fault(error),
            };
        }
        if let Err(error) = self.validate_request(request) {
            return Reply::Fault(error);
        }
        if memory::boot_write_ignored(self.boot.len(), request) || !self.cache.enabled() {
            return self.external(request);
        }
        let hit = self.cache.hit(request.address);
        if request.address >= 0x20000000 {
            if request.write.is_some()
                && let Some(way) = hit
            {
                if !sdram_write_allowed(request, self.sdram_write_through) {
                    return Reply::Fault(BusError::CacheThroughWriteHitUnavailable);
                }
                let reply = self.external(request);
                if matches!(reply, Reply::Ready(_)) {
                    let set = &mut self.cache.sets[index(request.address)];
                    set.lru = touch(set.lru, way);
                }
                return reply;
            }
            return self.external(request);
        }
        if (0x4000..0x1000000).contains(&request.address) {
            return Reply::Fault(BusError::CacheLineUnavailable(request.address));
        }
        if let Some(value) = request.write {
            let reply = self.external(request);
            if matches!(reply, Reply::Ready(_))
                && let Some(way) = hit
            {
                let set = &mut self.cache.sets[index(request.address)];
                memory::write(
                    &mut set.lines[way].as_mut().unwrap().data,
                    (request.address & 15) as usize,
                    request.width,
                    value,
                );
                set.lru = touch(set.lru, way);
                let data = set.lines[way].unwrap().data;
                self.cache.sync_ram_line(way, index(request.address), data);
            }
            return reply;
        }
        if let Some(way) = hit {
            let set = &mut self.cache.sets[index(request.address)];
            let value = memory::read(
                &set.lines[way].unwrap().data,
                (request.address & 15) as usize,
                request.width,
            );
            set.lru = touch(set.lru, way);
            return Reply::Ready(value);
        }
        if self.cache.no_allocate(request) {
            return self.external(request);
        }
        if Cache::validate_line(self.boot, self.cartridge, request.address & !15).is_err() {
            return Reply::Fault(BusError::CacheLineUnavailable(request.address));
        }
        let Some(way) = self.cache.replacement(request.address) else {
            return Reply::Fault(BusError::InvalidContinuation);
        };
        self.refill(Fill {
            request,
            way: way as u8,
            count: 0,
            data: [0; 16],
        })
    }

    fn finish(&mut self, request: Request, reply: Reply<BusError>) -> Reply<BusError> {
        *self.pending = matches!(reply, Reply::Pending { .. }).then_some(request);
        reply
    }
}

impl Bus for Port<'_> {
    type Error = BusError;
    fn binding(&self) -> u64 {
        self.binding
    }
    fn begin(&mut self, request: Request) -> Reply<BusError> {
        if self.pending.is_some()
            || self.cache.fill.is_some()
            || self.cache.external.is_some()
            || self.cache.framebuffer.is_some()
        {
            return Reply::Fault(BusError::InvalidContinuation);
        }
        let reply = self.transfer(request);
        self.finish(request, reply)
    }
    fn poll(&mut self, request: Request, token: u64) -> Reply<BusError> {
        if token != 1 || *self.pending != Some(request) || ram::owns(request.address) {
            return Reply::Fault(BusError::InvalidContinuation);
        }
        let reply = self.transfer(request);
        self.finish(request, reply)
    }
}
