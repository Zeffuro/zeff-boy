pub(super) const LINE: u64 = 3420;
pub(super) const LATCH: u64 = 668;
pub(super) const VEDGE: u64 = 224;
pub(super) const HB_END: u64 = 860;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Phase {
    pub field: u64,
    pub line: u16,
    pub phase: u16,
    pub vblank: bool,
    pub hblank: bool,
    pub pen_blank: bool,
    pub refresh: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Events {
    pub horizontal: u64,
    pub vertical: u64,
}

pub(super) fn lines(pal: bool) -> u16 {
    if pal { 313 } else { 262 }
}

pub(super) fn height(bitmap: u16) -> u16 {
    if bitmap & 0x40 != 0 { 240 } else { 224 }
}

// The caller validates geometry; the epoch and refresh cadence are functional policy.
pub(super) fn sample(now: u64, pal: bool, height: u16) -> Phase {
    let period = LINE * u64::from(lines(pal));
    let within = now % period;
    let line = (within / LINE) as u16;
    let phase = (within % LINE) as u16;
    let vblank = line > height
        || line == height && u64::from(phase) >= VEDGE
        || line == 0 && u64::from(phase) < VEDGE;
    Phase {
        field: now / period,
        line,
        phase,
        vblank,
        hblank: u64::from(phase) < HB_END,
        pen_blank: vblank || (24..HB_END).contains(&u64::from(phase)),
        refresh: phase < 94,
    }
}

fn totals(now: u64, pal: bool, height: u16) -> Events {
    let period = LINE * u64::from(lines(pal));
    let field = now / period;
    let within = now % period;
    Events {
        horizontal: field * u64::from(height) + (within / LINE).min(u64::from(height)),
        vertical: field + u64::from(within >= u64::from(height) * LINE + VEDGE),
    }
}

// Counts boundaries in (from, to]; HEN=0 uses VBLANK at the HBLANK rising edge.
pub(super) fn events(from: u64, to: u64, pal: bool, height: u16) -> Option<Events> {
    if from > to || !(height == 224 || pal && height == 240) {
        return None;
    }
    let before = totals(from, pal, height);
    let after = totals(to, pal, height);
    Some(Events {
        horizontal: after.horizontal - before.horizontal,
        vertical: after.vertical - before.vertical,
    })
}

pub(super) fn latest_latch(now: u64, row: u16, pal: bool) -> Option<(u64, u64)> {
    if row >= lines(pal) {
        return None;
    }
    let period = LINE * u64::from(lines(pal));
    let base = now - now % period;
    let offset = u64::from(row) * LINE + LATCH;
    if let Some(at) = base.checked_add(offset).filter(|at| *at <= now) {
        return Some((now / period, at));
    }
    Some((
        (now / period).checked_sub(1)?,
        base.checked_sub(period)? + offset,
    ))
}
