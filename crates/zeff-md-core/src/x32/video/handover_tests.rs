use super::*;
use sha2::Sha256;
fn fresh(operation: Request) -> InstructionModel {
    let mut c = config();
    c.policy = BlankVideoPolicy::FunctionalPeerIndependentSevenPlusThreeWordsNextAddress;
    fresh_with_config(operation, true, c)
}
fn roundtrip(m: &InstructionModel, operation: Request, digest: &mut Sha256) -> InstructionModel {
    let bytes = m.encode_state().unwrap();
    let mut copy = fresh(operation);
    copy.decode_state(&bytes).unwrap();
    assert_eq!(&copy, m);
    digest.update(bytes);
    copy
}
fn rejected_main(m: &mut InstructionModel, value: u32) {
    let before = m.clone();
    assert_eq!(
        m.write_main_special(request(0xa15100, Width::Byte, Some(value))),
        Err(BusError::VideoBusy)
    );
    assert_eq!(*m, before);
}
pub(super) fn contract(digest: &mut Sha256) {
    let fm = request(0x20004000, Width::Byte, Some(0xa4));
    let mut m = fresh(fm);
    m.advance(Processor::Slave, false).unwrap();
    let peer = m.cpus[1].pending_transfer();
    assert!(peer.is_some());
    pending(&mut m, Processor::Master, fm);
    let mut copy = roundtrip(&m, fm, digest);
    finish(&mut m, Processor::Master, 0x2100);
    finish(&mut copy, Processor::Master, 0x2100);
    assert_eq!(m, copy);
    assert!(m.blank_video_snapshot().unwrap().fm);
    assert_eq!(m.cpus[1].pending_transfer(), peer);
    for i in 0..8 {
        let role = if i & 1 == 0 {
            Processor::Slave
        } else {
            Processor::Master
        };
        assert_eq!(m.advance(role, i % 3 != 0), copy.advance(role, i % 3 != 0));
        assert_eq!(m, copy);
        digest.update(m.encode_state().unwrap());
    }
    let mut main = fresh(fm);
    main.advance(Processor::Slave, false).unwrap();
    let peer = main.cpus[1].pending_transfer();
    main_write(&mut main, 0xa15100, Width::Byte, 0xa4);
    assert_eq!(main.cpus[1].pending_transfer(), peer);
    roundtrip(&main, fm, digest);
    let bytes = main.encode_state().unwrap();
    let mut old = super::fresh(fm, true);
    let before = old.clone();
    assert!(old.decode_state(&bytes).is_err());
    assert_eq!(old, before);
    let bytes = old.encode_state().unwrap();
    let before = main.clone();
    assert!(main.decode_state(&bytes).is_err());
    assert_eq!(main, before);
    for operation in [fm, request(0x20004000, Width::Word, Some(0xa400))] {
        let mut peer = fresh(operation);
        pending(&mut peer, Processor::Slave, operation);
        rejected_main(&mut peer, 0xa4);
        roundtrip(&peer, operation, digest);
    }
    let palette = request(0x20004200, Width::Word, Some(0x1111));
    let mut peer = fresh(palette);
    main_write(&mut peer, 0xa15100, Width::Byte, 0xa4);
    pending(&mut peer, Processor::Slave, palette);
    rejected_main(&mut peer, 0x24);
    roundtrip(&peer, palette, digest);
    let mut fill = fresh(palette);
    main_write(&mut fill, 0xa15184, Width::Word, 0);
    main_write(&mut fill, 0xa15186, Width::Word, 0);
    main_write(&mut fill, 0xa15188, Width::Word, 0x5aa5);
    assert!(fill.blank_video_snapshot().unwrap().busy_remaining != 0);
    rejected_main(&mut fill, 0xa4);
    let mut copy = roundtrip(&fill, palette, digest);
    fill.advance_initialization_clocks(10).unwrap();
    copy.advance_initialization_clocks(10).unwrap();
    assert_eq!(copy, fill);
    assert_eq!(fill.blank_video_snapshot().unwrap().busy_remaining, 0);
}
