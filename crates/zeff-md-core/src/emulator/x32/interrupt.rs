use super::*;

impl Emulator {
    pub fn new_synthetic_x32_interrupt_post_ready(
        rom: Vec<u8>,
        config: LoadConfig,
        model: InstructionModel,
        vector: Vec<u8>,
        profile: crate::x32::InterruptBootConfig,
    ) -> Result<Self> {
        let mut machine = match profile.base {
            crate::x32::InterruptBaseProfile::Hint(base) => {
                Self::new_synthetic_x32_hint_post_ready(rom, config, model, vector, base)?
            }
            crate::x32::InterruptBaseProfile::Serial(base) => {
                Self::new_synthetic_x32_serial_post_ready(rom, config, model, vector, base)?
            }
        };
        machine
            .bus
            .x32
            .as_mut()
            .unwrap()
            .enable_adapter_interrupts(profile.interrupts)?;
        machine.validate_x32_state()?;
        Ok(machine)
    }
    pub fn signal_synthetic_x32_interrupt(
        &mut self,
        event: crate::x32::AdapterInterruptEvent,
    ) -> Result<()> {
        self.bus
            .x32
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("32X absent"))?
            .signal_adapter_interrupt(event)
    }
}
