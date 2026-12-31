use anyhow::{Context, Result, bail, ensure};
use clap::{Parser, Subcommand};
use sha2::{Digest, Sha256};
use skyward_config::ramdisk as paths;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

mod avb;
mod awk;
mod described;
mod fastboot;
mod ntfs3g;
mod recovery;
mod rpmb;

use skyward_bootimg::{BootImage, Format, Ramdisk};

/// Builds Skyward recovery images from a device's own stock images.
#[derive(Parser)]
#[command(name = "skyward-pack")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
#[allow(
    clippy::large_enum_variant,
    reason = "one command is parsed once; boxing paths adds no useful benefit"
)]
enum Cmd {
    /// Print an image's header and the files in its ramdisk.
    List { image: PathBuf },
    /// Write one ramdisk file to stdout.
    Cat { image: PathBuf, path: String },
    /// Unpack and pack an image's ramdisk unchanged, to check that a rebuilt
    /// archive keeps every entry.
    Repack { image: PathBuf, out: PathBuf },
    /// Join a kernel and another image's ramdisk into one boot image.
    Boot {
        /// Image holding the kernel (the device's boot partition).
        #[arg(
            long,
            required_unless_present = "kernel_payload",
            conflicts_with = "kernel_payload"
        )]
        kernel: Option<PathBuf>,
        /// Raw kernel payload, such as an Image.gz-dtb file.
        #[arg(long, required_unless_present = "kernel", conflicts_with = "kernel")]
        kernel_payload: Option<PathBuf>,
        /// Image holding the ramdisk.
        #[arg(long)]
        ramdisk: PathBuf,
        /// Copy only OS version/security-patch metadata from this image.
        /// The kernel and ramdisk still come from --kernel and --ramdisk.
        #[arg(long)]
        boot_header_source: Option<PathBuf>,
        #[arg(long)]
        out: PathBuf,
    },
    /// Add the Note 3 WLAN helpers and the matching module to a reusable base.
    JasonWlanBase {
        /// Original Note 3 recovery base with the matching legacy kernel.
        #[arg(long)]
        stock: PathBuf,
        /// Image.gz-dtb from the build that supplied the WLAN module.
        #[arg(long)]
        kernel_payload: PathBuf,
        /// Directory containing the local static WLAN helpers.
        #[arg(long)]
        tools: PathBuf,
        /// Directory containing wlan.ko and modules.dep.
        #[arg(long, required_unless_present = "compact_module", conflicts_with = "compact_module")]
        modules: Option<PathBuf>,
        /// The matching wlan.ko compressed in LZMA-alone format for on-demand loading.
        #[arg(long)]
        compact_module: Option<PathBuf>,
        #[arg(long)]
        out: PathBuf,
    },
    /// Build a Skyward recovery image on top of the device's stock recovery:
    /// its init, SELinux policy and libraries stay; adbd may be explicitly
    /// replaced with --adbd. The recovery
    /// service becomes Skyward. Modern stock keeps its partition size and
    /// gets an unsigned AVB footer; legacy stock is rebuilt without a footer.
    Recovery {
        /// The device's stock recovery image: the whole partition, as the
        /// phone or a full update package holds it. Modern images need their
        /// AVB footer; legacy v0-v2 images may have no footer.
        #[arg(long)]
        stock: PathBuf,
        /// Actual recovery partition capacity in bytes, when known from
        /// the device. Checks that legacy output fits; never inferred from
        /// the size of a signed input file.
        #[arg(long)]
        partition_size: Option<usize>,
        /// Copy only OS version/security-patch metadata from a boot image of the target ROM.
        /// The stock image's kernel, ramdisk and all other header fields are kept.
        #[arg(long)]
        boot_header_source: Option<PathBuf>,
        /// Replace the stock recovery kernel payload (for example Image.gz-dtb), preserving its ramdisk and header.
        #[arg(long)]
        kernel: Option<PathBuf>,
        /// Skyward built for the device (aarch64-linux-android).
        #[arg(long)]
        binary: PathBuf,
        /// The first program of a system installed beside the installed
        /// one, skyward-system-init built for the device and linked
        /// statically.
        #[arg(long)]
        system_init: PathBuf,
        /// A directory with local kernel modules and their modules.dep.
        /// Install them into /lib/modules for the vendor_boot module source.
        #[arg(long)]
        ramdisk_modules: Option<PathBuf>,
        /// Local, static QRTR and supplicant programs for the Note 3 WLAN overlay.
        /// Optional when the stock ramdisk already contains both helpers.
        #[arg(long)]
        jason_wlan_tools: Option<PathBuf>,
        /// Compact Note 3 WLAN image: stage this single LZMA-compressed module
        /// only on demand and omit the replaced stock recovery's artwork.
        #[arg(long, requires = "jason_wlan_tools", conflicts_with = "ramdisk_modules")]
        jason_wlan_compact_module: Option<PathBuf>,
        /// Override the bundled NTFS reader with a directory containing
        /// ntfs-3g, COPYING and source.tar.gz. Without this option,
        /// recovery.ntfs3g selects the bundled reader.
        #[arg(long)]
        ntfs3g: Option<PathBuf>,
        /// Override the bundled AWK with a static arm64 bundle (awk, LICENSE,
        /// VERSION). Without this option, recovery.awk selects the bundled tool.
        #[arg(long)]
        awk: Option<PathBuf>,
        /// A local static AArch64 shell to install as /system/bin/sh when
        /// stock recovery has no usable shell. No binary is downloaded.
        #[arg(long)]
        shell: Option<PathBuf>,
        /// 导入本地静态 ARM64 adbd，替换 stock init 的现有服务程序。
        /// 免密钥需要从可信源码构建的 no-auth 实现；ELF 校验不能证明其认证行为。
        #[arg(long)]
        adbd: Option<PathBuf>,
        /// Trust this computer's adbkey.pub in recovery, including stock
        /// adbd builds that always require authentication.
        #[arg(long)]
        adb_key: Option<PathBuf>,
        /// The device configuration, devices/<codename>.toml.
        #[arg(long)]
        config: PathBuf,
        /// The UI typeface.
        #[arg(long)]
        font: PathBuf,
        /// The terminal's monospaced typeface.
        #[arg(long)]
        mono: PathBuf,
        /// The monospaced typeface's licence, which goes with it.
        #[arg(long)]
        mono_license: PathBuf,
        /// Assemble in memory with stock properties and ADB authentication,
        /// check room for signing, and report the result without writing an image.
        #[arg(long, conflicts_with_all = ["out", "adbd", "adb_key"])]
        check: bool,
        /// Output a temporary boot payload for an already unlocked bootloader
        /// that supports fastboot boot. Keep stock properties and ADB authentication;
        /// --adb-key can add this computer's public key to the trusted host list.
        #[arg(long, conflicts_with_all = ["check", "out", "adbd"])]
        test_boot_out: Option<PathBuf>,
        /// Read the installed ROM's version properties during a temporary boot.
        /// Keep the stock ADB, OTA and other security properties.
        #[arg(long, requires = "test_boot_out")]
        test_installed_version: bool,
        /// Mount a separate tmpfs for /skyward/run before recovery starts.
        /// For non-A/B stock policy that permits recovery to write tmpfs.
        #[arg(long)]
        runtime_tmpfs: bool,
        /// Where to write the partition image.
        #[arg(long, required_unless_present_any = ["check", "test_boot_out"])]
        out: Option<PathBuf>,
    },
    /// Print the stock build a device's recovery is made on, as lines of
    /// name=value: its version, where its full update package is, and the
    /// SHA-256 of the recovery partition in that package. Given somewhere
    /// to write it, also take that partition out of the package on its
    /// server, reading only what the partition takes, and write it there
    /// once its SHA-256 is that one.
    Stock {
        /// The device configuration, devices/<codename>.toml.
        #[arg(long)]
        config: PathBuf,
        /// Where to write the stock recovery image.
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Take what a device's own partitions say of the programs they carry
    /// out of its stock build's full update package on its server: the
    /// init scripts, the service descriptions, the accounts and the build
    /// properties of each partition that carries such programs, written
    /// under `out` as the partition and then the path in it. Only the
    /// parts of the package that hold these files are downloaded, each
    /// checked against the package's own sum of it.
    Described {
        /// The device configuration, devices/<codename>.toml.
        #[arg(long)]
        config: PathBuf,
        /// A partition to take them out of; vendor, odm and system_ext
        /// when none is named.
        #[arg(long = "partition")]
        partitions: Vec<String>,
        /// The folder to write the files under, which is not there yet.
        #[arg(long)]
        out: PathBuf,
    },
}

/// Add local modules without replacing any files carried by the stock ramdisk.
fn install_ramdisk_modules(rd: &mut Ramdisk, dir: &Path) -> Result<()> {
    let dep = dir.join("modules.dep");
    let text = std::fs::read_to_string(&dep).with_context(|| format!("read {}", dep.display()))?;
    let valid = |name: &str| {
        name.ends_with(".ko")
            && name.len() > 3
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            && !name.starts_with('.')
    };
    let mut modules = std::collections::BTreeSet::new();
    let mut dependencies = Vec::new();
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
        let (name, names) = line
            .split_once(':')
            .context("expected module.ko: in modules.dep")?;
        ensure!(valid(name), "invalid ramdisk module name {name:?}");
        ensure!(modules.insert(name), "duplicate ramdisk module {name:?}");
        dependencies.extend(names.split_whitespace());
    }
    ensure!(!modules.is_empty(), "no entries in {}", dep.display());
    for name in dependencies {
        ensure!(
            modules.contains(name),
            "unlisted ramdisk module dependency {name:?}"
        );
    }
    for name in modules {
        let path = dir.join(name);
        let data = std::fs::read(&path).with_context(|| format!("read {}", path.display()))?;
        rd.add(&format!("lib/modules/{name}"), 0o644, data)?;
    }
    rd.add("lib/modules/modules.dep", 0o644, text.into_bytes())
}

const JASON_COMPACT_WLAN: &str = "skyward/jason-wlan.ko.lzma";

fn install_jason_wlan_tools(rd: &mut Ramdisk, tools: Option<&Path>) -> Result<()> {
    for name in ["qrtr-ns", "jason-wpa-supplicant"] {
        let at = format!("skyward/{name}");
        if let Some(tools) = tools {
            let path = tools.join(name);
            let data = std::fs::read(&path).with_context(|| format!("read {}", path.display()))?;
            recovery::validate_static_program(&data, name)?;
            rd.add(&at, 0o755, data)?;
        } else {
            let helper = rd.find(&at).with_context(|| {
                format!("the Note 3 base lacks /{at}; use a WLAN base or --jason-wlan-tools")
            })?;
            ensure!(
                helper.mode & 0o170000 == 0o100000 && helper.mode & 0o111 != 0,
                "/{at} in the Note 3 base is not an executable regular file"
            );
            recovery::validate_static_program(&helper.data, name)?;
        }
    }
    Ok(())
}

fn main() -> Result<()> {
    match Cli::parse().cmd {
        Cmd::List { image } => list(&image),
        Cmd::Cat { image, path } => {
            let rd = Ramdisk::decode(&BootImage::read(&image)?.ramdisk)?;
            let e = rd
                .find(&path)
                .with_context(|| format!("{path} is not in the ramdisk"))?;
            std::io::stdout().write_all(&e.data)?;
            Ok(())
        }
        Cmd::Repack { image, out } => {
            let mut img = BootImage::read(&image)?;
            let format = Format::of(&img.ramdisk)?;
            img.ramdisk = Ramdisk::decode(&img.ramdisk)?.encode_as(format)?;
            write(&out, &img, &img.to_bytes()?)
        }
        Cmd::Boot {
            kernel,
            kernel_payload,
            ramdisk,
            boot_header_source,
            out,
        } => {
            let mut img = BootImage::read(&ramdisk)?;
            img.kernel = if let Some(path) = kernel_payload {
                std::fs::read(&path).with_context(|| format!("read {}", path.display()))?
            } else {
                BootImage::read(kernel.as_deref().expect("clap requires a kernel source"))?.kernel
            };
            if let Some(path) = boot_header_source.as_deref() {
                let donor = BootImage::read(path)?;
                img.copy_os_version_patch_from(&donor);
                println!(
                    "copied only OS version/security-patch metadata from {}",
                    path.display()
                );
            }
            write(&out, &img, &img.to_bytes()?)
        }
        Cmd::JasonWlanBase {
            stock,
            kernel_payload,
            tools,
            modules,
            compact_module,
            out,
        } => {
            ensure!(!out.exists(), "{} already exists", out.display());
            let mut img = BootImage::read(&stock)?;
            ensure!(
                matches!(&img.header, abootimg_oxide::Header::V0(_))
                    && partition_size(&stock).is_err(),
                "expected a legacy Note 3 recovery base without an image footer"
            );
            let payload = std::fs::read(&kernel_payload)
                .with_context(|| format!("read {}", kernel_payload.display()))?;
            ensure!(
                img.kernel == payload,
                "the base kernel differs from the module's build"
            );
            let format = Format::of(&img.ramdisk)?;
            let mut rd = Ramdisk::decode(&img.ramdisk)?;
            ensure!(
                rd.find(paths::CONFIG).is_none(),
                "use the stock recovery base before adding Skyward"
            );
            install_jason_wlan_tools(&mut rd, Some(&tools))?;
            if let Some(module) = compact_module {
                let data = std::fs::read(&module)
                    .with_context(|| format!("read {}", module.display()))?;
                rd.add(JASON_COMPACT_WLAN, 0o644, data)?;
            } else if let Some(modules) = modules {
                install_ramdisk_modules(&mut rd, &modules)?;
                ensure!(
                    rd.find("lib/modules/wlan.ko").is_some(),
                    "the module directory lacks wlan.ko"
                );
            }
            img.ramdisk = rd.encode_as(format)?;
            let bytes = img.to_bytes()?;
            ensure!(
                bytes.len() <= 64 * 1024 * 1024,
                "the Note 3 base exceeds the recovery partition"
            );
            write(&out, &img, &bytes)
        }
        Cmd::Recovery {
            stock,
            partition_size: capacity,
            boot_header_source,
            kernel,
            binary,
            system_init,
            ramdisk_modules,
            jason_wlan_tools,
            jason_wlan_compact_module,
            ntfs3g,
            awk,
            shell,
            adbd,
            adb_key,
            config,
            font,
            mono,
            mono_license,
            check,
            test_boot_out,
            test_installed_version,
            runtime_tmpfs,
            out,
        } => {
            let mut img = BootImage::read(&stock)?;
            let size = match partition_size(&stock) {
                Ok(size) => Some(size),
                Err(_) if matches!(&img.header, abootimg_oxide::Header::V0(_)) => None,
                Err(e) => return Err(e),
            };
            if let (Some(footer_size), Some(capacity)) = (size, capacity) {
                ensure!(
                    footer_size == capacity,
                    "stock footer size {footer_size} differs from the supplied capacity {capacity}"
                );
            }
            let format = Format::of(&img.ramdisk)?;
            let mut rd = Ramdisk::decode(&img.ramdisk)?;
            // A stock recovery ramdisk has no third-party tree; refuse to build
            // on top of another custom recovery.
            if let Some(e) = rd
                .entries
                .iter()
                .find(|e| e.name == "FFiles" || e.name.starts_with("twres"))
            {
                anyhow::bail!(
                    "{} holds {}, which is not a stock recovery",
                    stock.display(),
                    e.name
                );
            }
            let read =
                |p: &PathBuf| std::fs::read(p).with_context(|| format!("read {}", p.display()));
            let cfg = skyward_config::DeviceConfig::load(&config)?;
            let partition = cfg.stock.as_ref().map(|s| s.partition.as_str()).unwrap_or("recovery").to_string();
            if let Some(path) = boot_header_source.as_deref() {
                let donor = BootImage::read(path)?;
                img.copy_os_version_patch_from(&donor);
                println!(
                    "copied only OS version/security-patch metadata from {}",
                    path.display()
                );
            }
            let mut kernel_changed = false;
            if let Some(path) = kernel.as_deref() {
                let payload = read(&path.to_path_buf())?;
                kernel_changed = img.kernel != payload;
                img.kernel = payload;
                println!("replaced recovery kernel payload from {}", path.display());
            }
            let format = match cfg.recovery.ramdisk_compression {
                None => format,
                Some(skyward_config::RamdiskCompression::Gzip) => Format::Gzip,
                Some(skyward_config::RamdiskCompression::Lz4) => Format::Lz4,
                Some(skyward_config::RamdiskCompression::Lzma) => Format::Lzma,
            };
            if let Some(version) = &cfg.recovery.legacy_version {
                let abootimg_oxide::Header::V0(header) = &mut img.header else {
                    anyhow::bail!("legacy_version requires a v0-v2 recovery image");
                };
                header.osversionpatch = abootimg_oxide::OsVersionPatch(version.encoded()?);
            }
            if cfg.recovery.ramdisk_libraries_first || cfg.recovery.ramdisk_libraries_only {
                let path = "system/etc/ld.config.txt";
                let entry = rd
                    .find(path)
                    .context("ramdisk_libraries_first requires system/etc/ld.config.txt")?;
                let text = std::str::from_utf8(&entry.data).context("ld.config.txt is not text")?;
                let fixed = if cfg.recovery.ramdisk_libraries_only {
                    ramdisk_libraries_only(text)?
                } else {
                    ramdisk_libraries_first(text)?
                };
                rd.replace(path, fixed.into_bytes())?;
            }
            recovery::install(&mut rd, read(&binary)?)?;
            recovery::install_shell(&mut rd, shell.map(|path| read(&path)).transpose()?)?;
            awk::install_selected(&mut rd, cfg.recovery.awk, awk.as_deref())?;
            rpmb::install_selected(&mut rd, cfg.recovery.legacy_rpmb_compat)?;
            if let Some(path) = adbd {
                let data = read(&path)?;
                let digest = Sha256::digest(&data);
                let target = recovery::install_adbd(&mut rd, data)?;
                println!(
                    "adbd: {} -> /{target}, SHA-256 {digest:x}；认证行为仍需源码核验与真机验证",
                    path.display()
                );
            }
            if let Some(key) = adb_key {
                recovery::trust_adb_key(&mut rd, &read(&key)?)?;
            }
            rd.add(paths::SYSTEM_INIT, 0o755, read(&system_init)?)?;
            if let Some(dir) = ramdisk_modules {
                ensure!(
                    cfg.modules.sources.iter().any(|s| s == "vendor_boot"),
                    "--ramdisk-modules requires vendor_boot in modules.sources"
                );
                install_ramdisk_modules(&mut rd, &dir)?;
            }
            if let Some(wlan) = cfg.wlan.as_ref().filter(|w| {
                matches!(cfg.device.codename.as_str(), "jason" | "wayne")
                    && w.supplicant == "/skyward/jason-wpa-supplicant"
            }) {
                ensure!(wlan.loader.is_none(), "the local WLAN helper is static");
                install_jason_wlan_tools(&mut rd, jason_wlan_tools.as_deref())?;
                let inherited_compact = rd.find(JASON_COMPACT_WLAN).is_some();
                if jason_wlan_tools.is_none() || inherited_compact {
                    ensure!(
                        !kernel_changed,
                        "rebuild the Note 3 WLAN base for the replacement kernel"
                    );
                }
                if let Some(module) = jason_wlan_compact_module {
                    rd.add(JASON_COMPACT_WLAN, 0o644, read(&module)?)?;
                }
                if rd.find(JASON_COMPACT_WLAN).is_some() {
                    ensure!(
                        wlan.qcom_remote_storage_zram && wlan.modules == ["wlan"],
                        "the compact Jason overlay requires a single wlan module"
                    );
                    // Skyward has its own UI. Keep all stock init, configuration,
                    // binaries and libraries; omit only the replaced UI's images.
                    rd.entries.retain(|e| !e.name.starts_with("res/images/"));
                } else if jason_wlan_tools.is_none() {
                    ensure!(
                        cfg.modules.sources.iter().any(|s| s == "vendor_boot")
                            && rd.find("lib/modules/wlan.ko").is_some()
                            && rd.find("lib/modules/modules.dep").is_some(),
                        "the Note 3 WLAN base requires wlan.ko, modules.dep and the vendor_boot module source"
                    );
                }
            } else {
                ensure!(jason_wlan_tools.is_none(), "--jason-wlan-tools requires the Jason/Wayne WLAN overlay");
            }
            ntfs3g::install_selected(&mut rd, cfg.recovery.ntfs3g, ntfs3g.as_deref())?;
            rd.add(paths::CONFIG, 0o644, read(&config)?)?;
            if !cfg.fstab.is_empty() {
                let text: String = cfg
                    .fstab
                    .iter()
                    .map(|line| format!("{}\n", line.text()))
                    .collect();
                rd.add(paths::FSTAB, 0o644, text.into_bytes())?;
            }
            rd.add(paths::FONT, 0o644, read(&font)?)?;
            rd.add(paths::MONO, 0o644, read(&mono)?)?;
            rd.add(paths::MONO_LICENSE, 0o644, read(&mono_license)?)?;
            // A stock ramdisk may run logd without any scheduling profiles,
            // and logd stops as soon as it cannot find the one it asks for.
            if rd.find(paths::TASK_PROFILES).is_none() {
                rd.add(paths::TASK_PROFILES, 0o644, TASK_PROFILES.to_vec())?;
            }
            // Legacy init also scans /system/etc/init. Keep its explicitly
            // imported file at the ramdisk root so actions are parsed once.
            let mtp_rc = if cfg.device.ab {
                paths::MTP_RC
            } else {
                "skyward-mtp.rc"
            };
            rd.add(mtp_rc, 0o644, MTP_RC.to_vec())?;
            if runtime_tmpfs {
                ensure!(
                    !cfg.device.ab,
                    "--runtime-tmpfs requires a non-A/B recovery"
                );
                // Its directory lives outside /tmp, which legacy install scripts can clear.
                // Stock recovery policy already permits writing tmpfs, unlike rootfs.
                const RUNTIME_RC: &str = "skyward-runtime.rc";
                rd.add(RUNTIME_RC, 0o644, include_bytes!("runtime.rc").to_vec())?;
                recovery::import_legacy_rc(&mut rd, RUNTIME_RC)?;
            }
            if !cfg.device.ab {
                recovery::import_legacy_rc(&mut rd, mtp_rc)?;
                // Older vendor rules bind their kernel MTP function before
                // Skyward has supplied FunctionFS descriptors. Keep their
                // plain ADB setup, but let Skyward own the combined port.
                for entry in &mut rd.entries {
                    if entry.name.ends_with(".rc")
                        && !entry.is_dir()
                        && let Ok(text) = std::str::from_utf8(&entry.data)
                    {
                        let changed = legacy_rc(&entry.name, text);
                        if changed != text {
                            entry.data = changed.into_bytes();
                        }
                    }
                }
            }
            fastboot::configure(&mut rd, cfg.recovery.fastbootd)?;
            // Remove stock assignments before setting recovery properties:
            // legacy init may publish read-only properties as it parses them.
            // Stock user-build adbd may still enforce authentication; adb_keys
            // provides explicit host authorization in that case.
            // update_engine refuses a package built before the recovery
            // itself unless both of the last two are set. Skyward checks
            // writes the recovery-specific device properties.
            let stock_props = rd
                .find(paths::PROP_DEFAULT)
                .with_context(|| format!("{} is not in the ramdisk", paths::PROP_DEFAULT))?
                .data
                .clone();
            let keep_stock = check
                || test_boot_out.is_some()
                || cfg.recovery.preserve_stock_properties;
            if test_installed_version {
                rd.replace(paths::PROP_DEFAULT, without(&stock_props, &BUILD_VERSION))?;
            } else if !keep_stock {
                let mut props = recovery_props(&stock_props);
                if let Some(version) = &cfg.recovery.legacy_version {
                    props.extend_from_slice(format!("ro.build.version.release={}\nro.build.version.security_patch={}\n", version.release, version.security_patch).as_bytes());
                }
                rd.replace(paths::PROP_DEFAULT, props)?;
            }
            img.ramdisk = rd.encode_as(format)?;
            let bytes = img.to_bytes()?;
            if check {
                // Reserve avbtool's maximum 64 KiB vbmeta and 4 KiB footer area
                // for an AVB partition. This stage does not create a footer.
                let reserved = if size.is_some() { 68 * 1024 } else { 0 };
                let capacity = capacity
                    .or(size)
                    .context("--check needs a known recovery partition size")?;
                let available = capacity
                    .checked_sub(reserved)
                    .context("recovery partition is too small for AVB metadata")?;
                ensure!(
                    bytes.len() <= available,
                    "rebuilt recovery is {} bytes; only {available} bytes are available before signing",
                    bytes.len()
                );
                println!(
                    "preflight: {} byte payload, {available} bytes available before signing; stock properties retained",
                    bytes.len()
                );
                println!("payload SHA-256: {:x}", Sha256::digest(&bytes));
                return Ok(());
            }
            if let Some(path) = test_boot_out {
                ensure!(
                    matches!(&img.header, abootimg_oxide::Header::V0(_)),
                    "--test-boot-out supports only legacy boot headers (v0–v2)"
                );
                let capacity = capacity
                    .or(size)
                    .context("--test-boot-out needs a known recovery partition size")?;
                ensure!(
                    bytes.len() <= capacity,
                    "temporary boot payload is {} bytes, exceeding the {capacity}-byte partition",
                    bytes.len()
                );
                return write(&path, &img, &bytes);
            }
            let bytes = if let Some(size) = size.filter(|_| !cfg.recovery.no_avb) {
                let rollback_index =
                    avb::stock_rollback_index(&read(&stock)?).with_context(|| {
                        format!(
                            "{} has no vbmeta image the rollback index is read of",
                            stock.display()
                        )
                    })?;
                avb::footed(
                    &bytes,
                    &partition,
                    size,
                    &Sha256::digest(&bytes),
                    rollback_index,
                )?
            } else {
                bytes
            };
            if let Some(capacity) = capacity {
                ensure!(
                    bytes.len() <= capacity,
                    "rebuilt recovery is {} bytes, exceeding the {capacity}-byte partition; use a smaller font or reduce the recovery payload",
                    bytes.len()
                );
            }
            write(&out.context("missing recovery output path")?, &img, &bytes)
        }
        Cmd::Stock { config, out } => {
            let cfg = skyward_config::DeviceConfig::load(&config)?;
            let stock = cfg
                .stock
                .with_context(|| format!("{} names no stock build", config.display()))?;
            println!("version={}\nrecovery={}\npartition={}", stock.version, stock.recovery, stock.partition);
            if let Some(package) = &stock.package {
                println!("package={package}");
            }
            if let Some(image) = &stock.image {
                println!("image={image}");
            }
            if let Some(kernel) = &cfg.kernel {
                println!("kernel={}\nkernel_sha256={}", kernel.url, kernel.sha256);
            }
            match out {
                Some(out) => take_stock_recovery(&stock, &out),
                None => Ok(()),
            }
        }
        Cmd::Described {
            config,
            partitions,
            out,
        } => {
            let stock = skyward_config::DeviceConfig::load(&config)?
                .stock
                .with_context(|| format!("{} names no stock build", config.display()))?;
            let partitions = if partitions.is_empty() {
                skyward_programs::phone::PARTITIONS
                    .map(str::to_string)
                    .to_vec()
            } else {
                partitions
            };
            let package = stock.package.as_deref().with_context(|| {
                format!("{} serves its stock image on its own, not in a package", config.display())
            })?;
            described::take(package, &partitions, &out)
        }
    }
}

/// Take the recovery partition out of the stock build's full update package
/// on its server, reading only what that partition takes of it, and write it
/// to `out` once its SHA-256 is the one the configuration names.
fn take_stock_recovery(stock: &skyward_config::Stock, out: &Path) -> Result<()> {
    let Some(package) = &stock.package else {
        bail!(
            "the {} is served on its own at {}; take it from there and give it whole",
            stock.partition,
            stock.image.as_deref().unwrap_or_default()
        );
    };
    let partition = stock.partition.as_str();
    let parent = out
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    std::fs::create_dir_all(parent).with_context(|| format!("make {}", parent.display()))?;
    // Taken out beside where it goes, so it is moved there whole.
    let work = tempfile::Builder::new()
        .prefix(".stock")
        .tempdir_in(parent)
        .with_context(|| format!("make a folder in {}", parent.display()))?;
    let payload = unpayload::Payload::open_url(package)
        .with_context(|| format!("open {package}"))?;
    let options = unpayload::ExtractOptions {
        output_dir: work.path().to_path_buf(),
        partitions: vec![partition.into()],
        ..Default::default()
    };
    let report = |event: unpayload::Event<'_>| match event {
        unpayload::Event::Started { partitions } => {
            for (name, bytes) in partitions {
                println!("taking {name} out of the package: {bytes} bytes");
            }
        }
        unpayload::Event::Extracted(image) => {
            println!("took {} out: {} bytes", image.partition, image.size)
        }
        unpayload::Event::Progress { .. } => {}
    };
    let taken = payload
        .extract(&options, &report)
        .with_context(|| format!("take {partition} out of {package}"))?;
    let image = taken
        .iter()
        .find(|i| i.partition == partition)
        .with_context(|| format!("{package} holds no {partition} partition"))?;
    let sum = hex::encode(
        image
            .sha256
            .as_deref()
            .context("the package's own sum of the image was not checked")?,
    );
    ensure!(
        sum == stock.recovery,
        "the {partition} partition in {package} has the SHA-256 {sum}, where the configuration names {}",
        stock.recovery
    );
    std::fs::rename(&image.path, out)
        .with_context(|| format!("move {} to {}", image.path.display(), out.display()))?;
    println!(
        "wrote {} ({} bytes), its SHA-256 the one the configuration names",
        out.display(),
        image.size
    );
    Ok(())
}

/// The size of the partition `stock` fills: all of it, as the phone and a
/// full update package hold it, which its AVB footer ends.
fn partition_size(stock: &Path) -> Result<usize> {
    let mut file = File::open(stock).with_context(|| format!("open {}", stock.display()))?;
    let size = file
        .metadata()
        .with_context(|| format!("stat {}", stock.display()))?
        .len();
    let mut magic = [0u8; 4];
    if size >= 64 {
        file.seek(SeekFrom::Start(size - 64))
            .with_context(|| format!("seek in {}", stock.display()))?;
        file.read_exact(&mut magic)
            .with_context(|| format!("read {}", stock.display()))?;
    }
    ensure!(
        &magic == b"AVBf",
        "{} does not end in an AVB footer; give the whole recovery partition, as the phone or a full update package holds it",
        stock.display()
    );
    Ok(usize::try_from(size)?)
}

/// What a recovery image says about the build it is: the version and patch
/// levels of its own ramdisk's system and vendor partition, which are older
/// than those installed beside it whenever the phone has taken an update.
/// The phone's secure services read these to tell the secure world which
/// build is running, and keys the installed system made are refused when
/// they say the wrong one, so they are left out here for the recovery to
/// fill in from the installed system once it has that mounted.
const BUILD_VERSION: [&str; 3] = [
    "ro.build.version.release",
    "ro.build.version.security_patch",
    "ro.vendor.build.security_patch",
];

/// The scheduling profiles a recovery's programs look up by name. A
/// recovery's cgroup setup mounts no controllers, so of all a system's
/// profiles do, only the timer slack applies here.
const TASK_PROFILES: &[u8] = include_bytes!("task_profiles.json");

/// The init rules that give the USB port file transfer, beside adb or
/// alone, which a stock recovery does not offer.
const MTP_RC: &[u8] = include_bytes!("mtp.rc");

/// A property file without the lines that set any of `names`.
fn recovery_props(stock: &[u8]) -> Vec<u8> {
    let props = without(stock, &BUILD_VERSION);
    let mut props = without(
        &props,
        &[
            "ro.secure",
            "ro.adb.secure",
            "ro.debuggable",
            "ro.ota.allow_downgrade",
        ],
    );
    props.extend_from_slice(
        b"\nro.secure=0\nro.adb.secure=0\nro.debuggable=1\nro.ota.allow_downgrade=true\n",
    );
    props
}

fn without(props: &[u8], names: &[&str]) -> Vec<u8> {
    let mut out = Vec::with_capacity(props.len());
    for line in props.split_inclusive(|b| *b == b'\n') {
        let key = line.split(|b| *b == b'=').next().unwrap_or_default();
        if !names.iter().any(|n| n.as_bytes() == key) {
            out.extend_from_slice(line);
        }
    }
    out
}

/// Reorder only the default search path of the named recovery namespace.
/// Keep namespace links, vendor rules and every other section untouched.
fn ramdisk_libraries_only(text: &str) -> Result<String> {
    let reordered = ramdisk_libraries_first(text)?;
    let mut recovery = false;
    Ok(reordered
        .split_inclusive('\n')
        .filter(|line| {
            let trimmed = line.trim();
            if trimmed.starts_with('[') && trimmed.ends_with(']') {
                recovery = trimmed == "[recovery]";
            }
            !(recovery
                && trimmed
                    .strip_prefix("namespace.default.search.paths")
                    .is_some_and(|rest| rest.trim_start().starts_with("+=")))
        })
        .collect())
}

fn ramdisk_libraries_first(text: &str) -> Result<String> {
    const KEY: &str = "namespace.default.search.paths";
    const RAMDISK: &str = "/system/${LIB}";
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut recovery = false;
    let mut indices = Vec::new();
    let mut paths = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            recovery = trimmed == "[recovery]";
        }
        if !recovery {
            continue;
        }
        let Some((key, value)) = trimmed.split_once('=') else {
            continue;
        };
        if key.trim_end().trim_end_matches('+').trim_end() == KEY {
            indices.push(i);
            paths.extend(value.trim().split(':').map(str::to_owned));
        }
    }
    ensure!(
        paths.iter().any(|p| p == RAMDISK),
        "recovery default namespace has no {RAMDISK} search path"
    );
    paths.retain(|p| p != RAMDISK);
    paths.insert(0, RAMDISK.into());
    let first = indices[0];
    let mut out = String::new();
    for (i, line) in lines.iter().enumerate() {
        if i == first {
            for (j, path) in paths.iter().enumerate() {
                let op = if j == 0 { "=" } else { "+=" };
                out.push_str(&format!("{KEY} {op} {path}\n"));
            }
        }
        if !indices.contains(&i) {
            out.push_str(line);
        }
    }
    Ok(out)
}

/// Remove only old combined-port binding actions. A standalone ADB-ready
/// trigger must not rebind ADB while Skyward is setting up MTP plus ADB.
fn legacy_rc(name: &str, text: &str) -> String {
    if name == skyward_config::ramdisk::MTP_RC || name == "skyward-mtp.rc" {
        text.to_string()
    } else {
        legacy_usb_rules(text)
    }
}

fn legacy_usb_rules(text: &str) -> String {
    let mut out = String::new();
    let mut dropping = false;
    for line in text.split_inclusive('\n') {
        if line.starts_with("on ") {
            dropping = line.contains("config=mtp,adb")
                && (line.contains("sys.usb.ffs.ready") || line.contains("sys.usb.configfs=0"));
        } else if !(line.starts_with(char::is_whitespace)
            || line.trim().is_empty()
            || line.starts_with('#'))
        {
            dropping = false;
        }
        if !dropping {
            if line.trim_end() == "on property:sys.usb.ffs.ready=1" {
                out.push_str("on property:sys.usb.ffs.ready=1 && property:sys.usb.config=adb\n");
            } else {
                out.push_str(line);
            }
        }
    }
    out
}

/// Write `bytes`, the image `img` makes, to `out`.
fn write(out: &Path, img: &BootImage, bytes: &[u8]) -> Result<()> {
    std::fs::write(out, bytes).with_context(|| format!("write {}", out.display()))?;
    println!(
        "wrote {} ({} bytes kernel, {} bytes ramdisk, {} bytes in all)",
        out.display(),
        img.kernel.len(),
        img.ramdisk.len(),
        bytes.len()
    );
    Ok(())
}

fn list(image: &Path) -> Result<()> {
    let img = BootImage::read(image)?;
    let h = &img.header;
    println!(
        "header v{}  kernel {} bytes  ramdisk {} bytes  {:?}",
        h.header_version(),
        img.kernel.len(),
        img.ramdisk.len(),
        match h {
            abootimg_oxide::Header::V0(h) => &h.osversionpatch,
            abootimg_oxide::Header::V3(h) => &h.osversionpatch,
        }
    );
    if img.ramdisk.is_empty() {
        return Ok(());
    }
    let rd = Ramdisk::decode(&img.ramdisk)?;
    for e in &rd.entries {
        println!(
            "{:06o} {:>5}:{:<5} {:>10}  {}",
            e.mode,
            e.uid,
            e.gid,
            e.data.len(),
            e.name
        );
    }
    println!("{} entries", rd.entries.len());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_library_order_is_opt_in_and_section_local() {
        let stock = concat!(
            "dir.recovery = /system/bin\n[recovery]\n",
            "namespace.default.search.paths = /system_root/system/${LIB}\n",
            "namespace.default.search.paths += /system/${LIB}:/vendor/${LIB}\n",
            "namespace.default.links = system\n",
            "[vendor]\nnamespace.default.search.paths = /vendor/${LIB}\n"
        );
        let fixed = ramdisk_libraries_first(stock).unwrap();
        assert!(fixed.contains("[recovery]\nnamespace.default.search.paths = /system/${LIB}\nnamespace.default.search.paths += /system_root/system/${LIB}\n"));
        assert!(fixed.contains(
            "namespace.default.search.paths += /vendor/${LIB}\nnamespace.default.links = system\n"
        ));
        assert!(fixed.ends_with("[vendor]\nnamespace.default.search.paths = /vendor/${LIB}\n"));
        assert_eq!(ramdisk_libraries_first(&fixed).unwrap(), fixed);
        assert!(
            ramdisk_libraries_first("[vendor]\nnamespace.default.search.paths = /system/${LIB}\n")
                .is_err()
        );
    }

    #[test]
    fn old_recovery_can_exclude_newer_fallback_libraries() {
        let text = "dir.recovery = /system/bin\n[recovery]\nnamespace.default.search.paths = /system_root/system/${LIB}:/system/${LIB}\nnamespace.default.search.paths += /vendor/${LIB}\nnamespace.other.search.paths += /keep\n[vendor]\nnamespace.default.search.paths += /vendor/${LIB}\n";
        let fixed = ramdisk_libraries_only(text).unwrap();
        assert_eq!(
            fixed,
            "dir.recovery = /system/bin\n[recovery]\nnamespace.default.search.paths = /system/${LIB}\nnamespace.other.search.paths += /keep\n[vendor]\nnamespace.default.search.paths += /vendor/${LIB}\n"
        );
        assert_eq!(ramdisk_libraries_only(&fixed).unwrap(), fixed);
    }

    #[test]
    fn legacy_usb_rules_keep_adb_and_remove_the_competing_mtp_binding() {
        let stock = "on property:sys.usb.config=mtp,adb\n    start adbd\n\non property:sys.usb.ffs.ready=1 && property:sys.usb.config=mtp,adb\n    symlink /functions/mtp.gs0 /config/f1\n\non property:sys.usb.ffs.ready=1\n    write /UDC controller\n";
        let changed = legacy_usb_rules(stock);
        assert!(changed.contains("on property:sys.usb.config=mtp,adb\n    start adbd"));
        assert!(!changed.contains("mtp.gs0"));
        assert!(changed.contains("on property:sys.usb.ffs.ready=1 && property:sys.usb.config=adb"));
        assert!(!changed.contains("on property:sys.usb.ffs.ready=1\n"));
        assert_eq!(legacy_usb_rules(&changed), changed);
        let modern = "on boot\n    start adbd\n";
        assert_eq!(legacy_usb_rules(modern), modern);
    }

    #[test]
    fn legacy_packing_preserves_skywards_own_mtp_binding() {
        let text = std::str::from_utf8(MTP_RC).unwrap();
        let kept = legacy_rc(skyward_config::ramdisk::MTP_RC, text);
        assert_eq!(kept, text);
        assert_eq!(legacy_rc("skyward-mtp.rc", text), text);
        let teardown = kept
            .split("on property:sys.usb.config=none && property:sys.usb.configfs=1\n")
            .nth(1)
            .unwrap();
        for command in [
            "stop adbd",
            "setprop sys.usb.ffs.ready 0",
            "rm /config/usb_gadget/g1/configs/b.1/f1",
            "setprop sys.usb.state none",
        ] {
            assert!(teardown.contains(command));
        }
        assert!(kept.contains("on property:sys.usb.config=mtp,adb\n    start adbd"));
        assert!(kept.contains("on property:sys.usb.configfs=1\n"));
        assert!(!kept.contains("on fs && property:sys.usb.configfs=1"));
        assert!(kept.contains("on property:sys.usb.config=adb\n    start adbd"));
        // Combined mode waits for both ADB and MTP descriptors. ADB-only
        // binding belongs to stock init, so it has no action in this file.
        assert!(kept.contains("on property:sys.usb.config=mtp,adb && property:sys.usb.ffs.ready=1 && property:sys.usb.ffs.mtp.ready=1 && property:sys.usb.configfs=1\n"));
        assert!(kept.contains("symlink /config/usb_gadget/g1/functions/ffs.adb"));
        assert!(kept.contains("symlink /config/usb_gadget/g1/functions/ffs.mtp"));
        assert_ne!(legacy_rc("init.stock.rc", text), text);
    }

    #[test]
    fn recovery_properties_replace_all_stock_security_assignments() {
        let stock = b"ro.secure=1\nro.adb.secure=1\nro.debuggable=0\nro.adb.secure=1\nro.ota.allow_downgrade=false\nro.product.device=wayne\n";
        let props = recovery_props(stock);
        let text = std::str::from_utf8(&props).unwrap();
        for (key, value) in [
            ("ro.secure", "0"),
            ("ro.adb.secure", "0"),
            ("ro.debuggable", "1"),
            ("ro.ota.allow_downgrade", "true"),
        ] {
            let lines: Vec<_> = text
                .lines()
                .filter(|line| line.split_once('=').is_some_and(|(name, _)| name == key))
                .collect();
            assert_eq!(lines, vec![format!("{key}={value}")]);
        }
        assert!(text.contains("ro.product.device=wayne\n"));
    }

    #[test]
    fn the_lines_that_set_a_name_are_the_only_ones_left_out() {
        let props = b"ro.build.id=TQ\nro.build.version.release=13\nro.build.version.release_or_codename=13\nro.product.name=ishtar\n\
ro.vendor.build.security_patch=2026-10-01\nro.vendor.build.security_patch_level=1\n";
        let out = without(props, &BUILD_VERSION);
        let text = String::from_utf8(out).expect("property files are text");
        assert!(!text.contains("ro.build.version.release=13"));
        assert!(
            !text.contains("ro.vendor.build.security_patch=2026-10-01"),
            "the vendor partition's patch level is left out too"
        );
        assert!(
            text.contains("ro.build.version.release_or_codename=13"),
            "a longer name is left alone"
        );
        assert!(
            text.contains("ro.vendor.build.security_patch_level=1"),
            "a longer name is left alone"
        );
        assert!(text.contains("ro.build.id=TQ") && text.contains("ro.product.name=ishtar"));
    }

    #[test]
    fn the_profiles_name_all_the_recovery_asks_for() {
        let profiles: serde_json::Value =
            serde_json::from_slice(TASK_PROFILES).expect("the profiles are JSON");
        let names = |key: &str| -> Vec<String> {
            profiles[key]
                .as_array()
                .expect("a list")
                .iter()
                .map(|p| p["Name"].as_str().expect("a name").to_string())
                .collect()
        };
        let (plain, aggregate) = (names("Profiles"), names("AggregateProfiles"));
        // What libprocessgroup asks for when a program sets its scheduling
        // policy, and what the recovery's own init scripts give logd.
        let asked = [
            "SCHED_SP_DEFAULT",
            "SCHED_SP_BACKGROUND",
            "SCHED_SP_FOREGROUND",
            "SCHED_SP_TOP_APP",
            "SCHED_SP_SYSTEM",
            "SCHED_SP_RT_APP",
            "CPUSET_SP_DEFAULT",
            "CPUSET_SP_BACKGROUND",
            "CPUSET_SP_FOREGROUND",
            "CPUSET_SP_TOP_APP",
            "CPUSET_SP_SYSTEM",
            "CPUSET_SP_RESTRICTED",
            "BlkIOBackground",
            "BlkIOForeground",
            "ServiceCapacityLow",
        ];
        for name in asked {
            assert!(
                plain.iter().chain(&aggregate).any(|n| n == name),
                "{name} is missing"
            );
        }
        for a in profiles["AggregateProfiles"].as_array().expect("a list") {
            for part in a["Profiles"].as_array().expect("a list") {
                let part = part.as_str().expect("a name");
                assert!(
                    plain.iter().any(|n| n == part),
                    "{} is made of {part}, which is not a profile",
                    a["Name"]
                );
            }
        }
    }

    #[test]
    fn the_partition_is_as_large_as_a_stock_image_ending_in_its_footer() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("recovery.img");
        let mut whole = vec![0u8; 8192];
        whole[8192 - 64..8192 - 60].copy_from_slice(b"AVBf");
        std::fs::write(&path, &whole).unwrap();
        assert_eq!(partition_size(&path).unwrap(), 8192);
        std::fs::write(&path, &whole[..8000]).unwrap();
        assert!(
            partition_size(&path).is_err(),
            "an image cut short of its partition's end"
        );
        std::fs::write(&path, b"AVBf").unwrap();
        assert!(
            partition_size(&path).is_err(),
            "too short to end in a footer"
        );
    }

    #[test]
    fn a_file_without_a_last_newline_keeps_its_last_line() {
        let out = without(b"a=1\nro.build.version.release=13", &BUILD_VERSION);
        assert_eq!(out, b"a=1\n");
        let kept = without(b"a=1\nb=2", &BUILD_VERSION);
        assert_eq!(kept, b"a=1\nb=2");
    }
}
