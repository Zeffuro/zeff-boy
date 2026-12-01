use super::*;

impl Local {
    fn advance(&mut self, clocks: u64) -> bool {
        if !self.running {
            return false;
        }
        let elapsed = clocks + u64::from(self.phase);
        self.phase = (elapsed % 4) as u8;
        let increments = elapsed / 4;
        let distance = if self.compare > self.counter {
            u64::from(self.compare - self.counter)
        } else {
            256 - u64::from(self.counter) + u64::from(self.compare)
        };
        if increments < distance {
            self.counter = self.counter.wrapping_add(increments as u8);
            return false;
        }
        let period = if self.compare == 0 {
            256
        } else {
            u64::from(self.compare)
        };
        self.counter = ((increments - distance) % period) as u8;
        self.cmf = true;
        true
    }
}

impl Controller {
    pub(in crate::x32) fn advance(&mut self, clocks: u64) -> anyhow::Result<()> {
        let end = self
            .clocks
            .checked_add(clocks)
            .ok_or_else(|| anyhow::anyhow!("initialization clock overflow"))?;
        for (index, local) in self.local.iter_mut().enumerate() {
            let matched = local.advance(clocks);
            if matched && index == 0 && local.configured & 8 != 0 {
                self.refresh = true;
            }
        }
        for division in &mut self.division {
            division.advance(clocks);
        }
        for watchdog in &mut self.watchdog {
            watchdog.advance(self.clocks, end);
        }
        self.advance_sci(clocks);
        self.clocks = end;
        Ok(())
    }
}
