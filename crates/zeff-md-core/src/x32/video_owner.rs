use super::*;
use video::{Side, Video, system::System};
use zeff_sh2::bus::{AccessKind, Request};

pub(super) fn video_address(side: Side, address: u32) -> bool {
    match side {
        Side::Main => {
            (0xa15180..0xa1518c).contains(&address)
                || (0xa15200..0xa15400).contains(&address)
                || (0x840000..0x880000).contains(&address)
        }
        Side::Sh2 => {
            (0x20004100..0x2000410c).contains(&address)
                || (0x20004200..0x20004400).contains(&address)
                || (0x24000000..0x24040000).contains(&address)
        }
    }
}
pub(super) fn fm_request(request: Request) -> bool {
    request.address == 0x20004000
        && request.kind == AccessKind::Data
        && (request.width == Width::Byte
            || request.width == Width::Word && request.write.is_some_and(|value| value & 255 == 0))
}
pub(super) fn fm_value(request: Request) -> bool {
    request.write.unwrap()
        & if request.width == Width::Word {
            0x8000
        } else {
            0x80
        }
        != 0
}
impl InstructionModel {
    // Zeroed blank storage, fill-only FEN and quiescent DREQ are explicit functional epochs.
    pub(crate) fn enable_blank_video(
        &mut self,
        config: BlankVideoConfig,
        pal: bool,
    ) -> anyhow::Result<()> {
        self.validate_owner()?;
        anyhow::ensure!(
            self.video.is_none()
                && self.main.is_some()
                && self.control.as_ref().is_some_and(|c| c.stage == 0),
            "blank video requires fresh held MAIN owner"
        );
        let video = Video::new(config, pal)?;
        let system = System::new();
        let mut writer = zeff_emu_common::save_state::StateWriter::new();
        video.write_state(&mut writer);
        system.write_state(&mut writer);
        let mut digest = Sha256::new();
        digest.update(
            b"32X detached blank video, zero quiescent DREQ, shared FM, preserved unused writes 1",
        );
        digest.update(self.identity);
        digest.update(writer.into_bytes());
        self.identity = digest.finalize().into();
        let binding = u64::from_le_bytes(self.identity[..8].try_into().unwrap()) & !1;
        self.bindings = [binding, binding | 1];
        self.video = Some(Box::new(video));
        self.system = Some(system);
        Ok(())
    }
    pub fn blank_video_snapshot(&self) -> Option<BlankVideoSnapshot> {
        self.video.as_ref().map(|video| video.snapshot())
    }
    pub fn bootstrap_system_snapshot(&self) -> Option<BootstrapSystemSnapshot> {
        self.system.as_ref().map(System::snapshot)
    }
    pub(crate) fn main_special_address(&self, address: u32) -> bool {
        self.video.is_some()
            && (address == 0xa15100
                || self.parallel.is_some() && address == 0xa15107
                || self.main_dreq_control_address(address)
                || self.irq_main_address(address)
                || System::address(address)
                || (0xa15130..0xa1513a).contains(&address)
                || video_address(Side::Main, address))
    }
    pub(super) fn video_handover_available(&self, current: Option<usize>) -> bool {
        let Some(video) = &self.video else {
            return false;
        };
        !video.busy()
            && self.pending.iter().enumerate().all(|(index, request)| {
                request.is_none()
                    || video.config().policy
                        == BlankVideoPolicy::FunctionalPeerIndependentSevenPlusThreeWordsNextAddress
                        && (current == Some(index)
                            || request.is_some_and(|r| {
                                r.address != 0x20004000 && !video.owns_address(Side::Sh2, r.address)
                            }))
                    || current == Some(index)
                        && (self.interrupts.is_some()
                            || video.pending[index] && request.is_some_and(fm_request))
            })
    }
    fn main_pwm_request(&self, mut request: Request) -> Request {
        request.address = request.address - 0xa15100 + 0x20004000;
        if request.address == 0x20004030
            && let Some(value) = request.write
        {
            request.write =
                Some(u32::from(self.pwm_snapshot().unwrap().control & !15) | (value & 15));
        }
        request
    }
    pub(crate) fn preflight_main_special(&self, request: Request) -> Result<(), BusError> {
        if let Some(result) = self.preflight_parallel_rv(request) {
            return result;
        }
        if self.main_dreq_control_address(request.address) {
            return self.preflight_main_dreq_control(request);
        }
        if self.irq_main_address(request.address) {
            return self.preflight_main_irq(request);
        }
        let video = self.video.as_ref().ok_or(BusError::VideoUnavailable)?;
        if request.kind != AccessKind::Data {
            return Err(BusError::VideoUnavailable);
        }
        if request.address == 0xa15100 {
            if request.width != Width::Byte {
                return Err(BusError::VideoUnavailable);
            }
            if let Some(value) = request.write {
                if value > 255 {
                    return Err(BusError::VideoUnavailable);
                }
                if (value & 0x80 != 0) != video.fm() && !self.video_handover_available(None) {
                    return Err(BusError::VideoBusy);
                }
            }
            return Ok(());
        }
        if System::address(request.address) {
            return self
                .system
                .as_ref()
                .unwrap()
                .preflight(request, self.has_rom_rv());
        }
        if (0xa15130..0xa1513a).contains(&request.address) {
            if !self.control.as_ref().unwrap().released() {
                return Err(BusError::VideoUnavailable);
            }
            if request.write.is_some()
                && request.width == Width::Byte
                && matches!(request.address, 0xa15130 | 0xa15131)
            {
                return Err(BusError::PwmProfileUnavailable);
            }
            if request.address == 0xa15130
                && request.write.is_some_and(|value| {
                    value > u32::from(u16::MAX) || self.interrupts.is_none() && value & 0xf070 != 0
                })
            {
                return Err(BusError::PwmProfileUnavailable);
            }
            return self
                .startup
                .as_ref()
                .unwrap()
                .preflight_main_pwm(self.main_pwm_request(request));
        }
        if !self.control.as_ref().unwrap().released() {
            return Err(BusError::VideoUnavailable);
        }
        video.preflight(Side::Main, request)
    }
    pub(crate) fn write_main_special(&mut self, request: Request) -> Result<(), BusError> {
        self.preflight_main_special(request)?;
        if let Some(result) = self.write_parallel_rv(request) {
            return result;
        }
        if self.main_dreq_control_address(request.address) {
            self.write_main_dreq_control(request);
            return Ok(());
        }
        if self.irq_main_address(request.address) {
            return self
                .interrupts
                .as_mut()
                .unwrap()
                .access_command(request)
                .map(|_| ());
        }
        if request.address == 0xa15100 {
            return self
                .video
                .as_mut()
                .unwrap()
                .set_fm(request.write.unwrap() & 0x80 != 0);
        }
        if request.address == 0xa15104 {
            return self.write_main_control(0xa15105, request.write.unwrap() as u8);
        }
        if System::address(request.address) {
            let dreq_available = self.has_rom_rv();
            return self
                .system
                .as_mut()
                .unwrap()
                .access(request, dreq_available);
        }
        if (0xa15130..0xa1513a).contains(&request.address) {
            let request = self.main_pwm_request(request);
            self.startup.as_mut().unwrap().complete_main_pwm(request)?;
            return Ok(());
        }
        self.video.as_mut().unwrap().access(Side::Main, request)?;
        Ok(())
    }
    pub(super) fn read_main_special(
        &self,
        address: u32,
        width: Width,
    ) -> Option<Result<u32, BusError>> {
        if let Some(result) = self.read_parallel_rv(Request {
            address,
            width,
            kind: AccessKind::Data,
            write: None,
        }) {
            return Some(result);
        }
        if !self.main_special_address(address) {
            return None;
        }
        let request = Request {
            address,
            width,
            kind: AccessKind::Data,
            write: None,
        };
        if self.main_dreq_control_address(address) {
            return Some(self.read_main_dreq_control(request));
        }
        Some((|| {
            self.preflight_main_special(request)?;
            if self.irq_main_address(address) {
                return self
                    .interrupts
                    .as_ref()
                    .unwrap()
                    .clone()
                    .access_command(request);
            }
            if address == 0xa15100 {
                return Ok(
                    u32::from(self.video.as_ref().unwrap().config().unused_main_upper)
                        | u32::from(self.video.as_ref().unwrap().fm()) << 7,
                );
            }
            if address == System::MAIN_DREQ_LENGTH {
                return Ok(self.system.as_ref().unwrap().read_dreq_length());
            }
            if (0xa15130..0xa1513a).contains(&address) {
                return self
                    .startup
                    .as_ref()
                    .unwrap()
                    .read_main_pwm(self.main_pwm_request(request));
            }
            self.video.as_ref().unwrap().read(Side::Main, request)
        })())
    }
}
