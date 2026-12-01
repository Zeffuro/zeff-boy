use super::*;

fn boot(slave: bool, address: u32) -> Vec<u8> {
    let (mut boot, _, looping) = firmware(slave, false);
    for pair in boot[..looping as usize].as_chunks_mut::<2>().0 {
        if *pair == [0xe0, 0x0f] {
            pair.copy_from_slice(&[0xe0, 0]);
        }
    }
    let branch = 0xa000 | (((0x200_i32 - looping as i32 - 4) / 2) as u16 & 0xfff);
    boot[looping as usize..looping as usize + 2].copy_from_slice(&branch.to_be_bytes());
    for (i, word) in [0xd11f_u16, 0xe000, 0x2100, 0xaffe, 9]
        .into_iter()
        .enumerate()
    {
        boot[0x200 + i * 2..0x202 + i * 2].copy_from_slice(&word.to_be_bytes());
    }
    boot[0x280..0x284].copy_from_slice(&address.to_be_bytes());
    boot
}
fn fresh(address: u32, bank: u16) -> Emulator {
    let mut m = fixture::fresh_active_with_boot([boot(false, address), boot(true, address)]);
    guest(&mut m, 0xa1518a, ByteLanes::Both, Some(1 - bank));
    guest(&mut m, 0x8404c2, ByteLanes::Both, Some(0xabcd));
    m
}
fn hashes(m: &Emulator) -> [[u8; 32]; 2] {
    m.synthetic_x32()
        .unwrap()
        .blank_video_snapshot()
        .unwrap()
        .framebuffer_hashes
}
fn expected(seed: bool) -> [u8; 32] {
    let mut digest = Sha256::new();
    for index in 0..0x10000 {
        let word: u16 = if seed && index == 0x261 { 0xabcd } else { 0 };
        digest.update(word.to_be_bytes());
    }
    digest.finalize().into()
}
fn future(m: &Emulator, address: u32, bank: u16, role: Processor, digest: &mut Sha256) {
    let bytes = m.encode_frontend_state().unwrap();
    let mut copy = fresh(address, bank);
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
pub(super) fn contract() {
    let mut digest = Sha256::new();
    for role in [Processor::Master, Processor::Slave] {
        for normal in [0x240004c2_u32, 0x040004c2] {
            for lane in [0, 1] {
                for bank in [0, 1] {
                    let address = normal + lane;
                    let mut m = fresh(address, bank);
                    let before = hashes(&m);
                    assert_eq!(before[usize::from(bank)], expected(true));
                    assert_eq!(before[usize::from(1 - bank)], expected(false));
                    let mut found = false;
                    for _ in 0..200 {
                        if let Step::Waiting { request, .. } = service(&mut m, role, false)
                            && request.address == address
                            && request.width == Width::Byte
                            && request.write == Some(0)
                        {
                            found = true;
                            break;
                        }
                        service(&mut m, role, true);
                    }
                    assert!(found);
                    assert_eq!(hashes(&m), before);
                    future(&m, address, bank, role, &mut digest);
                    assert!(matches!(service(&mut m, role, false), Step::Waiting { .. }));
                    assert_eq!(hashes(&m), before);
                    assert!(matches!(
                        service(&mut m, role, true),
                        Step::Instruction { opcode: 0x2100, .. }
                    ));
                    assert_eq!(hashes(&m), before);
                    future(&m, address, bank, role, &mut digest);
                }
            }
        }
    }
    let receipt = digest
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    #[cfg(not(target_arch = "wasm32"))]
    println!("X32_450_FRAME_BYTE={receipt}");
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_test::console_log!("X32_450_FRAME_BYTE={receipt}");
}
