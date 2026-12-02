use super::*;
use crate::x32::PwmTrace;

impl Audio {
    pub(crate) fn enable_pwm_output(&mut self) {
        self.pwm_output = Some(Box::new(Output::at_level([0; 2])));
    }

    pub(crate) fn restart_pwm_output(&mut self, level: [i32; 2]) {
        if let Some(output) = &mut self.pwm_output {
            **output = Output::at_level(if self.generation_enabled {
                level
            } else {
                [0; 2]
            });
        }
    }

    pub(crate) fn pwm_sample_phase(&self, before: u64) -> Option<u64> {
        (self.pwm_output.is_some() && self.generation_enabled).then(|| {
            let elapsed = before - self.now;
            let phase =
                u128::from(self.sample_phase) + u128::from(elapsed) * u128::from(self.sample_rate);
            (phase % u128::from(self.master_hz)) as u64
        })
    }

    pub(crate) fn publish_pwm(&mut self, trace: PwmTrace, phase: u64, elapsed: u64) {
        let master = u128::from(self.master_hz);
        let rate = u128::from(self.sample_rate);
        let units_at = |offset| u128::from(phase) + u128::from(offset) * rate;
        let total = (units_at(elapsed) / master) as u64;
        if total != 0 {
            self.flush_pending();
        }
        let output = self.pwm_output.as_mut().unwrap();
        let retained = total.min(SAMPLE_CAPACITY as u64);
        debug_assert!(retained <= self.len as u64);
        let first_retained = total - retained;
        let first_slot = (self.head + self.len - retained as usize) % SAMPLE_CAPACITY;
        let mut published = 0;
        let mut publish_until = |output: &mut Output, end| {
            while published < end {
                let pwm = output.sample();
                if published >= first_retained {
                    let slot =
                        (first_slot + (published - first_retained) as usize) % SAMPLE_CAPACITY;
                    for (dst, add) in self.samples[slot].iter_mut().zip(pwm) {
                        *dst = dst.saturating_add(add);
                    }
                }
                published += 1;
            }
        };
        output.change_level(trace.initial.level(), phase, self.master_hz);
        for (offset, signal) in trace.edges {
            let units = units_at(offset);
            publish_until(output, (units / master) as u64);
            output.change_level(signal.level(), (units % master) as u64, self.master_hz);
        }
        publish_until(output, total);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::x32::PwmSignal;

    #[cfg_attr(not(target_arch = "wasm32"), test)]
    #[cfg_attr(target_arch = "wasm32", wasm_bindgen_test::wasm_bindgen_test)]
    fn x32_pwm_edges_cross_sample_boundaries_and_keep_ring_alignment() {
        let mut audio = Audio::default();
        audio.enable_pwm_output();
        let tick = audio.master_hz.div_ceil(u64::from(audio.sample_rate));
        audio.advance_to(tick * (SAMPLE_CAPACITY as u64 + 40));
        let start = audio.now;
        let mut split = audio.clone();
        let rise = PwmSignal::test_duty(100, [Some(89), None]);
        let fall = PwmSignal::test_duty(100, [Some(17), Some(82)]);
        let before = tick / 2;
        let middle = tick;
        let after = tick + tick / 2;
        let elapsed = tick * 50;
        let phase = audio.pwm_sample_phase(start).unwrap();
        audio.advance_to(start + elapsed);
        audio.publish_pwm(
            PwmTrace {
                initial: PwmSignal::default(),
                edges: vec![(before, rise), (after, fall)],
            },
            phase,
            elapsed,
        );
        split.advance_to(start + middle);
        split.publish_pwm(
            PwmTrace {
                initial: PwmSignal::default(),
                edges: vec![(before, rise)],
            },
            phase,
            middle,
        );
        let phase = split.pwm_sample_phase(start + middle).unwrap();
        split.advance_to(start + elapsed);
        split.publish_pwm(
            PwmTrace {
                initial: rise,
                edges: vec![(after - middle, fall)],
            },
            phase,
            elapsed - middle,
        );
        assert_eq!(split, audio);
        let mut output = Vec::new();
        audio.drain_into(&mut output);
        assert!(
            output[..(SAMPLE_CAPACITY - 51) * 2]
                .iter()
                .all(|sample| *sample == 0.0)
        );
        assert!(output[output.len() - 2] < 0.0 && output[output.len() - 1] > 0.0);
    }
}
