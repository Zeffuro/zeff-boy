use super::*;

mod arithmetic;
mod bus;
mod comparison;
mod control;
mod logical;
mod operations;
mod pilot;
mod waits_state;

mod batch_arithmetic;
mod batch_control;

mod batch_memory;

mod batch_atomic;

mod batch_interrupt;

// Historical receipts cover the preserved prefix; interrupt receipts cover full states.
fn legacy_bytes(cpu: &Cpu) -> Vec<u8> {
    let mut bytes = cpu.encode_state().unwrap();
    let control = bytes.split_off(bytes.len() - 9);
    assert_eq!(&control[..8], b"SH2CTL01");
    assert!(control[8] <= 1);
    bytes
}

mod batch_sleep;

mod batch_mac_long;
