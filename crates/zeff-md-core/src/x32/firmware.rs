use anyhow::{Result, ensure};

pub struct Firmware {
    pub(crate) vector: Vec<u8>,
    pub(crate) master: Vec<u8>,
    pub(crate) slave: Vec<u8>,
}

impl Firmware {
    pub fn new(vector: Vec<u8>, master: Vec<u8>, slave: Vec<u8>) -> Result<Self> {
        ensure!(
            vector.len() == 256,
            "32X 68000 vector ROM must be 256 bytes"
        );
        ensure!(
            master.len() == 2048,
            "32X master boot ROM must be 2048 bytes"
        );
        ensure!(slave.len() == 1024, "32X slave boot ROM must be 1024 bytes");
        Ok(Self {
            vector,
            master,
            slave,
        })
    }
}

pub fn is_cartridge(bytes: &[u8]) -> bool {
    bytes.get(0x100..0x110).is_some_and(|console| {
        console.starts_with(b"SEGA 32X")
            || (console.starts_with(b"SEGA GENESIS") || console.starts_with(b"SEGA MEGA DRIVE"))
                && bytes.get(0x3c0..0x3c4) == Some(b"MARS")
    })
}
