use super::*;
use std::sync::Arc;

pub(super) fn contract() {
    let mut h = Harness::new();
    let baseline = h.clone();
    let nested = baseline.clone();
    assert!(Arc::ptr_eq(&h.ram, &baseline.ram));
    h.control(0x11);
    assert!(Arc::ptr_eq(&h.ram, &baseline.ram));
    h.run(request(0x06000000, Width::Long, None));
    h.run(request(0x06000001, Width::Byte, None));
    h.run(request(0x26000000, Width::Long, None));
    assert!(Arc::ptr_eq(&h.ram, &baseline.ram));
    assert!(matches!(
        h.access(request(0x26000000, Width::Long, Some(0)), false),
        Reply::Fault(BusError::CacheThroughWriteHitUnavailable)
    ));
    assert!(Arc::ptr_eq(&h.ram, &baseline.ram));
    let write = request(0x06000000, Width::Long, Some(0x12345678));
    assert!(matches!(h.access(write, false), Reply::Pending { .. }));
    assert!(Arc::ptr_eq(&h.ram, &baseline.ram));
    assert_eq!(h.access(write, true), Reply::Ready(0));
    assert!(!Arc::ptr_eq(&h.ram, &baseline.ram));
    assert_eq!(&h.ram[..4], &[0x12, 0x34, 0x56, 0x78]);
    assert_eq!(&baseline.ram[..4], &[0, 1, 2, 3]);
    assert!(Arc::ptr_eq(&baseline.ram, &nested.ram));
    let backing = h.ram.as_ptr();
    h.run(request(0x06000004, Width::Long, Some(0xabcdef98)));
    assert_eq!(h.ram.as_ptr(), backing);
}
