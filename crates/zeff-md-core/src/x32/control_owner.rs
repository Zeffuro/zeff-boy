use super::*;

impl InstructionModel {
    pub(crate) fn enable_control_boundary(
        &mut self,
        vector: Vec<u8>,
        unused: u8,
    ) -> anyhow::Result<()> {
        let control = control::Control::new(vector, unused)?;
        let mut reset = Cpu::default();
        reset.begin_reset(ResetKind::PowerOn).unwrap();
        anyhow::ensure!(
            self.control.is_none()
                && self.cartridge.is_some()
                && self.cpus == [reset.clone(), reset]
                && self.pending == [None; 2],
            "control boundary requires fresh cartridge CPU owners"
        );
        anyhow::ensure!(
            self.initialization.as_deref() == Some(&initialization::Controller::default())
                && self.cache.as_ref().is_some_and(|caches| caches
                    .iter()
                    .all(|cache| cache == &cache::Cache::default())),
            "control boundary requires fresh peripherals"
        );
        let mut digest = Sha256::new();
        digest.update(b"32X external post-readiness control boundary 1");
        digest.update(self.identity);
        digest.update(&control.vector);
        digest.update([unused]);
        self.identity = digest.finalize().into();
        let binding = u64::from_le_bytes(self.identity[..8].try_into().unwrap()) & !1;
        self.bindings = [binding, binding | 1];
        self.control = Some(Box::new(control));
        Ok(())
    }
    pub(crate) fn read_main_mapping(
        &self,
        address: u32,
        width: Width,
    ) -> Option<Result<u32, BusError>> {
        if let Some(result) = self.read_main_special(address, width) {
            return Some(result);
        }
        if let Some(result) = self.read_rv_aperture(address, width) {
            return Some(result);
        }
        if address == 0xa15101
            && width == Width::Byte
            && let Some(main) = &self.main
        {
            return Some(Ok(main.lower(self.control.as_ref().unwrap().stage)));
        }
        self.control.as_ref()?.read_map(
            self.cartridge.as_deref().unwrap_or_default(),
            address,
            width,
        )
    }
    pub(crate) fn preflight_main_control(&self, address: u32, value: u8) -> Result<(), BusError> {
        let control = self
            .control
            .as_ref()
            .ok_or(BusError::ControlBoundaryUnavailable)?;
        if address == 0xa15105 {
            return if value < 4 {
                Ok(())
            } else {
                Err(BusError::ControlBoundaryUnavailable)
            };
        }
        if address != 0xa15101 || !matches!(value, 1 | 3) || control.stage == 0 && value == 3 {
            return Err(BusError::ControlBoundaryUnavailable);
        }
        if control.stage != value
            && self
                .video
                .as_ref()
                .is_some_and(|video| video.busy() || video.pending.iter().any(|pending| *pending))
        {
            return Err(BusError::VideoBusy);
        }
        if control.stage != value
            && (self.pending != [None; 2]
                || self.cpus.iter().any(|cpu| {
                    cpu.halted()
                        || cpu.sleeping()
                        || cpu.pending_branch().is_some()
                        || cpu.accepted_interrupt().is_some()
                }))
        {
            return Err(BusError::ControlBusy);
        }
        Ok(())
    }
    pub(crate) fn write_main_control(&mut self, address: u32, value: u8) -> Result<(), BusError> {
        self.preflight_main_control(address, value)?;
        if address == 0xa15105 {
            self.control.as_mut().unwrap().bank = value;
            return Ok(());
        }
        if self.control.as_ref().unwrap().stage != value {
            self.restart_owners();
            let control = self.control.as_mut().unwrap();
            control.stage = value;
            control.active = [false; 2];
        }
        Ok(())
    }
    pub(crate) fn has_control_boundary(&self) -> bool {
        self.control.is_some()
    }
}
