use crate::constants::{VIDEO_CHANNEL_MASK, VIDEO_CHANNEL_MAX, VIDEO_CHANNEL_SHIFTS};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::x32) enum PixelError {
    BankLength(usize),
    PaletteLength(usize),
    Row(u16),
    Mode(u8),
    Shift(u8),
    Overflow(usize),
}

pub(in crate::x32) fn decode(
    bank: &[u16],
    palette: &[u16],
    row: u16,
    mode: u8,
    shift: bool,
) -> Result<[u16; 320], PixelError> {
    if bank.len() != 0x10000 {
        return Err(PixelError::BankLength(bank.len()));
    }
    if palette.len() != 256 {
        return Err(PixelError::PaletteLength(palette.len()));
    }
    if row >= 256 {
        return Err(PixelError::Row(row));
    }
    if mode > 3 {
        return Err(PixelError::Mode(mode));
    }
    if shift && mode >= 2 {
        return Err(PixelError::Shift(mode));
    }
    let mut pixels = [0; 320];
    let start = usize::from(bank[usize::from(row)]);
    match mode {
        0 => {}
        1 => {
            let skip = usize::from(shift);
            let words = (pixels.len() + skip).div_ceil(2);
            let source = bank
                .get(start..start + words)
                .ok_or(PixelError::Overflow(start + words - 1))?;
            for (x, pixel) in pixels.iter_mut().enumerate() {
                let position = x + skip;
                let word = source[position / 2];
                let index = if position.is_multiple_of(2) {
                    word >> 8
                } else {
                    word & 255
                };
                *pixel = palette[usize::from(index)];
            }
        }
        2 => {
            let source = bank
                .get(start..start + pixels.len())
                .ok_or(PixelError::Overflow(start + pixels.len() - 1))?;
            pixels.copy_from_slice(source);
        }
        3 => {
            let mut address = start;
            let mut x = 0;
            while x < pixels.len() {
                let word = *bank.get(address).ok_or(PixelError::Overflow(address))?;
                let end = (x + usize::from(word >> 8) + 1).min(pixels.len());
                pixels[x..end].fill(palette[usize::from(word & 255)]);
                x = end;
                address += 1;
            }
        }
        _ => unreachable!(),
    }
    Ok(pixels)
}

pub(in crate::x32) fn rgba(
    md: u16,
    md_opaque: bool,
    x32: u16,
    mode: u8,
    priority: bool,
) -> [u8; 4] {
    if mode != 0 && (!md_opaque || (priority ^ (x32 & 0x8000 != 0))) {
        let expand = |value: u16| {
            let value = (value & 31) as u8;
            (value << 3) | (value >> 2)
        };
        [expand(x32), expand(x32 >> 5), expand(x32 >> 10), 255]
    } else {
        let mut pixel = [255; 4];
        for (channel, shift) in VIDEO_CHANNEL_SHIFTS.into_iter().enumerate() {
            pixel[channel] = (((md >> shift) & VIDEO_CHANNEL_MASK) * u16::from(u8::MAX)
                / VIDEO_CHANNEL_MAX) as u8;
        }
        pixel
    }
}

#[cfg(test)]
#[path = "pixels_tests.rs"]
mod tests;
#[cfg(test)]
pub(in crate::x32) use tests::contract;
