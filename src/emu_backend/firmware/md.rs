use super::{ResolvedFirmwareBytes, resolve_from_inventory};

pub(crate) fn resolve_x32_with_manifests(
    inventory: Option<&zeff_firmware::FirmwareInventory>,
    firmware_roots: &[std::path::PathBuf],
) -> anyhow::Result<[ResolvedFirmwareBytes; 3]> {
    let plan = zeff_firmware::firmware_plan_for_32x();
    let resolve_role = |role: usize| {
        let id = zeff_firmware::X32_FIRMWARE_IDS[role];
        let name = zeff_firmware::X32_FIRMWARE_FILENAMES[role];
        if let Some(resolved) = resolve_from_inventory(id, &plan, inventory) {
            return Ok(resolved);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(resolved) = resolve_x32_in_roots(role, &plan, firmware_roots)? {
            return Ok(resolved);
        }
        #[cfg(target_arch = "wasm32")]
        let _ = firmware_roots;
        anyhow::bail!(
            "Sega 32X requires recognized {name} firmware ({id}). Import it in Settings > Firmware or set the Firmware directory."
        )
    };
    Ok([resolve_role(0)?, resolve_role(1)?, resolve_role(2)?])
}

#[cfg(not(target_arch = "wasm32"))]
fn resolve_x32_in_roots(
    role: usize,
    plan: &[zeff_firmware::FirmwareRequest],
    roots: &[std::path::PathBuf],
) -> anyhow::Result<Option<ResolvedFirmwareBytes>> {
    use anyhow::Context as _;
    use std::io::Read as _;

    let id = zeff_firmware::X32_FIRMWARE_IDS[role];
    let name = zeff_firmware::X32_FIRMWARE_FILENAMES[role];
    let size = zeff_firmware::X32_FIRMWARE_SIZES[role];
    let mut inventory = zeff_firmware::FirmwareInventory::new();
    for root in roots {
        let path = root.join(name);
        let file = match std::fs::File::open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error).with_context(|| format!("Open '{}'", path.display())),
        };
        let mut bytes = Vec::new();
        file.take(size as u64 + 1)
            .read_to_end(&mut bytes)
            .with_context(|| format!("Read '{}'", path.display()))?;
        if bytes.len() != size {
            continue;
        }
        inventory.add(zeff_firmware::FirmwareInventoryEntry::from_bytes(
            bytes,
            Some(name.to_owned()),
            zeff_firmware::catalog_specs(),
        ));
        if let Some(resolved) = resolve_from_inventory(id, plan, Some(&inventory)) {
            return Ok(Some(resolved));
        }
    }
    Ok(None)
}

pub(crate) fn resolve_md_tmss_with_manifest(
    inventory: Option<&zeff_firmware::FirmwareInventory>,
    firmware_roots: &[std::path::PathBuf],
    content_path: Option<&std::path::Path>,
) -> anyhow::Result<ResolvedFirmwareBytes> {
    const ID: &str = "sega.md.tmss";
    let plan = zeff_firmware::firmware_plan_for_mega_drive_tmss(true);
    if let Some(resolved) = resolve_from_inventory(ID, &plan, inventory) {
        return Ok(resolved);
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let (resolved, dirs, candidates) =
            super::find_external_firmware(ID, &plan, firmware_roots, content_path)?;
        if let Some(resolved) = resolved {
            return Ok(resolved);
        }
        anyhow::bail!(
            "Mega Drive TMSS is enabled, but no recognized 2048-byte bios_MD.bin was found. Set Settings > Firmware > Firmware directory or import the boot ROM. Searched: {}. {}",
            super::searched_firmware_dirs(&dirs),
            candidates.join(" ")
        )
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (firmware_roots, content_path);
        anyhow::bail!(
            "Mega Drive TMSS is enabled, but no recognized 2048-byte bios_MD.bin was found. Import the boot ROM in Settings > Firmware."
        )
    }
}

pub(crate) fn resolve_md_svp_with_manifest(
    inventory: Option<&zeff_firmware::FirmwareInventory>,
    firmware_roots: &[std::path::PathBuf],
    content_path: Option<&std::path::Path>,
) -> anyhow::Result<ResolvedFirmwareBytes> {
    const ID: &str = "sega.md.svp.irom";
    let plan = [zeff_firmware::FirmwareRequest::new(
        ID,
        zeff_firmware::RequirementLevel::Required,
        zeff_firmware::FallbackKind::None,
        zeff_firmware::FirmwareDependency::RuntimeMapped,
    )
    .with_model("svp")];
    if let Some(resolved) = resolve_from_inventory(ID, &plan, inventory) {
        return Ok(resolved);
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let (resolved, dirs, candidates) =
            super::find_external_firmware(ID, &plan, firmware_roots, content_path)?;
        if let Some(resolved) = resolved {
            return Ok(resolved);
        }
        anyhow::bail!(
            "Functional SVP requires a recognized 2048-byte svp.bin. Set Settings > Firmware > Firmware directory or import the internal ROM. Searched: {}. {}",
            super::searched_firmware_dirs(&dirs),
            candidates.join(" ")
        )
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (firmware_roots, content_path);
        anyhow::bail!(
            "Functional SVP requires a recognized 2048-byte svp.bin. Import the internal ROM in Settings > Firmware."
        )
    }
}
