use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HintVectorPolicy {
    FunctionalRetainedDataWords,
    FunctionalRetainedSupervisorVectorReads,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HintVectorConfig {
    pub policy: HintVectorPolicy,
    pub initial: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HintBootConfig {
    pub main: MainPostReadyConfig,
    pub video: BlankVideoConfig,
    pub save: Option<ParallelSaveConfig>,
    pub vector: HintVectorConfig,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Owner {
    pub config: HintVectorConfig,
    pub value: u32,
}

pub(crate) fn overlaps(address: u32, width: Width) -> bool {
    address < 0x74
        && address
            .checked_add(width.bytes())
            .is_some_and(|end| end > 0x70)
}

impl InstructionModel {
    pub(crate) fn enable_hint_vector(&mut self, config: HintVectorConfig) -> anyhow::Result<()> {
        self.validate_owner()?;
        anyhow::ensure!(
            self.hint.is_none()
                && self.video.is_some()
                && self
                    .control
                    .as_ref()
                    .is_some_and(|control| control.stage == 0),
            "vector owner requires fresh held MAIN profile"
        );
        let mut digest = Sha256::new();
        digest.update(match config.policy {
            HintVectorPolicy::FunctionalRetainedDataWords => {
                b"32X functional retained DATA Word vector70, both RV states 1".as_slice()
            }
            HintVectorPolicy::FunctionalRetainedSupervisorVectorReads => {
                b"32X functional retained DATA and supervisor Vector Word70 reads, both RV states 1"
                    .as_slice()
            }
        });
        digest.update(self.identity);
        digest.update([match config.policy {
            HintVectorPolicy::FunctionalRetainedDataWords => 1,
            HintVectorPolicy::FunctionalRetainedSupervisorVectorReads => 2,
        }]);
        digest.update(config.initial.to_le_bytes());
        self.identity = digest.finalize().into();
        let binding = u64::from_le_bytes(self.identity[..8].try_into().unwrap()) & !1;
        self.bindings = [binding, binding | 1];
        self.hint = Some(Owner {
            config,
            value: config.initial,
        });
        Ok(())
    }
    pub(crate) fn has_hint_owner(&self) -> bool {
        self.hint.is_some()
    }
    pub(crate) fn hint_vector_reads(&self) -> bool {
        self.hint.as_ref().is_some_and(|owner| {
            owner.config.policy == HintVectorPolicy::FunctionalRetainedSupervisorVectorReads
        })
    }
    pub fn hint_vector_value(&self) -> Option<u32> {
        self.hint.as_ref().map(|owner| owner.value)
    }
    pub(crate) fn hint_selected(&self) -> bool {
        self.hint.is_some()
            && self
                .control
                .as_ref()
                .is_some_and(|control| control.stage != 0)
    }
    pub(crate) fn preflight_hint(&self, address: u32, width: Width) -> Result<(), BusError> {
        if !self.hint_selected() || width != Width::Word || !matches!(address, 0x70 | 0x72) {
            return Err(BusError::HintVectorUnavailable(address));
        }
        Ok(())
    }
    pub(crate) fn read_hint(&self, address: u32, width: Width) -> Result<u32, BusError> {
        self.preflight_hint(address, width)?;
        Ok((self.hint.as_ref().unwrap().value >> if address == 0x70 { 16 } else { 0 }) & 0xffff)
    }
    pub(crate) fn write_hint(
        &mut self,
        address: u32,
        width: Width,
        value: u32,
    ) -> Result<(), BusError> {
        self.preflight_hint(address, width)?;
        if value > 65535 {
            return Err(BusError::HintVectorUnavailable(address));
        }
        let owner = self.hint.as_mut().unwrap();
        let shift = if address == 0x70 { 16 } else { 0 };
        owner.value = (owner.value & !(0xffff << shift)) | value << shift;
        Ok(())
    }
    pub(super) fn validate_hint(&self) -> anyhow::Result<()> {
        if let Some(owner) = &self.hint {
            anyhow::ensure!(
                self.video.is_some() && self.main.is_some(),
                "vector owner without MAIN/video"
            );
            anyhow::ensure!(
                self.control.as_ref().is_some_and(
                    |control| control.stage != 0 || owner.value == owner.config.initial
                ),
                "initial vector differs"
            );
        }
        Ok(())
    }
}
