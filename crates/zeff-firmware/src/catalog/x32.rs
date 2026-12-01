use super::*;
use crate::sha256_hex;

pub const X32_FIRMWARE_IDS: [&str; 3] = ["sega.32x.vector", "sega.32x.master", "sega.32x.slave"];
pub const X32_FIRMWARE_FILENAMES: [&str; 3] =
    ["32X_G_BIOS.BIN", "32X_M_BIOS.BIN", "32X_S_BIOS.BIN"];
pub const X32_FIRMWARE_SIZES: [usize; 3] = [256, 2048, 1024];

const X32_SHA256: [&str; 3] = [
    "a2d6b6e1544467e27d404634de6e6b0a54ed4b3babb6b71739a260e1be04ebfc",
    "4c6128229bd24dae5f11d3f569ca592665f141bef26cef937e2ce4d9b548cc3b",
    "7bde4245ce00c51a23a1ce73a881752e7b14dc12416e175352a3807338e04745",
];

const fn part(
    index: usize,
    display_name: &'static str,
    variants: &'static [FirmwareVariantSpec],
) -> FirmwareSpec {
    FirmwareSpec {
        id: X32_FIRMWARE_IDS[index],
        display_name,
        system: "Sega 32X",
        purpose: "Cartridge startup",
        variants,
    }
}

const fn boot_variant(
    index: usize,
    id: &'static str,
    display_name: &'static str,
    filenames: &'static [&'static str],
) -> FirmwareVariantSpec {
    FirmwareVariantSpec {
        id,
        display_name,
        region: "any",
        model: Some("32x"),
        filenames,
        size: SizeRule::Exact(X32_FIRMWARE_SIZES[index] as u64),
        hashes: KnownHashes {
            md5: None,
            sha1: None,
            sha256: Some(X32_SHA256[index]),
        },
    }
}

pub(super) const VECTOR: FirmwareSpec = part(
    0,
    "32X 68000 vector ROM",
    &[boot_variant(
        0,
        "sega.32x.vector.retail",
        "32X 68000 vector ROM",
        &[X32_FIRMWARE_FILENAMES[0]],
    )],
);
pub(super) const MASTER: FirmwareSpec = part(
    1,
    "32X master SH-2 boot ROM",
    &[boot_variant(
        1,
        "sega.32x.master.retail",
        "32X master SH-2 boot ROM",
        &[X32_FIRMWARE_FILENAMES[1]],
    )],
);
pub(super) const SLAVE: FirmwareSpec = part(
    2,
    "32X slave SH-2 boot ROM",
    &[boot_variant(
        2,
        "sega.32x.slave.retail",
        "32X slave SH-2 boot ROM",
        &[X32_FIRMWARE_FILENAMES[2]],
    )],
);

pub fn firmware_plan_for_32x() -> Vec<FirmwareRequest> {
    X32_FIRMWARE_IDS
        .into_iter()
        .map(|id| {
            FirmwareRequest::new(
                id,
                RequirementLevel::Required,
                FallbackKind::None,
                FirmwareDependency::RuntimeMapped,
            )
        })
        .collect()
}

pub fn matches_32x_firmware(index: usize, bytes: &[u8]) -> bool {
    X32_FIRMWARE_SIZES.get(index) == Some(&bytes.len()) && sha256_hex(bytes) == X32_SHA256[index]
}
