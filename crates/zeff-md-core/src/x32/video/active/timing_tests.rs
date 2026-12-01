use super::timing::{self, Events, HB_END, LATCH, LINE, VEDGE};
use sha2::{Digest, Sha256};

fn boundaries(pal: bool, height: u16) {
    let period = LINE * u64::from(timing::lines(pal));
    assert!(timing::sample(VEDGE - 1, pal, height).vblank);
    assert!(!timing::sample(VEDGE, pal, height).vblank);
    for phase in [0, 23, 24, 93, 94, HB_END - 1, HB_END, LINE - 1] {
        let actual = timing::sample(LINE + phase, pal, height);
        assert_eq!(actual.field, 0);
        assert_eq!(actual.line, 1);
        assert_eq!(u64::from(actual.phase), phase);
        assert!(!actual.vblank);
        assert_eq!(actual.hblank, phase < HB_END);
        assert_eq!(actual.pen_blank, (24..HB_END).contains(&phase));
        assert_eq!(actual.refresh, phase < 94);
    }
    let vertical = u64::from(height) * LINE + VEDGE;
    assert!(!timing::sample(vertical - 1, pal, height).vblank);
    assert!(timing::sample(vertical, pal, height).vblank);
    assert!(timing::sample(period - 1, pal, height).vblank);
    assert!(timing::sample(period, pal, height).vblank);
    assert!(!timing::sample(period + VEDGE, pal, height).vblank);
    assert_eq!(
        timing::events(0, period, pal, height),
        Some(Events {
            horizontal: u64::from(height),
            vertical: 1
        })
    );
    assert_eq!(
        timing::events(0, LINE - 1, pal, height),
        Some(Events::default())
    );
    assert_eq!(
        timing::events(LINE - 1, LINE, pal, height),
        Some(Events {
            horizontal: 1,
            vertical: 0
        })
    );
    assert_eq!(
        timing::events(vertical - 1, vertical, pal, height),
        Some(Events {
            horizontal: 0,
            vertical: 1
        })
    );
    assert_eq!(
        timing::events(vertical, vertical, pal, height),
        Some(Events::default())
    );
}

fn intervals(pal: bool, height: u16, digest: &mut Sha256) {
    let period = LINE * u64::from(timing::lines(pal));
    let mut horizontal = Vec::new();
    let mut vertical = Vec::new();
    for field in 0..4 {
        let origin = field * period;
        for row in 1..=height {
            horizontal.push(origin + u64::from(row) * LINE);
        }
        vertical.push(origin + u64::from(height) * LINE + VEDGE);
    }
    let points = [
        0,
        23,
        LINE - 1,
        LINE,
        LINE + 1,
        u64::from(height) * LINE,
        vertical[0] - 1,
        vertical[0],
        vertical[0] + 1,
        period - 1,
        period,
        period + LINE,
        2 * period + VEDGE,
        3 * period,
    ];
    for from in points {
        for to in points.into_iter().filter(|to| *to >= from) {
            let actual = timing::events(from, to, pal, height).unwrap();
            let count = |edges: &[u64]| {
                edges
                    .iter()
                    .filter(|edge| from < **edge && **edge <= to)
                    .count() as u64
            };
            assert_eq!(actual.horizontal, count(&horizontal));
            assert_eq!(actual.vertical, count(&vertical));
            digest.update(actual.horizontal.to_le_bytes());
            digest.update(actual.vertical.to_le_bytes());
        }
    }
    let split = u64::MAX / 2;
    let all = timing::events(0, u64::MAX, pal, height).unwrap();
    let first = timing::events(0, split, pal, height).unwrap();
    let last = timing::events(split, u64::MAX, pal, height).unwrap();
    assert_eq!(all.horizontal, first.horizontal + last.horizontal);
    assert_eq!(all.vertical, first.vertical + last.vertical);
    let phase = timing::sample(u64::MAX, pal, height);
    assert_eq!(phase.field, u64::MAX / period);
    assert_eq!(u64::from(phase.line), u64::MAX % period / LINE);
    assert_eq!(u64::from(phase.phase), u64::MAX % LINE);
}

fn latches(pal: bool) {
    let period = LINE * u64::from(timing::lines(pal));
    assert_eq!(timing::latest_latch(LATCH - 1, 0, pal), None);
    assert_eq!(timing::latest_latch(LATCH, 0, pal), Some((0, LATCH)));
    assert_eq!(timing::latest_latch(period, 0, pal), Some((0, LATCH)));
    assert_eq!(
        timing::latest_latch(period + LATCH, 0, pal),
        Some((1, period + LATCH))
    );
    for row in [0, 1, 223, timing::lines(pal) - 1] {
        let offset = u64::from(row) * LINE + LATCH;
        assert_eq!(timing::latest_latch(offset - 1, row, pal), None);
        assert_eq!(timing::latest_latch(offset, row, pal), Some((0, offset)));
        assert_eq!(
            timing::latest_latch(period + offset - 1, row, pal),
            Some((0, offset))
        );
        let (field, at) = timing::latest_latch(u64::MAX, row, pal).unwrap();
        assert_eq!(at % period, offset);
        assert_eq!(field, at / period);
        assert!(u64::MAX - at < period);
    }
    assert_eq!(
        timing::latest_latch(u64::MAX, timing::lines(pal), pal),
        None
    );
}

pub(super) fn contract(digest: &mut Sha256) {
    assert_eq!(timing::height(0), 224);
    assert_eq!(timing::height(0x40), 240);
    assert_eq!(timing::events(2, 1, false, 224), None);
    assert_eq!(timing::events(0, 1, false, 240), None);
    assert_eq!(timing::events(0, 1, true, 225), None);
    for (pal, height) in [(false, 224), (true, 224), (true, 240)] {
        boundaries(pal, height);
        intervals(pal, height, digest);
        latches(pal);
    }
}
