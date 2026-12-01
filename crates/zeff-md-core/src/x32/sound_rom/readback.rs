use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[allow(
    clippy::large_enum_variant,
    reason = "Interval snapshots remain Copy without per-advance allocation."
)]
pub(crate) enum Readback {
    #[default]
    None,
    Source {
        boot: [u8; 256],
        command: Option<u16>,
    },
    Boot {
        address: u8,
        value: u8,
    },
    Command(u16),
}

impl Readback {
    fn boot_address(address: u32) -> bool {
        address <= 0xff && !(0x70..=0x73).contains(&address)
    }
    pub(super) fn read(self, stage: u8, address: u32) -> Option<Result<u8, BusError>> {
        if !SoundRomMap::readback_address(address) {
            return None;
        }
        let value = if stage == 0 {
            None
        } else if Self::boot_address(address) {
            match self {
                Self::Source { boot, .. } => Some(boot[address as usize]),
                Self::Boot {
                    address: saved,
                    value,
                } if u32::from(saved) == address => Some(value),
                _ => None,
            }
        } else if matches!(address, 0xa15102 | 0xa15103) {
            let command = match self {
                Self::Source { command, .. } => command,
                Self::Command(value) => Some(value),
                _ => None,
            };
            command.map(|value| {
                if address & 1 == 0 {
                    (value >> 8) as u8
                } else {
                    value as u8
                }
            })
        } else {
            None
        };
        Some(value.ok_or(BusError::UnmodeledAddress(address)))
    }
}

impl SoundRomMap {
    pub(crate) fn readback_address(address: u32) -> bool {
        address <= 0xff || matches!(address, 0xa15102 | 0xa15103)
    }
    pub(crate) fn capture(mut self, address: u32) -> Self {
        self.readback = match self.readback {
            Readback::Source { boot, .. } if Readback::boot_address(address) => Readback::Boot {
                address: address as u8,
                value: boot[address as usize],
            },
            Readback::Source {
                command: Some(value),
                ..
            } if matches!(address, 0xa15102 | 0xa15103) => Readback::Command(value),
            Readback::Boot { address: saved, .. } if u32::from(saved) == address => self.readback,
            Readback::Command(_) if matches!(address, 0xa15102 | 0xa15103) => self.readback,
            _ => Readback::None,
        };
        self
    }
    pub(crate) fn validate_readback(self, current: Self, address: u32) -> anyhow::Result<()> {
        let valid = match (self.readback, current.readback) {
            (Readback::None, _) => !Self::readback_address(address),
            (
                Readback::Boot {
                    address: saved,
                    value,
                },
                Readback::Source { boot, .. },
            ) => {
                Readback::boot_address(address)
                    && u32::from(saved) == address
                    && boot[address as usize] == value
            }
            (
                Readback::Command(value),
                Readback::Source {
                    command: Some(now), ..
                },
            ) => matches!(address, 0xa15102 | 0xa15103) && value & !3 == now & !3,
            _ => false,
        };
        anyhow::ensure!(valid, "SOUND readback source differs");
        Ok(())
    }
    pub(crate) fn write_readback(self, writer: &mut StateWriter) {
        match self.readback {
            Readback::Boot { address, value } => {
                writer.write_bytes(b"X32SRB01");
                writer.write_u8(1);
                writer.write_u8(address);
                writer.write_u8(value);
            }
            Readback::Command(value) => {
                writer.write_bytes(b"X32SRB01");
                writer.write_u8(2);
                writer.write_u16(value);
            }
            _ => {}
        }
    }
    pub(crate) fn read_readback(&mut self, reader: &mut StateReader<'_>) -> anyhow::Result<()> {
        let mut tag = [0; 8];
        reader.read_exact(&mut tag)?;
        anyhow::ensure!(&tag == b"X32SRB01", "SOUND readback witness missing");
        self.readback = match reader.read_u8()? {
            1 => Readback::Boot {
                address: reader.read_u8()?,
                value: reader.read_u8()?,
            },
            2 => Readback::Command(reader.read_u16()?),
            _ => anyhow::bail!("SOUND readback kind"),
        };
        Ok(())
    }
    #[cfg(test)]
    pub(crate) fn with_readback(mut self, boot: [u8; 256], command: Option<u16>) -> Self {
        self.readback = Readback::Source { boot, command };
        self
    }
}

#[cfg(test)]
impl InstructionModel {
    pub(crate) fn sound_readback_source_contract() {
        use zeff_sh2::bus::{AccessKind, Request};
        let mut model = Self::new(
            vec![0; 16],
            vec![0; 16],
            vec![0; SDRAM_BYTES],
            [0; COMM_BYTES],
        )
        .unwrap();
        let mut bytes = vec![0; 256];
        bytes[..8].copy_from_slice(&[0, 0xff, 0xff, 0xfc, 0, 0, 0, 8]);
        let cart = Cartridge::new(bytes).unwrap();
        let mut vector = vec![0x69; 256];
        vector[5] = 0x3c;
        model.control = Some(Box::new(control::Control::new(vector, 0).unwrap()));
        model.mapped_sound_rom = true;
        model.control.as_mut().unwrap().stage = 3;
        model.interrupts = Some(Box::new(
            interrupt::Controller::new(interrupt::Config {
                policy: interrupt::Policy::FunctionalLocalEnabledOccurrenceResetEpoch,
                unused_sh2_mask: 0,
                unused_main_command: 0xa550,
            })
            .unwrap(),
        ));
        let command = Request {
            address: 0xa15102,
            width: Width::Word,
            kind: AccessKind::Data,
            write: Some(0xa553),
        };
        model
            .interrupts
            .as_mut()
            .unwrap()
            .access_command(command)
            .unwrap();
        let before = model.clone();
        let captured = model.sound_rom_map(&cart).unwrap();
        assert_eq!(model, before);
        assert_eq!(captured.read(&cart, 5), Ok(0x3c));
        assert_eq!(captured.read(&cart, 0xa15102), Ok(0xa5));
        assert_eq!(captured.read(&cart, 0xa15103), Ok(0x53));
        model
            .interrupts
            .as_mut()
            .unwrap()
            .access_clear(
                0,
                Request {
                    address: 0x2000401a,
                    width: Width::Word,
                    kind: AccessKind::Data,
                    write: Some(0),
                },
            )
            .unwrap();
        let now = model.sound_rom_map(&cart).unwrap();
        assert_eq!(now.read(&cart, 0xa15103), Ok(0x52));
        assert_eq!(captured.read(&cart, 0xa15103), Ok(0x53));
        captured
            .capture(0xa15103)
            .validate_readback(now, 0xa15103)
            .unwrap();
        model.interrupts = None;
        let absent = model.sound_rom_map(&cart).unwrap();
        assert!(absent.read(&cart, 0xa15103).is_err());
        assert!(
            captured
                .capture(0xa15103)
                .validate_readback(absent, 0xa15103)
                .is_err()
        );
        let held = SoundRomMap {
            rv: true,
            ..captured
        };
        assert_eq!(held.read(&cart, 5), Ok(0x3c));
        assert_eq!(held.read(&cart, 0xa15103), Ok(0x53));
        assert_eq!(captured.read(&cart, 0x880005), Ok(0));
        assert_eq!(
            held.read(&cart, 0x880005),
            Err(BusError::CartridgeSaveUnavailable(0x880005))
        );
        assert!(SoundRomMap { stage: 0, ..held }.validate(&cart).is_err());
    }
}
