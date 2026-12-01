use crate::bus::{AccessKind, Request, Width};
use crate::decode::Operation;
use crate::{Destination, Flight, Special};

impl Flight {
    pub(super) fn execute_control(&mut self, opcode: u16, operation: Operation) -> bool {
        use Operation::*;
        let n = usize::from((opcode >> 8) & 15);
        match operation {
            BranchFalse | BranchFalseDelayed | BranchTrue | BranchTrueDelayed => {
                let want_true = matches!(operation, BranchTrue | BranchTrueDelayed);
                if (self.origin.sr & 1 != 0) == want_true {
                    let target = self
                        .origin
                        .pc
                        .wrapping_add(4)
                        .wrapping_add_signed(i32::from(opcode as u8 as i8) * 2);
                    if matches!(operation, BranchFalseDelayed | BranchTrueDelayed) {
                        self.next_branch = Some(target);
                        self.minimum_cycles = 2;
                    } else {
                        self.staged.pc = target;
                        self.minimum_cycles = 3;
                    }
                }
            }
            BranchRegisterRelative | BranchSubroutineRegisterRelative => {
                self.next_branch = Some(
                    self.origin
                        .pc
                        .wrapping_add(4)
                        .wrapping_add(self.origin.r[n]),
                );
                if operation == BranchSubroutineRegisterRelative {
                    self.staged.pr = self.origin.pc.wrapping_add(4);
                }
            }
            ClearMac => {
                self.staged.mach = 0;
                self.staged.macl = 0;
            }
            DecrementTest => {
                let value = self.origin.r[n].wrapping_sub(1);
                self.staged.r[n] = value;
                self.staged.sr = (self.origin.sr & !1) | u32::from(value == 0);
            }
            LoadGlobalBase | LoadMacHigh | LoadMacLow | LoadProcedure => {
                let special = match operation {
                    LoadGlobalBase => Special::Gbr,
                    LoadMacHigh => Special::Mach,
                    LoadMacLow => Special::Macl,
                    _ => Special::Pr,
                };
                special.set(&mut self.staged, self.origin.r[n]);
            }
            LoadStatusMemory | LoadGlobalBaseMemory | LoadVectorBaseMemory | LoadMacHighMemory
            | LoadMacLowMemory | LoadProcedureMemory => {
                let special = match operation {
                    LoadStatusMemory => Special::Sr,
                    LoadGlobalBaseMemory => Special::Gbr,
                    LoadVectorBaseMemory => Special::Vbr,
                    LoadMacHighMemory => Special::Mach,
                    LoadMacLowMemory => Special::Macl,
                    _ => Special::Pr,
                };
                self.read(
                    self.origin.r[n],
                    Width::Long,
                    AccessKind::Data,
                    Destination::Special(special),
                );
                self.staged.r[n] = self.origin.r[n].wrapping_add(4);
            }
            StoreStatus | StoreGlobalBase | StoreVectorBase | StoreMacHigh | StoreMacLow
            | StoreProcedure => {
                let special = match operation {
                    StoreStatus => Special::Sr,
                    StoreGlobalBase => Special::Gbr,
                    StoreVectorBase => Special::Vbr,
                    StoreMacHigh => Special::Mach,
                    StoreMacLow => Special::Macl,
                    _ => Special::Pr,
                };
                self.staged.r[n] = special.get(&self.origin);
            }
            StoreStatusMemory
            | StoreGlobalBaseMemory
            | StoreVectorBaseMemory
            | StoreMacHighMemory
            | StoreMacLowMemory
            | StoreProcedureMemory => {
                let special = match operation {
                    StoreStatusMemory => Special::Sr,
                    StoreGlobalBaseMemory => Special::Gbr,
                    StoreVectorBaseMemory => Special::Vbr,
                    StoreMacHighMemory => Special::Mach,
                    StoreMacLowMemory => Special::Macl,
                    _ => Special::Pr,
                };
                let address = self.origin.r[n].wrapping_sub(4);
                self.staged.r[n] = address;
                self.push(
                    Request {
                        address,
                        width: Width::Long,
                        kind: AccessKind::Data,
                        write: Some(special.get(&self.origin)),
                    },
                    Destination::None,
                );
            }
            _ => return false,
        }
        true
    }
}
