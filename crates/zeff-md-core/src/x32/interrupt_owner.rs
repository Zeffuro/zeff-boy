use super::*;
use initialization::OnChipSource;
use zeff_sh2::Interrupt;
use zeff_sh2::bus::{AccessKind, Request};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InterruptBaseProfile {
    Hint(HintBootConfig),
    Serial(SerialBootConfig),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InterruptBootConfig {
    pub base: InterruptBaseProfile,
    pub interrupts: AdapterInterruptConfig,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AdapterInterruptSnapshot {
    pub masks: [u8; 2],
    pub latched: [u8; 2],
    pub history: u8,
    pub accepted: [Option<zeff_sh2::Interrupt>; 2],
}
pub(super) fn irq_priority(event: Interrupt) -> u8 {
    match event {
        Interrupt::Nmi => 16,
        Interrupt::Irq { level, .. } => level,
    }
}

impl InstructionModel {
    pub(super) fn step_with_onchip_irq<B: zeff_sh2::bus::Bus<Error = BusError>>(
        cpu: &mut Cpu,
        port: &mut B,
        pending: Option<(OnChipSource, Interrupt)>,
        accepted: &mut Option<OnChipSource>,
    ) -> Result<Step, ServiceError> {
        if let Some((source, event)) = pending
            && cpu
                .begin_interrupt(port, event)
                .map_err(ServiceError::Interrupt)?
        {
            *accepted = Some(source);
        }
        cpu.step(port).map_err(ServiceError::Cpu)
    }

    pub(crate) fn enable_adapter_interrupts(
        &mut self,
        config: AdapterInterruptConfig,
    ) -> anyhow::Result<()> {
        self.validate_owner()?;
        anyhow::ensure!(
            self.interrupts.is_none()
                && self.video.is_some()
                && self.hint.is_some()
                && self.control.as_ref().is_some_and(|c| c.stage == 0)
                && self
                    .initialization
                    .as_ref()
                    .is_some_and(|c| c.elapsed_clocks() == 0)
                && self.pwm_snapshot().is_some()
                && self.pending == [None; 2],
            "interrupt owner requires fresh held HINT/PWM profile"
        );
        let controller = interrupt::Controller::new(config)?;
        let mut digest = Sha256::new();
        digest.update(b"32X functional local enabled-occurrence latches, retained masked CMD, local status, shared ADEN/RES and host reset epoch, external video/reset source inputs 1");
        digest.update(b"MAIN PWM functional unused-write ignore; only low routing bits write 1");
        digest.update(self.identity);
        digest.update([config.policy.tag(), config.unused_sh2_mask]);
        digest.update(config.unused_main_command.to_le_bytes());
        self.identity = digest.finalize().into();
        let binding = u64::from_le_bytes(self.identity[..8].try_into().unwrap()) & !1;
        self.bindings = [binding, binding | 1];
        self.interrupts = Some(Box::new(controller));
        Ok(())
    }
    pub(crate) fn irq_main_address(&self, address: u32) -> bool {
        self.interrupts.is_some() && matches!(address, 0xa15102 | 0xa15103)
    }
    pub(super) fn owns_irq_request(&self, request: Request) -> bool {
        interrupt::port::owns(request)
            || self
                .video
                .as_ref()
                .is_some_and(|v| v.clear_read_value(request).is_some())
    }
    pub(super) fn irq_pending(&self, index: usize) -> bool {
        self.interrupts.as_ref().is_some_and(|i| i.pending[index])
    }
    pub(super) fn preflight_main_irq(&self, request: Request) -> Result<(), BusError> {
        let controller = self
            .interrupts
            .as_ref()
            .ok_or(BusError::InterruptUnavailable)?;
        controller.preflight_command(request)?;
        if !self.processors_released()
            && request.write.is_some_and(|v| {
                !(request.width == Width::Byte && request.address == 0xa15102) && v & 3 != 0
            })
        {
            return Err(BusError::InterruptUnavailable);
        }
        Ok(())
    }
    pub fn signal_adapter_interrupt(&mut self, event: AdapterInterruptEvent) -> anyhow::Result<()> {
        anyhow::ensure!(self.processors_released(), "reset-held external IRQ input");
        anyhow::ensure!(
            self.active_video_clock().is_none() || event == AdapterInterruptEvent::Reset,
            "active video owns H/V sources"
        );
        self.interrupts
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("interrupt owner absent"))?
            .occurrence(event);
        Ok(())
    }
    pub fn adapter_interrupt_snapshot(&self) -> Option<AdapterInterruptSnapshot> {
        let owner = self.interrupts.as_ref()?;
        let mut read = (**owner).clone();
        let request = Request {
            address: 0x20004001,
            width: Width::Byte,
            kind: AccessKind::Data,
            write: None,
        };
        Some(AdapterInterruptSnapshot {
            masks: [
                read.access_mask(0, request).unwrap() as u8,
                read.access_mask(1, request).unwrap() as u8,
            ],
            latched: [owner.latched(0).unwrap(), owner.latched(1).unwrap()],
            history: owner.history(),
            accepted: owner.accepted.map(|s| s.map(|s| s.interrupt())),
        })
    }
    pub(super) fn validate_interrupts(&self) -> anyhow::Result<()> {
        for index in 0..2 {
            let adapter = self
                .interrupts
                .as_ref()
                .and_then(|owner| owner.accepted[index]);
            let onchip = self
                .initialization
                .as_ref()
                .map(|owner| owner.accepted_onchip_irq(index))
                .transpose()?
                .flatten();
            anyhow::ensure!(
                (onchip.is_none() || adapter.is_none())
                    && adapter.map(|source| source.interrupt()).or(onchip)
                        == self.cpus[index].accepted_interrupt(),
                "interrupt CPU witness mismatch"
            );
        }
        let Some(owner) = &self.interrupts else {
            return Ok(());
        };
        owner.validate()?;
        anyhow::ensure!(
            self.video.is_some() && self.pwm_snapshot().is_some() && self.hint.is_some(),
            "incomplete interrupt composition"
        );
        anyhow::ensure!(
            (owner.history() & 1 != 0) == self.pwm_snapshot().unwrap().source_history,
            "PWM source/latch history mismatch"
        );
        if let Some(history) = self.video.as_ref().and_then(|v| v.active_history()) {
            anyhow::ensure!(
                owner.history() & 12 == history,
                "active raster IRQ source history"
            );
        }
        if !self.processors_released() {
            anyhow::ensure!(
                **owner == interrupt::Controller::new(owner.config())?,
                "active held interrupt owner"
            );
        }
        for index in 0..2 {
            anyhow::ensure!(
                owner.pending[index]
                    == self.pending[index].is_some_and(|r| self.owns_irq_request(r)),
                "IRQ transaction ownership differs"
            );
            if owner.pending[index] {
                anyhow::ensure!(
                    owner.accepted[index].is_none()
                        && !self.control.as_ref().unwrap().owns_register(index)
                        && !self.startup.as_ref().unwrap().owns_register(index)
                        && !self.video.as_ref().unwrap().pending[index]
                        && !self.initialization.as_ref().unwrap().owns_register(index),
                    "multiple IRQ transaction owners"
                );
                let request = self.pending[index]
                    .ok_or_else(|| anyhow::anyhow!("IRQ transaction without CPU request"))?;
                anyhow::ensure!(self.owns_irq_request(request), "IRQ transaction shape");
                if interrupt::port::combined(request) {
                    owner
                        .preflight_mask(
                            index,
                            Request {
                                address: 0x20004001,
                                width: Width::Byte,
                                write: request.write.map(|v| v & 255),
                                ..request
                            },
                        )
                        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
                    if let Some(v) = request.write {
                        anyhow::ensure!(v <= 65535, "IRQ/FM pending inputs");
                    }
                } else if request.address == 0x20004001 {
                    owner
                        .preflight_mask(index, request)
                        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
                } else if self
                    .video
                    .as_ref()
                    .unwrap()
                    .clear_read_value(request)
                    .is_none()
                {
                    owner
                        .preflight_clear(index, request)
                        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
                }
            }
        }
        Ok(())
    }
}
