use super::*;

#[test]
fn system_specs_map_to_libretro_core_state() {
    let valid_extensions = crate::callbacks::VALID_EXTENSIONS
        .to_str()
        .expect("valid extensions should be UTF-8");

    for spec in System::specs() {
        for extension in spec.rom_extensions {
            if spec.system == System::Coleco {
                assert!(
                    !valid_extensions.split('|').any(|entry| entry == *extension),
                    "deferred ColecoVision extension {extension} must not be registered"
                );
                continue;
            }
            if spec.system == System::Pce && *extension != "pce" {
                continue;
            }
            assert!(
                valid_extensions.split('|').any(|entry| entry == *extension),
                "libretro valid extension list is missing {extension}"
            );

            if *extension == "fds" {
                continue;
            }

            let path = format!("matrix.{extension}");
            let state = load_matrix_state(spec.system, &path, extension).unwrap_or_else(|err| {
                panic!(
                    "libretro core should initialize {} ROM {path}: {err}",
                    spec.code
                )
            });

            assert_eq!(active_core_family(&state), spec.core_family);
            assert_eq!(
                state.video_geometry().base_width,
                expected_dimensions(spec.system, extension).0
            );
            assert_eq!(
                state.video_geometry().base_height,
                expected_dimensions(spec.system, extension).1
            );
            let expected_label = if *extension == "32x" {
                "Sega 32X"
            } else {
                expected_system_label(spec.system)
            };
            assert_eq!(state.system_label(), expected_label);
            assert_eq!(
                state.system_ram_size(),
                expected_system_ram_size(spec.system),
                "unexpected system RAM size for {}",
                spec.code
            );
        }
    }
}

#[test]
fn video_geometry_matches_registered_system_matrix() {
    for spec in System::specs() {
        for extension in spec.rom_extensions {
            if *extension == "fds"
                || spec.system == System::Coleco
                || spec.system == System::Pce && *extension != "pce"
            {
                continue;
            }

            let state = load_matrix_state(spec.system, &format!("geometry.{extension}"), extension)
                .unwrap_or_else(|err| panic!("{} geometry fixture failed: {err}", spec.code));
            let geometry = state.video_geometry();

            assert_eq!(
                (geometry.base_width, geometry.base_height),
                expected_dimensions(spec.system, extension),
                "unexpected base geometry for {}",
                spec.code
            );
            let expected_maximum = if spec.system == System::Pce {
                (640, 480)
            } else if spec.system == System::Md {
                (320, 480)
            } else {
                (256, 240)
            };
            assert_eq!(
                (geometry.max_width, geometry.max_height),
                expected_maximum,
                "unexpected maximum geometry for {}",
                spec.code
            );
            let expected_aspect = if spec.system == System::Pce {
                4.0 / 3.0
            } else {
                0.0
            };
            assert_eq!(
                geometry.aspect_ratio, expected_aspect,
                "unexpected aspect hint for {}",
                spec.code
            );
        }
    }
}

fn load_matrix_state(system: System, path: &str, extension: &str) -> anyhow::Result<CoreState> {
    let mut rom = rom_for_system(system);
    if extension == "32x" {
        rom[0x100..0x110].copy_from_slice(b"SEGA 32X        ");
        let [vector, master, slave] = zeff_firmware::X32_FIRMWARE_SIZES.map(|size| vec![0; size]);
        crate::core::md::set_test_x32_firmware(zeff_md_core::x32::Firmware::new(
            vector, master, slave,
        )?);
    }
    CoreState::from_rom(&rom, path)
}

fn expected_dimensions(system: System, extension: &str) -> (u32, u32) {
    if extension == "32x" {
        (320, 224)
    } else if system == System::Md {
        (256, 224)
    } else {
        system.spec().screen_size
    }
}
