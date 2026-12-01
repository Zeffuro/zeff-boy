use super::*;

impl PendingSound {
    pub(super) fn guard_x32_local(&self) -> Result<(), SoundFault> {
        if self.mapped_write.is_some()
            || self.any_bank_access
            || self.bank_access.is_some()
            || self.observed_bank_access.is_some()
            || self
                .replay
                .is_some_and(|replay| replay.bank_identity.is_some())
            || self.writes != WorkWrites::default()
            || self.register_writes != RegisterWrites::default()
            || self.sf001_writes != Sf001Writes::default()
            || self.sf002_writes != Sf002Writes::default()
        {
            return Err(SoundFault::ExpansionUnavailable);
        }
        Ok(())
    }
}

impl SoundSchedule {
    pub(super) fn guard_x32_local_pending(&self) -> Result<(), SoundFault> {
        if let Some(pending) = &self.pending {
            pending.guard_x32_local()?;
        }
        Ok(())
    }

    pub(crate) fn validate_x32_local(
        &self,
        cpu: &Cpu,
        memory: &SoundMemory,
        cartridge: &Cartridge,
        now: u64,
    ) -> anyhow::Result<()> {
        self.validate_state(cpu, now)?;
        anyhow::ensure!(self.x32_local_only, "32X local SOUND policy absent");
        let Some(pending) = &self.pending else {
            return Ok(());
        };
        anyhow::ensure!(
            pending.start <= now
                && pending
                    .replay
                    .is_none_or(|replay| replay.preparation.now <= now),
            "32X SOUND preparation lies beyond clock epoch"
        );
        let preparation = pending.replay.map_or(
            Preparation {
                now: pending.start,
                state: self.state,
                bounded: true,
                opn2_status: 0,
            },
            |replay| replay.preparation,
        );
        anyhow::ensure!(preparation.bounded, "unbounded 32X SOUND continuation");
        let irq = pending
            .replay
            .map_or(pending.memory.irq_asserted, |replay| replay.irq_asserted);
        let mut source = memory.snapshot();
        if let Some(replay) = pending.replay {
            source.bank = replay.bank;
        }
        let verified = PendingSound::prepare_with(
            cpu,
            &source,
            cartridge,
            preparation,
            irq,
            pending
                .replay
                .and_then(|replay| pending.legacy_relative_replay(replay)),
        )
        .map_err(|fault| anyhow::anyhow!("32X SOUND reconstruction: {fault:?}"))?;
        verified
            .guard_x32_local()
            .map_err(|fault| anyhow::anyhow!("32X SOUND reconstruction: {fault:?}"))?;
        anyhow::ensure!(
            pending.cpu == verified.cpu
                && pending.state == verified.state
                && pending.instruction == verified.instruction
                && pending.start == verified.start
                && pending.deadline == verified.deadline
                && pending.memory.ram == verified.memory.ram
                && pending.memory.bank == verified.memory.bank
                && pending.psg_writes == verified.psg_writes
                && pending.opn2_writes == verified.opn2_writes,
            "32X local SOUND continuation effects mismatch"
        );
        Ok(())
    }
}

#[cfg(test)]
pub(crate) fn x32_contract(digest: &mut sha2::Sha256) {
    use sha2::Digest;
    use zeff_emu_common::save_state::{StateReader, StateWriter};
    use zeff_z80::ResetState;

    fn cartridge() -> Cartridge {
        let mut bytes = vec![0; 0x100];
        bytes[..8].copy_from_slice(&[0, 0xff, 0xff, 0xfc, 0, 0, 0, 8]);
        Cartridge::new(bytes).unwrap()
    }
    fn memory(program: &[u8]) -> SoundMemory {
        let mut memory = SoundMemory::default();
        memory.set_reset(false);
        memory.ram[..program.len()].copy_from_slice(program);
        memory
    }
    fn prepared(cpu: &Cpu, memory: &SoundMemory, cartridge: &Cartridge) -> PendingSound {
        PendingSound::prepare_with(
            cpu,
            memory,
            cartridge,
            Preparation {
                now: 0,
                state: BusState::default(),
                bounded: true,
                opn2_status: 0,
            },
            false,
            None,
        )
        .unwrap()
    }
    let mut cartridge = cartridge();
    let mut memory = memory(&[0x3e, 0x5a, 0x32, 0, 2, 0x76]);
    let mut cpu = Cpu::new();
    let mut schedule = SoundSchedule {
        x32_local_only: true,
        ..SoundSchedule::default()
    };
    let mut audio = Audio::default();
    let mut ram = vec![0; WORK_RAM_MASK + 1];
    schedule.advance(
        &mut cpu,
        &mut memory,
        &mut cartridge,
        &mut ram,
        SoundInterval::new(0..61, &mut audio),
    );
    schedule
        .validate_x32_local(&cpu, &memory, &cartridge, 61)
        .unwrap();
    assert!(schedule.pending.is_some());
    let mut writer = StateWriter::new();
    schedule.write_state(&cpu, &mut writer).unwrap();
    let encoded = writer.into_bytes();
    let mut copy = SoundSchedule {
        x32_local_only: true,
        ..SoundSchedule::default()
    };
    let mut restored_cpu = Cpu::new();
    copy.read_state(&mut restored_cpu, &mut StateReader::new(&encoded))
        .unwrap();
    assert!(copy.x32_local_only);
    copy.validate_x32_local(&restored_cpu, &memory, &cartridge, 61)
        .unwrap();
    assert_eq!(copy, schedule);
    let mut restored_memory = memory.clone();
    let mut restored_audio = audio.clone();
    let mut restored_cart = cartridge.clone();
    let mut restored_ram = ram.clone();
    schedule.advance(
        &mut cpu,
        &mut memory,
        &mut cartridge,
        &mut ram,
        SoundInterval::new(61..1000, &mut audio),
    );
    copy.advance(
        &mut restored_cpu,
        &mut restored_memory,
        &mut restored_cart,
        &mut restored_ram,
        SoundInterval::new(61..1000, &mut restored_audio),
    );
    assert_eq!(memory.ram[0x200], 0x5a);
    assert_eq!(restored_cpu, cpu);
    assert_eq!(restored_memory, memory);
    assert_eq!(copy, schedule);
    assert_eq!(restored_ram, ram);
    assert_eq!(restored_cart, cartridge);
    digest.update(encoded);

    let mut bank_memory = memory.clone();
    bank_memory.bank = 0;
    let bank_cpu = Cpu::new_with_reset(ResetState::new(0x8000, 0));
    let mut forged = prepared(&bank_cpu, &bank_memory, &cartridge);
    assert!(forged.guard_x32_local().is_err());
    forged.any_bank_access = false;
    forged.bank_access = None;
    forged.observed_bank_access = None;
    forged.replay = None;
    assert!(forged.guard_x32_local().is_ok());
    let mut forged_schedule = SoundSchedule {
        x32_local_only: true,
        pending: Some(forged),
        ..SoundSchedule::default()
    };
    assert!(
        forged_schedule
            .validate_x32_local(&bank_cpu, &bank_memory, &cartridge, 0)
            .is_err()
    );

    let mut fetch_cpu = bank_cpu.clone();
    let mut fetch_memory = bank_memory.clone();
    let mut fetch_schedule = SoundSchedule {
        x32_local_only: true,
        ..SoundSchedule::default()
    };
    let mut fetch_audio = Audio::default();
    let before = (fetch_cpu.clone(), fetch_memory.clone(), ram.clone());
    fetch_schedule.advance(
        &mut fetch_cpu,
        &mut fetch_memory,
        &mut cartridge,
        &mut ram,
        SoundInterval::new(0..1, &mut fetch_audio),
    );
    assert_eq!(fetch_schedule.fault, Some(SoundFault::ExpansionUnavailable));
    assert_eq!((fetch_cpu, fetch_memory, ram.clone()), before);
    assert!(fetch_schedule.pending.is_none());

    let source = Cpu::new();
    let local = prepared(&source, &memory, &cartridge);
    let future = PendingSound::prepare_with(
        &source,
        &memory,
        &cartridge,
        Preparation {
            now: 1000,
            state: BusState::default(),
            bounded: true,
            opn2_status: 0,
        },
        false,
        None,
    )
    .unwrap();
    forged_schedule.pending = Some(future);
    assert!(
        forged_schedule
            .validate_x32_local(&source, &memory, &cartridge, 0)
            .is_err()
    );
    let mut corrupt = local.clone();
    corrupt.memory.ram[0x100] ^= 1;
    forged_schedule.pending = Some(corrupt);
    assert!(
        forged_schedule
            .validate_x32_local(&source, &memory, &cartridge, 0)
            .is_err()
    );
    let mut corrupt = local;
    corrupt.writes.0[0] = Some((0, 1));
    assert!(corrupt.guard_x32_local().is_err());

    for bank in [0, 0x1ff] {
        for write in [false, true] {
            let program = if write {
                [0x32, 8, 0x80, 0x76]
            } else {
                [0x3a, 8, 0x80, 0x76]
            };
            let mut memory = bank_memory.clone();
            memory.ram[..4].copy_from_slice(&program);
            memory.bank = bank;
            let before = memory.ram.snapshot();
            let mut cpu = Cpu::new();
            let mut schedule = SoundSchedule {
                x32_local_only: true,
                ..SoundSchedule::default()
            };
            let mut audio = Audio::default();
            let mut ram = vec![0xa7; WORK_RAM_MASK + 1];
            schedule.advance(
                &mut cpu,
                &mut memory,
                &mut cartridge,
                &mut ram,
                SoundInterval::new(0..1000, &mut audio),
            );
            assert!(schedule.fault.is_some());
            assert_eq!(memory.ram, before);
            assert!(ram.iter().all(|value| *value == 0xa7));
            assert!(schedule.pending.is_none());
            assert!(schedule.validate_state(&cpu, 1000).is_err());
        }
    }
    let mut schedule = SoundSchedule {
        x32_local_only: true,
        ..SoundSchedule::default()
    };
    schedule.reset_cpu(
        &mut cpu,
        &mut memory,
        &mut crate::sound_trace::NoSoundCapture,
    );
    assert!(schedule.x32_local_only);
}
