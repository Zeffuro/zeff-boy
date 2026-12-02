use super::*;

fn boot(slave: bool) -> Vec<u8> {
    let (mut boot, _, looping) = firmware(slave, false);
    for pair in boot[..looping as usize].as_chunks_mut::<2>().0 {
        if *pair == [0xe0, 0x0f] {
            pair.copy_from_slice(&[0xe0, 0]);
        }
    }
    let branch = 0xa000 | (((0x200_i32 - looping as i32 - 4) / 2) as u16 & 0xfff);
    boot[looping as usize..looping as usize + 2].copy_from_slice(&branch.to_be_bytes());
    for (i, word) in [
        0xd11f_u16, 0xd020, 0x2102, 0x6212, 0x7104, 0xd01f, 0x2102, 0xaffe, 9,
    ]
    .into_iter()
    .enumerate()
    {
        boot[0x200 + i * 2..0x202 + i * 2].copy_from_slice(&word.to_be_bytes());
    }
    for (offset, value) in [
        (0x280, 0x20004200_u32),
        (0x284, 0x1234abcd),
        (0x288, 0x5599aabb),
    ] {
        boot[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
    }
    boot
}
fn fresh() -> Emulator {
    fixture::fresh_active_with_boot([boot(false), boot(true)])
}
fn palette(m: &Emulator) -> [u8; 32] {
    m.synthetic_x32()
        .unwrap()
        .blank_video_snapshot()
        .unwrap()
        .palette_hash
}
fn expected(words: &[u16]) -> [u8; 32] {
    let mut digest = Sha256::new();
    for i in 0..256 {
        digest.update(words.get(i).copied().unwrap_or(0).to_be_bytes());
    }
    digest.finalize().into()
}
fn future(m: &Emulator, role: Processor, digest: &mut Sha256) {
    let bytes = m.encode_frontend_state().unwrap();
    let mut copy = fresh();
    copy.decode_frontend_state(&bytes).unwrap();
    let mut expected = m.clone();
    assert_eq!(copy, expected);
    for i in 0..8 {
        assert_eq!(
            service(&mut copy, role, i % 3 != 0),
            service(&mut expected, role, i % 3 != 0)
        );
        assert_eq!(copy.step_instruction(), expected.step_instruction());
        assert_eq!(copy, expected);
        assert_eq!(copy.drain_audio_samples(), expected.drain_audio_samples());
    }
    digest.update(copy.encode_frontend_state().unwrap());
}
fn at_phase(m: &mut Emulator, phase: u64) {
    let now = m.bus.now.get();
    let target = now / 896040 * 896040 + 2 * 3420 + phase;
    advance(
        m,
        if target > now {
            target - now
        } else {
            target + 896040 - now
        },
    );
}
pub(super) fn contract() {
    let mut digest = Sha256::new();
    crate::x32::active_palette_contract(&mut digest);
    for role in [Processor::Master, Processor::Slave] {
        let mut m = fresh();
        guest(&mut m, 0xa15180, ByteLanes::Both, Some(1));
        at_phase(&mut m, 810);
        let mut found = false;
        for _ in 0..200 {
            if let Step::Waiting { request, .. } = service(&mut m, role, false)
                && request.address == 0x20004200
                && request.width == Width::Long
            {
                found = true;
                break;
            }
            service(&mut m, role, true);
        }
        assert!(found);
        assert_eq!(palette(&m), expected(&[]));
        future(&m, role, &mut digest);
        service(&mut m, role, false);
        assert_eq!(palette(&m), expected(&[]));
        assert!(matches!(service(&mut m, role, true), Step::Waiting { .. }));
        assert_eq!(palette(&m), expected(&[0x1234]));
        future(&m, role, &mut digest);
        let now = m.bus.now.get();
        advance(&mut m, 900 - now % 3420);
        let partial = palette(&m);
        for grant in [false, true, true] {
            assert!(matches!(service(&mut m, role, grant), Step::Waiting { .. }));
            assert_eq!(palette(&m), partial);
        }
        future(&m, role, &mut digest);
        let now = m.bus.now.get();
        advance(&mut m, 3420 + 24 - now % 3420);
        assert!(matches!(
            service(&mut m, role, true),
            Step::Instruction { opcode: 0x2102, .. }
        ));
        assert_eq!(palette(&m), expected(&[0x1234, 0xabcd]));
        future(&m, role, &mut digest);
        let mut read = false;
        for _ in 0..8 {
            if matches!(
                service(&mut m, role, true),
                Step::Instruction { opcode: 0x6212, .. }
            ) {
                read = true;
                break;
            }
        }
        assert!(read);
        assert_eq!(m.synthetic_x32().unwrap().registers(role).r[2], 0x1234abcd);
        future(&m, role, &mut digest);
        let bytes = m.encode_frontend_state().unwrap();
        let mut other = fixture::fresh_active();
        let before = other.clone();
        assert!(other.decode_frontend_state(&bytes).is_err());
        assert_eq!(other, before);
    }
    let receipt = digest
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    #[cfg(not(target_arch = "wasm32"))]
    println!("X32_449_PALETTE={receipt}");
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_test::console_log!("X32_449_PALETTE={receipt}");
}
