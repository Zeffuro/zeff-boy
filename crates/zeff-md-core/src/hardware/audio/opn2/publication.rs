use super::*;

pub(super) const LATCH_STEPS: usize = 4;
const LATCH_CHANNELS: [usize; CHANNELS] = [1, 5, 3, 0, 4, 2];

impl Opn2 {
    pub(in crate::hardware::audio) const CLOCKS_PER_LATCH: u64 =
        scheduler::SLOT_CLOCKS * LATCH_STEPS as u64;

    pub(super) fn publish_slot(&mut self, cycle: usize) -> bool {
        if !cycle.is_multiple_of(LATCH_STEPS) {
            return false;
        }
        let channel = LATCH_CHANNELS[cycle / LATCH_STEPS];
        if self.scheduler.ready & (1 << channel) == 0 {
            return false;
        }
        let value = self.scheduler.output[channel];
        let pan = self.channels[channel].pan() & (PAN_LEFT | PAN_RIGHT);
        let changed = self.output[channel] != value || self.output_pan[channel] != pan;
        self.output[channel] = value;
        self.output_pan[channel] = pan;
        changed
    }

    pub(crate) fn clocks_to_sample(&self) -> u64 {
        let interval = Self::CLOCKS_PER_LATCH;
        let phase = self.phase % interval;
        if phase < scheduler::SLOT_CLOCKS {
            scheduler::SLOT_CLOCKS - phase
        } else {
            interval + scheduler::SLOT_CLOCKS - phase
        }
    }
}

#[cfg(test)]
mod tests;
