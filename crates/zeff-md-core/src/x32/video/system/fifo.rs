use zeff_emu_common::save_state::{StateReader, StateWriter};

const BANKS: u8 = 2;
const WORDS: u8 = 4;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Fifo {
    banks: [[u16; WORDS as usize]; BANKS as usize],
    read_bank: u8,
    ready_banks: u8,
    read_words: u8,
    write_words: u8,
}

impl Fifo {
    pub(super) const STATE_BYTES: usize = 4 + 2 * BANKS as usize * WORDS as usize;

    fn write_bank(&self) -> u8 {
        (self.read_bank + self.ready_banks) % BANKS
    }

    pub(super) fn ready(&self) -> bool {
        self.ready_banks != 0
    }

    pub(super) fn full(&self) -> bool {
        self.ready_banks == BANKS
    }

    pub(super) fn written(&self) -> u16 {
        u16::from(self.write_words)
    }

    pub(super) fn retained_writes(&self) -> u16 {
        u16::from(self.ready_banks * WORDS + self.write_words)
    }

    pub(super) fn push(&mut self, value: u16) -> bool {
        if self.full() {
            return false;
        }
        self.banks[self.write_bank() as usize][self.write_words as usize] = value;
        self.write_words += 1;
        if self.write_words == WORDS {
            self.write_words = 0;
            self.ready_banks += 1;
        }
        true
    }

    pub(super) fn pop(&mut self) -> Option<u16> {
        if !self.ready() {
            return None;
        }
        let value =
            std::mem::take(&mut self.banks[self.read_bank as usize][self.read_words as usize]);
        self.read_words += 1;
        if self.read_words == WORDS {
            self.read_words = 0;
            self.ready_banks -= 1;
            self.read_bank = (self.read_bank + 1) % BANKS;
            if !self.ready() && self.write_words == 0 {
                self.read_bank = 0;
            }
        }
        Some(value)
    }

    fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.read_bank < BANKS
                && self.ready_banks <= BANKS
                && self.read_words < WORDS
                && self.write_words < WORDS
                && (!self.full() || self.write_words == 0)
                && (self.ready() || self.read_words == 0)
                && (self.ready() || self.write_words != 0 || self.read_bank == 0),
            "DREQ FIFO positions"
        );
        for offset in 0..BANKS {
            let bank = (self.read_bank + offset) % BANKS;
            for index in 0..WORDS {
                let ready = offset < self.ready_banks && (offset != 0 || index >= self.read_words);
                let writing = offset == self.ready_banks && index < self.write_words;
                anyhow::ensure!(
                    ready || writing || self.banks[bank as usize][index as usize] == 0,
                    "DREQ FIFO inactive data"
                );
            }
        }
        Ok(())
    }

    pub(super) fn write_state(&self, writer: &mut StateWriter) {
        writer.write_u8(self.read_bank);
        writer.write_u8(self.ready_banks);
        writer.write_u8(self.read_words);
        writer.write_u8(self.write_words);
        for bank in self.banks {
            for word in bank {
                writer.write_u16(word);
            }
        }
    }

    pub(super) fn read_state(reader: &mut StateReader<'_>) -> anyhow::Result<Self> {
        let mut fifo = Self {
            read_bank: reader.read_u8()?,
            ready_banks: reader.read_u8()?,
            read_words: reader.read_u8()?,
            write_words: reader.read_u8()?,
            ..Self::default()
        };
        for bank in &mut fifo.banks {
            for word in bank {
                *word = reader.read_u16()?;
            }
        }
        fifo.validate()?;
        Ok(fifo)
    }
}
