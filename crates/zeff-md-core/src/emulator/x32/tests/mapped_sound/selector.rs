use super::*;
use crate::cartridge::Cartridge;
use crate::hardware::audio::Audio;
use crate::hardware::bus::scheduled::{CompactBus, ScheduledBus};
use crate::hardware::sound::{
    SoundMemory,
    schedule::{SoundInterval, SoundSchedule},
};
use crate::x32::SoundRomMap;
use zeff_emu_common::save_state::{StateReader, StateWriter};
use zeff_m68k::bus::{BusAccess, BusResponse, ByteLanes};
use zeff_m68k::timing::{
    ClockedBus, CpuClocks, CycleResult, InterruptAperture, InterruptVector, ObservedCycle,
};

#[derive(Clone)]
struct Snapshot {
    cpu: zeff_z80::Cpu,
    memory: SoundMemory,
    schedule: SoundSchedule,
    cartridge: Cartridge,
    audio: Audio,
    ram: Vec<u8>,
    map: SoundRomMap,
    now: u64,
    deadline: u64,
    completion_cycles: u64,
    expected: u8,
    speculative: u8,
}
#[derive(Default)]
struct Evidence {
    captured: Option<Snapshot>,
    published: Option<u8>,
}
struct Observed<'a, 'b> {
    inner: CompactBus<'a>,
    evidence: &'b mut Evidence,
}
impl Observed<'_, '_> {
    fn capture(&mut self, access: BusAccess, success: bool) {
        if !success
            || self.evidence.captured.is_some()
            || access.bus_address != 0xa15104
            || access.lanes != ByteLanes::Lower
        {
            return;
        }
        let live = &self.inner.0;
        let current = live.bus.x32_sound_rom_map().unwrap();
        let Some(pending) = &live.schedule.pending else {
            return;
        };
        let Some((prepared, read)) = pending.mapped_read_witness() else {
            return;
        };
        if read.address != 0x900001 || prepared.bank == current.bank {
            return;
        }
        assert!(pending.deadline > live.bus.now.get());
        let expected = current.read(&live.bus.cartridge, read.address).unwrap();
        assert_ne!(expected, read.value);
        self.evidence.captured = Some(Snapshot {
            cpu: live.cpu.clone(),
            memory: live.bus.sound.clone(),
            schedule: live.schedule.clone(),
            cartridge: live.bus.cartridge.clone(),
            audio: live.bus.audio.clone(),
            ram: live.bus.ram.to_vec(),
            map: current,
            now: live.bus.now.get(),
            deadline: pending.deadline,
            completion_cycles: pending.cpu.cycles(),
            expected,
            speculative: read.value,
        });
    }
    fn publication(&mut self) {
        let Some(saved) = &self.evidence.captured else {
            return;
        };
        if self.evidence.published.is_some() || self.inner.0.bus.now.get() < saved.deadline {
            return;
        }
        assert!(self.inner.0.cpu.cycles() >= saved.completion_cycles);
        let value = self.inner.0.cpu.regs().b;
        assert_eq!(value, saved.expected);
        self.evidence.published = Some(value);
    }
}
impl ClockedBus for Observed<'_, '_> {
    type Error = Box<crate::hardware::bus::BusError>;
    fn read_cycle(&mut self, access: BusAccess, start: CpuClocks) -> CycleResult<u16, Self::Error> {
        let result = self.inner.read_cycle(access, start);
        self.publication();
        result
    }
    fn read_cycle_observed(
        &mut self,
        access: BusAccess,
        start: CpuClocks,
        aperture: InterruptAperture,
    ) -> ObservedCycle<u16, Self::Error> {
        let result = self.inner.read_cycle_observed(access, start, aperture);
        self.publication();
        result
    }
    fn read_discarded_cycle(
        &mut self,
        access: BusAccess,
        start: CpuClocks,
    ) -> CycleResult<(), Self::Error> {
        let result = self.inner.read_discarded_cycle(access, start);
        self.publication();
        result
    }
    fn write_cycle(
        &mut self,
        access: BusAccess,
        value: u16,
        start: CpuClocks,
    ) -> CycleResult<(), Self::Error> {
        let result = self.inner.write_cycle(access, value, start);
        self.capture(access, result.result.is_ok());
        self.publication();
        result
    }
    fn write_cycle_observed(
        &mut self,
        access: BusAccess,
        value: u16,
        start: CpuClocks,
    ) -> ObservedCycle<(), Self::Error> {
        let result = self.inner.write_cycle_observed(access, value, start);
        self.capture(access, result.cycle.result.is_ok());
        self.publication();
        result
    }
    fn idle(&mut self, start: CpuClocks, clocks: u32) {
        self.inner.idle(start, clocks);
        self.publication();
    }
    fn begin_reset_output(&mut self, start: CpuClocks) -> Result<BusResponse<()>, Self::Error> {
        self.inner.begin_reset_output(start)
    }
    fn end_reset_output(&mut self, end: CpuClocks) {
        self.inner.end_reset_output(end);
    }
    fn begin_rmw(
        &mut self,
        access: BusAccess,
        start: CpuClocks,
    ) -> Result<BusResponse<()>, Self::Error> {
        self.inner.begin_rmw(access, start)
    }
    fn end_rmw(&mut self, end: CpuClocks) {
        self.inner.end_rmw(end);
    }
    fn acknowledge_cycle(
        &mut self,
        access: BusAccess,
        start: CpuClocks,
    ) -> CycleResult<BusResponse<InterruptVector>, Self::Error> {
        let result = self.inner.acknowledge_cycle(access, start);
        self.publication();
        result
    }
}
fn observed_step(machine: &mut Emulator, evidence: &mut Evidence) -> MachineStep {
    assert!(machine.concurrent_sound && machine.input_fault().is_none());
    assert!(machine.bus.owned.is_none());
    assert!(!machine.bus.clock_fault && machine.sound_schedule.fault.is_none());
    machine.bus.audio.begin_batch();
    machine.main_stopped = false;
    machine
        .cpu
        .interrupt_input()
        .set_level(machine.bus.interrupt_level());
    let before = machine.bus.now;
    let cpu = machine
        .cpu
        .step_boundary(&mut Observed {
            inner: CompactBus(ScheduledBus::new(
                &mut machine.bus,
                &mut machine.sound_cpu,
                &mut machine.sound_schedule,
            )),
            evidence,
        })
        .unwrap();
    assert_ne!(cpu, zeff_m68k::timing::TimedOutcome::Stopped);
    assert!(!machine.bus.clock_fault && machine.sound_schedule.fault.is_none());
    machine.bus.audio.finish_batch();
    machine.bus.audio.trace_origin = None;
    MachineStep {
        cpu,
        elapsed: machine.bus.now.checked_duration_since(before).unwrap(),
    }
}
impl Snapshot {
    fn decode_component(&self, bytes: &[u8]) -> anyhow::Result<Self> {
        let mut reader = StateReader::new(bytes);
        let now = reader.read_u64()?;
        let map = SoundRomMap::read_state(&mut reader)?;
        let memory = SoundMemory::read_state(&mut reader)?;
        let mut cpu = zeff_z80::Cpu::new();
        let mut schedule = SoundSchedule {
            x32_local_only: true,
            x32_mapped_rom: true,
            ..Default::default()
        };
        schedule.read_state(&mut cpu, &mut reader)?;
        anyhow::ensure!(reader.is_exhausted(), "component trailing data");
        schedule.validate_x32_mapped(&cpu, &memory, &self.cartridge, (now, map))?;
        Ok(Snapshot {
            cpu,
            memory,
            schedule,
            now,
            map,
            ..self.clone()
        })
    }
    fn advance(&mut self, ticks: u64) {
        let end = self.now + ticks;
        self.schedule.advance_mapped(
            &mut self.cpu,
            &mut self.memory,
            &mut self.cartridge,
            &mut self.ram,
            (
                SoundInterval::new(self.now..end, &mut self.audio),
                Some(self.map),
            ),
        );
        self.now = end;
        assert_eq!(self.schedule.fault, None);
    }
    fn restored_futures(&self, digest: &mut Sha256) {
        self.schedule
            .validate_x32_mapped(
                &self.cpu,
                &self.memory,
                &self.cartridge,
                (self.now, self.map),
            )
            .unwrap();
        let mut writer = StateWriter::new();
        writer.write_u64(self.now);
        self.map.write_state(&mut writer);
        self.memory.write_state(&mut writer).unwrap();
        self.schedule.write_state(&self.cpu, &mut writer).unwrap();
        let bytes = writer.into_bytes();
        let mut restored = self.decode_component(&bytes).unwrap();
        assert_eq!(restored.cpu, self.cpu);
        assert_eq!(restored.memory, self.memory);
        assert_eq!(restored.schedule, self.schedule);
        let tag = bytes
            .windows(8)
            .position(|part| part == b"X32SND01")
            .unwrap();
        assert_eq!(bytes[tag + 8], 1);
        let mut bad = bytes.clone();
        bad[tag + 10] ^= 1;
        assert!(self.decode_component(&bad).is_err());
        let mut original = self.clone();
        for ticks in [1, 17, 3, 41, 7, 2, 53, 11] {
            original.advance(ticks);
            restored.advance(ticks);
            assert_eq!(original.cpu, restored.cpu);
            assert_eq!(original.memory, restored.memory);
            assert_eq!(original.schedule, restored.schedule);
        }
        assert_eq!(original.cpu.regs().b, self.expected);
        let mut a = Vec::new();
        let mut b = Vec::new();
        original.audio.drain_into(&mut a);
        restored.audio.drain_into(&mut b);
        assert_eq!(a, b);
        digest.update(bytes);
        digest.update([self.expected, self.speculative]);
    }
}
pub(super) fn contract(digest: &mut Sha256) {
    let mut observed = fresh(true, true);
    let mut normal = observed.clone();
    let mut evidence = Evidence::default();
    for _ in 0..4000 {
        let expected = normal.step_instruction().unwrap();
        assert_eq!(observed_step(&mut observed, &mut evidence), expected);
        assert_eq!(observed, normal);
        if evidence.published.is_some() {
            break;
        }
    }
    let captured = evidence
        .captured
        .expect("guest selector changes during actual bus callback");
    assert_eq!(evidence.published, Some(captured.expected));
    captured.restored_futures(digest);
    assert_eq!(observed.sound_bank(), 0x120);
    future(&observed, true, digest);
}
