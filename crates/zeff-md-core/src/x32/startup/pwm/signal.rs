use super::Pwm;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Signal {
    period: u16,
    widths: [Option<u16>; 2],
}

impl Signal {
    #[cfg(test)]
    pub(crate) fn test_duty(period: u16, widths: [Option<u16>; 2]) -> Self {
        Self { period, widths }
    }

    pub(crate) fn level(self) -> [i32; 2] {
        self.widths.map(|width| {
            width.map_or(0, |width| {
                let period = i32::from(self.period);
                let width = i32::from(width.min(self.period));
                (2 * width - period) * 16384 / period
            })
        })
    }
}

impl Pwm {
    pub(super) fn routed_widths(&self) -> [Option<u16>; 2] {
        let mut widths = [None; 2];
        for (channel, mode) in [self.control & 3, (self.control >> 2) & 3]
            .into_iter()
            .enumerate()
        {
            match mode {
                1 => widths[channel] = Some(self.effective[channel]),
                2 => widths[1 - channel] = Some(self.effective[channel]),
                _ => {}
            }
        }
        widths
    }

    pub(in crate::x32) fn signal(&self) -> Signal {
        if self.control & 15 == 0 {
            return Signal::default();
        }
        Signal {
            period: self.period(),
            widths: self.routed_widths(),
        }
    }
}

#[derive(Default)]
pub(crate) struct Trace {
    pub(crate) initial: Signal,
    pub(crate) edges: Vec<(u64, Signal)>,
}

impl Trace {
    pub(in crate::x32) fn reset(&mut self, signal: Signal) {
        self.initial = signal;
        self.edges.clear();
    }

    pub(in crate::x32) fn tick(&mut self, signal: Signal, tick: u64, fraction: u8) {
        let previous = self.edges.last().map_or(self.initial, |edge| edge.1);
        if signal != previous {
            let offset = (7 * tick - u64::from(fraction)).div_ceil(3);
            self.edges.push((offset, signal));
        }
    }

    pub(in crate::x32) fn release(&mut self, signal: Signal, elapsed: u64) {
        if signal != Signal::default() {
            self.edges.push((elapsed, signal));
        }
    }
}
