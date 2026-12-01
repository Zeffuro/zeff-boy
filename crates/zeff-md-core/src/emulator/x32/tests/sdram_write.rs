use super::*;

fn fresh(enabled: bool) -> Emulator {
    let mut machine = Emulator::new_synthetic_x32_cached(
        rom(&[0x4e71, 0x60fc]),
        LoadConfig {
            region: Region::NtscUs,
            concurrent_sound: false,
        },
        model(),
    )
    .unwrap();
    if enabled {
        machine.enable_synthetic_x32_sdram_write_through().unwrap();
    }
    machine
}
pub(super) fn contract() {
    let mut digest = Sha256::new();
    crate::x32::sdram_write_contract(&mut digest);
    let mut machine = fresh(true);
    let before = machine.synthetic_x32().unwrap().clone();
    assert!(machine.enable_synthetic_x32_sdram_write_through().is_err());
    assert_eq!(machine.synthetic_x32().unwrap(), &before);
    for reset in [false, true] {
        if reset {
            machine.reset();
        }
        let bytes = machine.encode_frontend_state().unwrap();
        let mut restored = fresh(true);
        restored.decode_frontend_state(&bytes).unwrap();
        let mut wrong = fresh(false);
        let before = wrong.encode_frontend_state().unwrap();
        assert!(wrong.decode_frontend_state(&bytes).is_err());
        assert_eq!(wrong.encode_frontend_state().unwrap(), before);
        let mut original = machine.clone();
        for (i, grant) in [false, true, false, true, true, false, true, true]
            .into_iter()
            .enumerate()
        {
            assert_eq!(original.step_instruction(), restored.step_instruction());
            let role = if i & 1 == 0 {
                Processor::Master
            } else {
                Processor::Slave
            };
            assert_eq!(
                original.advance_synthetic_x32(role, grant),
                restored.advance_synthetic_x32(role, grant)
            );
            assert_eq!(
                original.encode_frontend_state().unwrap(),
                restored.encode_frontend_state().unwrap()
            );
        }
        digest.update(original.encode_frontend_state().unwrap());
    }
    let mut running = fresh(false);
    running
        .advance_synthetic_x32(Processor::Master, false)
        .unwrap();
    let before = running.synthetic_x32().unwrap().clone();
    assert!(running.enable_synthetic_x32_sdram_write_through().is_err());
    assert_eq!(running.synthetic_x32().unwrap(), &before);
    let receipt = digest
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    #[cfg(not(target_arch = "wasm32"))]
    println!("X32_446_SDRAM={receipt}");
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_test::console_log!("X32_446_SDRAM={receipt}");
}
