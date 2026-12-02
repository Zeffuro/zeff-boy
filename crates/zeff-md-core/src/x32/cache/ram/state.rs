use super::*;
use zeff_emu_common::save_state::{StateReader, StateWriter};

impl Cache {
    pub(in crate::x32::cache) fn validate_ram(&self) -> anyhow::Result<()> {
        let Some(ram) = &self.ram else {
            return Ok(());
        };
        anyhow::ensure!(
            self.known && ram.known.iter().any(|byte| *byte != 0),
            "unowned cache RAM"
        );
        for (offset, value) in ram.data.iter().enumerate() {
            anyhow::ensure!(ram.known(offset) || *value == 0, "unknown cache RAM byte");
        }
        for (set, entry) in self.sets.iter().enumerate() {
            for (way, line) in entry.lines.iter().take(2).enumerate() {
                if let Some(line) = line {
                    let start = way * 1024 + set * 16;
                    anyhow::ensure!(
                        (start..start + 16).all(|offset| ram.known(offset))
                            && ram.data[start..start + 16] == line.data,
                        "cache RAM and valid line differ"
                    );
                }
            }
        }
        Ok(())
    }
}

pub(in crate::x32) fn write_ram_state(caches: &[Cache; 2], w: &mut StateWriter) {
    let mask = caches.iter().enumerate().fold(0_u8, |mask, (i, cache)| {
        mask | (u8::from(cache.ram.is_some()) << i)
    });
    if mask == 0 {
        return;
    }
    w.write_bytes(b"X32RAM01");
    w.write_u8(mask);
    for ram in caches.iter().filter_map(|cache| cache.ram.as_ref()) {
        w.write_bytes(&ram.data);
        w.write_bytes(&ram.known);
    }
}

pub(in crate::x32) fn read_ram_state(
    caches: &mut [Cache; 2],
    r: &mut StateReader<'_>,
) -> anyhow::Result<()> {
    let mut tag = [0; 8];
    r.read_exact(&mut tag)?;
    anyhow::ensure!(&tag == b"X32RAM01", "cache RAM tag");
    let mask = r.read_u8()?;
    anyhow::ensure!((1..=3).contains(&mask), "cache RAM owner mask");
    for (index, cache) in caches.iter_mut().enumerate() {
        anyhow::ensure!(cache.ram.is_none(), "duplicate cache RAM owner");
        if mask & (1 << index) != 0 {
            let mut ram = Ram::default();
            r.read_exact(&mut ram.data)?;
            r.read_exact(&mut ram.known)?;
            cache.ram = Some(Arc::new(ram));
            cache.validate_ram()?;
        }
    }
    Ok(())
}
