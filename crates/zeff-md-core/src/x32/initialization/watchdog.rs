use super::{AccessKind, BusError, Controller, Request, Width};
use zeff_emu_common::save_state::{StateReader, StateWriter};

const WTCSR: u32 = 0xfffffe80;
const WTCNT: u32 = WTCSR + 1;
const COUNTERS_STATE: &[u8; 8] = b"X32WDT01";
pub(in crate::x32) const WDT_STATE: &[u8; 8] = b"X32WDT02";
pub(in crate::x32) const WDT_STATE_BYTES: usize = WDT_STATE.len() + 4;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Watchdog {
    count: u8,
    running: bool,
    overflow: bool,
    observed: bool,
    fresh_overflow: bool,
    accepted: bool,
    irq_pipe: u8,
}

impl Watchdog {
    pub(super) fn advance(&mut self, start: u64, end: u64) {
        if start == end || !self.running && !self.overflow && self.irq_pipe == 0 {
            return;
        }
        let increments = if self.running { end / 2 - start / 2 } else { 0 };
        let to_wrap = 256 - u64::from(self.count);
        let wrap = (!self.overflow && increments >= to_wrap).then(|| (start / 2 + to_wrap) * 2);
        let asserted_at = |clock| self.overflow || wrap.is_some_and(|edge| edge <= clock);
        // The on-chip interrupt path takes two clocks to reflect OVF.
        self.irq_pipe = if end - start == 1 {
            (self.irq_pipe & 1) << 1 | u8::from(self.overflow)
        } else {
            u8::from(asserted_at(end - 2)) << 1 | u8::from(asserted_at(end - 1))
        };
        self.fresh_overflow = wrap == Some(end);
        self.overflow |= wrap.is_some();
        self.count = self.count.wrapping_add(increments as u8);
    }

    fn flags(self) -> u8 {
        u8::from(self.running)
            | u8::from(self.overflow) << 1
            | u8::from(self.observed) << 2
            | u8::from(self.fresh_overflow) << 3
            | u8::from(self.accepted) << 4
            | self.irq_pipe << 5
    }
}

pub(super) fn owns(address: u32) -> bool {
    matches!(address, WTCSR | WTCNT)
}

impl Controller {
    pub(in crate::x32) fn watchdog_irq(&self, processor: usize) -> Option<zeff_sh2::Interrupt> {
        if self.watchdog[processor].irq_pipe & 2 != 0 {
            self.intc[processor].watchdog_irq()
        } else {
            None
        }
    }

    pub(in crate::x32) fn watchdog_accepted(&self, processor: usize) -> bool {
        self.watchdog[processor].accepted
    }

    pub(in crate::x32) fn accepted_watchdog_irq(
        &self,
        processor: usize,
    ) -> Option<zeff_sh2::Interrupt> {
        self.intc[processor]
            .watchdog_irq()
            .filter(|_| self.watchdog_accepted(processor))
    }

    pub(in crate::x32) fn set_watchdog_accepted(&mut self, processor: usize, accepted: bool) {
        self.watchdog[processor].accepted = accepted;
    }

    pub(super) fn watchdog(&mut self, processor: usize, request: Request) -> Result<u32, BusError> {
        let timer = &mut self.watchdog[processor];
        match (request.kind, request.address, request.width, request.write) {
            (AccessKind::Data, WTCSR, Width::Byte, None) => {
                timer.fresh_overflow = false;
                timer.observed |= timer.overflow;
                Ok(0x18 | u32::from(timer.running) << 5 | u32::from(timer.overflow) << 7)
            }
            (AccessKind::Data, WTCNT, Width::Byte, None) => Ok(u32::from(timer.count)),
            (AccessKind::Data, WTCSR, Width::Word, Some(value @ 0x5a00..=0x5aff)) => {
                // A WTCNT write takes priority over the increment at this edge.
                if timer.fresh_overflow {
                    timer.overflow = false;
                    timer.fresh_overflow = false;
                }
                timer.count = value as u8;
                Ok(0)
            }
            (AccessKind::Data, WTCSR, Width::Word, Some(value)) if value & !0xa0 == 0xa518 => {
                timer.running = value & 0x20 != 0;
                if !timer.running {
                    timer.count = 0;
                }
                if !timer.running || value & 0x80 == 0 && timer.observed {
                    timer.overflow = false;
                    timer.observed = false;
                }
                timer.fresh_overflow = false;
                Ok(0)
            }
            _ => Err(BusError::UnmodeledAddress(request.address)),
        }
    }

    pub(in crate::x32) fn write_watchdog_state(&self, writer: &mut StateWriter) {
        if self.watchdog.iter().any(|timer| timer.flags() != 0) {
            writer.write_bytes(WDT_STATE);
            for timer in self.watchdog {
                writer.write_u8(timer.count);
                writer.write_u8(timer.flags());
            }
        } else if self.watchdog.iter().any(|timer| timer.count != 0) {
            writer.write_bytes(COUNTERS_STATE);
            writer.write_bytes(&self.watchdog.map(|timer| timer.count));
        }
    }

    pub(in crate::x32) fn has_watchdog_state(tag: Option<&[u8]>) -> bool {
        tag == Some(WDT_STATE) || tag == Some(COUNTERS_STATE)
    }

    pub(in crate::x32) fn read_watchdog_state(
        &mut self,
        reader: &mut StateReader<'_>,
    ) -> anyhow::Result<()> {
        let mut tag = [0; WDT_STATE.len()];
        reader.read_exact(&mut tag)?;
        let mut timers = [Watchdog::default(); 2];
        if &tag == COUNTERS_STATE {
            for timer in &mut timers {
                timer.count = reader.read_u8()?;
            }
            anyhow::ensure!(
                timers != [Watchdog::default(); 2],
                "empty watchdog counters"
            );
        } else {
            anyhow::ensure!(&tag == WDT_STATE, "invalid watchdog tag");
            for timer in &mut timers {
                let count = reader.read_u8()?;
                let flags = reader.read_u8()?;
                anyhow::ensure!(flags & !127 == 0, "invalid watchdog flags");
                *timer = Watchdog {
                    count,
                    running: flags & 1 != 0,
                    overflow: flags & 2 != 0,
                    observed: flags & 4 != 0,
                    fresh_overflow: flags & 8 != 0,
                    accepted: flags & 16 != 0,
                    irq_pipe: flags >> 5,
                };
                let minimum_clock = if timer.accepted || timer.irq_pipe & 2 != 0 {
                    4
                } else if timer.irq_pipe != 0 {
                    3
                } else if timer.overflow {
                    2
                } else {
                    0
                };
                anyhow::ensure!(
                    self.clocks >= minimum_clock
                        && (!timer.observed || timer.overflow)
                        && (!timer.fresh_overflow
                            || timer.running
                                && timer.overflow
                                && !timer.observed
                                && count == 0
                                && self.clocks.is_multiple_of(2)),
                    "invalid watchdog overflow state"
                );
            }
            anyhow::ensure!(
                timers.iter().any(|timer| timer.flags() != 0),
                "empty watchdog flags"
            );
        }
        self.watchdog = timers;
        Ok(())
    }
}

#[cfg(test)]
pub(super) fn contract() {
    use crate::x32::{InstructionModel, Processor, SDRAM_BYTES};
    use zeff_sh2::Step;

    fn boot(value: u16) -> Vec<u8> {
        let mut image = vec![0; 0x11a];
        image[..4].copy_from_slice(&0x100_u32.to_be_bytes());
        image[4..8].copy_from_slice(&0x2603fff0_u32.to_be_bytes());
        image[0x20..0x24].copy_from_slice(&0x118_u32.to_be_bytes());
        let (words, _) = image[0x100..0x10e].as_chunks_mut::<2>();
        for (bytes, word) in words
            .iter_mut()
            .zip([0xd103_u16, 0x9007, 0x2101, 0x7101, 0x6110, 0xaffe, 9])
        {
            *bytes = word.to_be_bytes();
        }
        image[0x110..0x114].copy_from_slice(&WTCSR.to_be_bytes());
        image[0x114..0x116].copy_from_slice(&value.to_be_bytes());
        image[0x118..0x11a].copy_from_slice(&9_u16.to_be_bytes());
        image
    }

    let mut model =
        InstructionModel::new(boot(0x5a51), boot(0x5aff), vec![0; SDRAM_BYTES], [0; 16]).unwrap();
    model.enable_cache().unwrap();
    model.enable_initialization().unwrap();
    let legacy = model.encode_state().unwrap();
    for (cpu, value) in [(Processor::Master, 0x51), (Processor::Slave, 0xffffffff)] {
        let mut retired = 0;
        for _ in 0..20 {
            if matches!(model.advance(cpu, true).unwrap(), Step::Instruction { .. }) {
                retired += 1;
                if retired == 5 {
                    break;
                }
            }
        }
        assert_eq!(retired, 5);
        assert_eq!(model.registers(cpu).r[1], value);
    }
    let controller = model.initialization.as_mut().unwrap();
    let unsupported = Request {
        address: WTCSR,
        width: Width::Word,
        kind: AccessKind::Data,
        write: Some(0xa578),
    };
    assert_eq!(
        controller.watchdog(1, unsupported),
        Err(BusError::UnmodeledAddress(WTCSR))
    );
    assert_eq!(controller.watchdog.map(|timer| timer.count), [0x51, 0xff]);
    let state = model.encode_state().unwrap();
    let mut restored = model.clone();
    restored.decode_state(&legacy).unwrap();
    assert_eq!(restored.encode_state().unwrap(), legacy);
    restored.decode_state(&state).unwrap();
    assert_eq!(restored, model);
    restored.reset_synthetic();
    assert_eq!(
        restored.initialization.as_ref().unwrap().watchdog,
        [Watchdog::default(); 2]
    );
    timed_contract(model);
}

#[cfg(test)]
fn timed_contract(mut model: crate::x32::InstructionModel) {
    use crate::x32::Processor;
    use zeff_sh2::Interrupt;

    fn write(model: &mut crate::x32::InstructionModel, value: u32) {
        model
            .initialization
            .as_mut()
            .unwrap()
            .watchdog(
                0,
                Request {
                    address: WTCSR,
                    width: Width::Word,
                    kind: AccessKind::Data,
                    write: Some(value),
                },
            )
            .unwrap();
    }
    let controller = model.initialization.as_mut().unwrap();
    controller.local[0].configured = 0x7f;
    controller.mode = true;
    for (address, value) in [(0xfffffee2, 0x50), (0xfffffee4, 0x0800)] {
        controller.intc[0]
            .access(Request {
                address,
                width: Width::Word,
                kind: AccessKind::Data,
                write: Some(value),
            })
            .unwrap();
    }
    let event = Interrupt::Irq {
        level: 5,
        vector: 8,
    };
    write(&mut model, 0x5aff);
    write(&mut model, 0xa538);
    let mut unclocked = model.encode_state().unwrap();
    let tag = unclocked
        .windows(WDT_STATE.len())
        .position(|bytes| bytes == WDT_STATE)
        .unwrap();
    unclocked[tag + WDT_STATE.len() + 1] |= 0x20;
    assert!(model.decode_state(&unclocked).is_err());
    let mut bulk = model.clone();
    bulk.advance_initialization_clocks(4).unwrap();
    model.advance_initialization_clocks(2).unwrap();
    assert!(model.initialization.as_ref().unwrap().watchdog[0].overflow);
    let mut contended = model.clone();
    write(&mut contended, 0x5a10);
    contended.advance_initialization_clocks(2).unwrap();
    let cancelled = contended.initialization.as_ref().unwrap();
    assert!(!cancelled.watchdog[0].overflow);
    assert_eq!(cancelled.watchdog[0].count, 0x11);
    model.advance_initialization_clocks(1).unwrap();
    assert_eq!(model.initialization.as_ref().unwrap().watchdog_irq(0), None);
    contended
        .decode_state(&model.encode_state().unwrap())
        .unwrap();
    model.advance_initialization_clocks(1).unwrap();
    contended.advance_initialization_clocks(1).unwrap();
    assert_eq!(model, bulk);
    assert_eq!(model, contended);
    assert_eq!(
        model.initialization.as_ref().unwrap().watchdog_irq(0),
        Some(event)
    );
    assert_eq!(model.initialization.as_ref().unwrap().watchdog_irq(1), None);
    for _ in 0..2 {
        model.advance(Processor::Master, true).unwrap();
        assert_eq!(model.cpus[0].accepted_interrupt(), None);
    }
    model.cpus[0].registers.sr = 0;
    model.advance(Processor::Master, false).unwrap();
    assert_eq!(model.cpus[0].accepted_interrupt(), Some(event));
    let snapshot = model.encode_state().unwrap();
    contended.decode_state(&snapshot).unwrap();
    for _ in 0..8 {
        assert_eq!(
            model.advance(Processor::Master, true),
            contended.advance(Processor::Master, true)
        );
        assert_eq!(model, contended);
        if model.registers(Processor::Master).pc == 0x118 {
            assert_eq!(model.cpus[0].accepted_interrupt(), None);
            assert_eq!(
                model.initialization.as_ref().unwrap().watchdog_irq(0),
                Some(event)
            );
            let controller = model.initialization.as_mut().unwrap();
            assert_eq!(
                controller.watchdog(
                    0,
                    Request {
                        address: WTCSR,
                        width: Width::Byte,
                        kind: AccessKind::Data,
                        write: None,
                    }
                ),
                Ok(0xb8)
            );
            write(&mut model, 0xa538);
            model.advance_initialization_clocks(1).unwrap();
            assert_eq!(
                model.initialization.as_ref().unwrap().watchdog_irq(0),
                Some(event)
            );
            model.advance_initialization_clocks(1).unwrap();
            assert_eq!(model.initialization.as_ref().unwrap().watchdog_irq(0), None);
            write(&mut model, 0x5aff);
            model.advance_initialization_clocks(4).unwrap();
            assert_eq!(
                model.initialization.as_ref().unwrap().watchdog_irq(0),
                Some(event)
            );
            write(&mut model, 0xa518);
            model.advance_initialization_clocks(2).unwrap();
            let controller = model.initialization.as_ref().unwrap();
            assert_eq!(controller.watchdog_irq(0), None);
            assert_eq!(controller.watchdog[0], Watchdog::default());
            return;
        }
    }
    panic!("watchdog vector did not reach handler");
}
