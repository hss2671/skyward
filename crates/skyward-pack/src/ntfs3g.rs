//! The optional static NTFS reader and its corresponding source.

use anyhow::{Context, Result, ensure};
use skyward_bootimg::Ramdisk;
use std::path::Path;

const BINARY: &[u8] = include_bytes!("../assets/ntfs3g/ntfs-3g");
const LICENSE: &[u8] = include_bytes!("../assets/ntfs3g/COPYING");
const SOURCE: &[u8] = include_bytes!("../assets/ntfs3g/source.tar.gz");

pub fn install_selected(rd: &mut Ramdisk, enabled: bool, bundle: Option<&Path>) -> Result<()> {
    if let Some(bundle) = bundle {
        let read = |name: &str| {
            let path = bundle.join(name);
            std::fs::read(&path).with_context(|| format!("read NTFS-3G bundle {}", path.display()))
        };
        install(
            rd,
            &read("ntfs-3g")?,
            &read("COPYING")?,
            &read("source.tar.gz")?,
        )
    } else if enabled {
        install(rd, BINARY, LICENSE, SOURCE)
    } else {
        Ok(())
    }
}

fn install(rd: &mut Ramdisk, binary: &[u8], license: &[u8], source: &[u8]) -> Result<()> {
    super::recovery::validate_static_program(binary, "NTFS-3G")?;
    ensure!(!license.is_empty(), "NTFS-3G requires a nonempty COPYING");
    ensure!(
        source.len() > 18 && source.starts_with(b"\x1f\x8b\x08"),
        "NTFS-3G requires a gzip source.tar.gz"
    );
    rd.add("skyward/ntfs-3g", 0o755, binary.to_vec())?;
    rd.add("skyward/ntfs3g-COPYING", 0o644, license.to_vec())?;
    rd.add("skyward/ntfs3g-source.tar.gz", 0o644, source.to_vec())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    #[test]
    fn embedded_bundle_is_the_static_reader_and_corresponding_source() {
        assert_eq!(
            hex::encode(Sha256::digest(BINARY)),
            "51b1c2d8f247501df0466883837f866e394f766b45a3e5e23e849f21e80c204f"
        );
        super::super::recovery::validate_static_program(BINARY, "bundled NTFS-3G").unwrap();
        assert!(!LICENSE.is_empty());
        assert!(SOURCE.starts_with(b"\x1f\x8b\x08"));
    }

    #[test]
    fn disabled_config_keeps_stock_ramdisk_unchanged() {
        let mut rd = Ramdisk {
            entries: Vec::new(),
        };
        install_selected(&mut rd, false, None).unwrap();
        assert!(rd.entries.is_empty());
    }

    #[test]
    fn enabled_config_adds_reader_license_and_source() {
        let mut rd = Ramdisk {
            entries: Vec::new(),
        };
        install_selected(&mut rd, true, None).unwrap();
        assert_eq!(rd.find("skyward/ntfs-3g").unwrap().data, BINARY);
        assert_eq!(rd.find("skyward/ntfs3g-COPYING").unwrap().data, LICENSE);
        assert_eq!(
            rd.find("skyward/ntfs3g-source.tar.gz").unwrap().data,
            SOURCE
        );
    }

    #[test]
    fn invalid_external_reader_does_not_partially_change_the_archive() {
        let mut rd = Ramdisk {
            entries: Vec::new(),
        };
        let error = install(&mut rd, b"not an ELF", LICENSE, SOURCE).unwrap_err();
        assert!(
            error
                .to_string()
                .contains("NTFS-3G requires an ELF64 executable")
        );
        assert!(rd.entries.is_empty());
    }
}
