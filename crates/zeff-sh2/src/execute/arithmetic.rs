use crate::Flight;
use crate::decode::Operation;

impl Flight {
    pub(super) fn execute_arithmetic(&mut self, opcode: u16, operation: Operation) -> bool {
        let n = usize::from((opcode >> 8) & 15);
        let m = usize::from((opcode >> 4) & 15);
        let r = self.origin.r;
        let sr = self.origin.sr;
        match operation {
            Operation::CompareString => {
                let difference = r[n] ^ r[m];
                let equal = [0, 8, 16, 24]
                    .into_iter()
                    .any(|shift| (difference >> shift) & 0xff == 0);
                self.staged.sr = (sr & !1) | u32::from(equal);
            }
            Operation::DivideZeroUnsigned => self.staged.sr = sr & !0x301,
            Operation::DivideZeroSigned => {
                let q = r[n] >> 31;
                let m = r[m] >> 31;
                self.staged.sr = (sr & !0x301) | (m << 9) | (q << 8) | (m ^ q);
            }
            Operation::DivideStep => {
                let old_q = sr & 0x100 != 0;
                let m_flag = sr & 0x200 != 0;
                let sign = r[n] >> 31 != 0;
                let shifted = (r[n] << 1) | (sr & 1);
                // The divisor observes the shifted value when the registers alias.
                let divisor = if n == m { shifted } else { r[m] };
                let (result, carry) = if old_q == m_flag {
                    shifted.overflowing_sub(divisor)
                } else {
                    shifted.overflowing_add(divisor)
                };
                let q = sign ^ carry ^ m_flag;
                self.staged.r[n] = result;
                self.staged.sr = (sr & !0x101) | (u32::from(q) << 8) | u32::from(q == m_flag);
            }
            Operation::MultiplyLong => self.staged.macl = r[n].wrapping_mul(r[m]),
            Operation::MultiplySignedWord => {
                self.staged.macl =
                    (i32::from(r[n] as u16 as i16) * i32::from(r[m] as u16 as i16)) as u32;
            }
            Operation::MultiplyUnsignedWord => {
                self.staged.macl = u32::from(r[n] as u16) * u32::from(r[m] as u16);
            }
            Operation::MultiplySignedDouble | Operation::MultiplyUnsignedDouble => {
                let product = if operation == Operation::MultiplySignedDouble {
                    (i64::from(r[n] as i32) * i64::from(r[m] as i32)) as u64
                } else {
                    u64::from(r[n]) * u64::from(r[m])
                };
                self.staged.macl = product as u32;
                self.staged.mach = (product >> 32) as u32;
            }
            _ => return false,
        }
        true
    }
}
