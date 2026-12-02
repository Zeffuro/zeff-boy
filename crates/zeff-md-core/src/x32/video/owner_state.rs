use super::*;
use crate::x32::{InstructionModel, video_owner::fm_request};

impl InstructionModel {
    pub(in crate::x32) fn validate_video_owner(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.video.is_some() == self.system.is_some(),
            "blank video/system owner mismatch"
        );
        if let Some(caches) = &self.cache {
            for (index, cache) in caches.iter().enumerate() {
                cache.validate_framebuffer_owner(
                    self.video.as_deref(),
                    index,
                    self.pending[index],
                )?;
            }
        }
        let Some(video) = &self.video else {
            return Ok(());
        };
        anyhow::ensure!(self.main.is_some(), "blank video without MAIN boundary");
        video.validate()?;
        self.system.as_ref().unwrap().validate()?;
        let control = self.control.as_ref().unwrap();
        anyhow::ensure!(control.released() || !video.busy(), "held video fill");
        video.validate_elapsed(self.initialization.as_ref().unwrap().elapsed_clocks())?;
        for index in 0..2 {
            video.validate_active_pending(index, self.pending[index])?;
            if video.active_config().is_some()
                && self.pending[index].is_some_and(|r| {
                    r.write.is_some()
                        && ((0x04000000..0x04040000).contains(&r.address)
                            || (0x24000000..0x24040000).contains(&r.address))
                })
            {
                self.cache.as_ref().unwrap()[index]
                    .preflight_video_write(self.pending[index].unwrap())
                    .map_err(|e| anyhow::anyhow!("{e:?}"))?;
            }
            let intercepted = !self.pending[index]
                .is_some_and(|request| self.interrupts.is_some() && self.owns_irq_request(request))
                && self.pending[index].is_some_and(|request| {
                    request.address == 0x20004000 || video.owns_address(Side::Sh2, request.address)
                });
            anyhow::ensure!(
                video.pending[index] == intercepted,
                "video pending owner mismatch"
            );
            if !video.pending[index] {
                continue;
            }
            anyhow::ensure!(
                !control.owns_register(index)
                    && !self.startup.as_ref().unwrap().owns_register(index)
                    && !self.initialization.as_ref().unwrap().owns_register(index),
                "multiple video transaction owners"
            );
            let request = self.pending[index]
                .ok_or_else(|| anyhow::anyhow!("video transaction without CPU request"))?;
            if fm_request(request) {
                if let Some(value) = request.write {
                    let byte = if request.width == Width::Word {
                        value >> 8
                    } else {
                        value
                    };
                    anyhow::ensure!(byte <= 255, "FM transaction input mismatch");
                }
            } else {
                anyhow::ensure!(
                    video.owns_address(Side::Sh2, request.address),
                    "unowned video transaction"
                );
                let mut admission = (**video).clone();
                admission.fill = None;
                admission.elapsed = 0;
                admission.pending = [false; 2];
                admission
                    .preflight(Side::Sh2, request)
                    .map_err(|error| anyhow::anyhow!("invalid video transaction: {error:?}"))?;
            }
        }
        Ok(())
    }
}
