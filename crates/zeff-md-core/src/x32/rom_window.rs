pub(super) fn main_rom_window(stage: u8, bank: u8, address: u32) -> Option<(usize, usize)> {
    if stage == 0 || bank >= 4 {
        return None;
    }
    match address {
        0x880000..=0x8fffff => {
            let offset = (address - 0x880000) as usize;
            Some((offset, 0x80000 - offset))
        }
        0x900000..=0x9fffff => {
            let offset = (address - 0x900000) as usize;
            Some((usize::from(bank) * 0x100000 + offset, 0x100000 - offset))
        }
        _ => None,
    }
}
pub(super) fn rv_overlaps_system(address: u32, width: super::Width) -> bool {
    [0x1070, 0x2070, 0x3070]
        .iter()
        .any(|start| address < start + 4 && address + width.bytes() > *start)
}

pub(crate) fn rv_rom_bytes(rom: &[u8], address: u32, width: super::Width) -> Option<&[u8]> {
    if !(0x100..0x400000).contains(&address)
        || address + width.bytes() > 0x400000
        || rv_overlaps_system(address, width)
    {
        return None;
    }
    rom.get(address as usize..(address + width.bytes()) as usize)
}
