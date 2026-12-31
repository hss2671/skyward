//! What the phone's own secure services need before they will run inside a
//! recovery: the libraries their partitions were built against, and a
//! service directory that knows the phone describes them.

use anyhow::{Context, Result, ensure};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Where a phone keeps the bundles of shared libraries its own partitions
/// were built against.
const BUNDLE_DIRS: [&str; 5] = [
    "/mnt/system_ext/apex",
    "/mnt/system/system/apex",
    "/mnt/product/apex",
    "/vendor/apex",
    "/system_root/system/apex",
];

/// The file inside a bundle that holds its filesystem. It is stored whole,
/// so the bundle can be opened where it lies.
const BUNDLE_IMAGE: &str = "apex_payload.img";

/// Where Android opens its bundles, and the directory of 64-bit libraries
/// inside one.
const BUNDLE_MOUNT: &str = "/apex";
const BUNDLE_LIBS: &str = "lib64";

// Only bundles opened by this process are ours to release.
static OPEN_BUNDLES: Mutex<Vec<(PathBuf, Option<PathBuf>)>> = Mutex::new(Vec::new());
static LEGACY_ALIASES: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// Only the opt-in API28 FDE profile uses vendor embedded in system. The
/// cust vendor can belong to a different ROM, so don't load its HAL modules.
pub fn prepare_legacy_fde() -> Result<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    for (path, uid, gid, mode) in [
        ("/dev/qseecom", 1000, 1026, 0o660),
        ("/dev/ion", 1000, 1000, 0o664),
        ("/dev/mmcblk0rpmb", 1000, 1000, 0o660),
    ] {
        std::os::unix::fs::chown(path, Some(uid), Some(gid))
            .with_context(|| format!("set legacy FDE owner of {path}"))?;
        fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
    }
    if !Path::new("/dev/block/mmcblk0rpmb").exists() {
        std::os::unix::fs::symlink("/dev/mmcblk0rpmb", "/dev/block/mmcblk0rpmb")?;
    }
    let from = Path::new("/system_root/vendor/lib64/hw");
    let to = Path::new("/vendor/lib64/hw");
    ensure!(
        from.join("keystore.sdm660.so").is_file(),
        "API28 FDE vendor has no matching keystore HAL"
    );
    if fs::canonicalize(from)? != fs::canonicalize(to)? {
        let mut aliases = LEGACY_ALIASES.lock().expect("legacy aliases poisoned");
        if !aliases.iter().any(|p| p == to) {
            let source = fs::metadata(from)?;
            let target = fs::metadata(to)?;
            let same = source.dev() == target.dev() && source.ino() == target.ino();
            if !same {
                ensure!(
                    !skyward_block::mount::is_mount_point(to)?,
                    "another HAL directory is already mounted over API28 vendor"
                );
                skyward_block::mount::bind(from, to)?;
            }
            aliases.push(to.to_path_buf());
        }
    }
    Ok(())
}

/// Called only after the services using these libraries have exited.
/// Drop the filesystem and the loop's backing reference before system is
/// unmounted. An external holder aborts installation through normal umount.
pub fn release_bundles() -> Result<()> {
    let mut aliases = LEGACY_ALIASES.lock().expect("legacy aliases poisoned");
    while let Some(at) = aliases.last() {
        skyward_block::mount::umount(at)?;
        aliases.pop();
    }
    let mut bundles = OPEN_BUNDLES.lock().expect("bundle list poisoned");
    while let Some((at, device)) = bundles.last() {
        if skyward_block::mount::is_mount_point(at)? {
            skyward_block::mount::umount(at)?;
        }
        if let Some(device) = device {
            skyward_block::loopdev::detach(device)?;
        }
        let _ = skyward_sys::kmsg(&format!("install: released APEX {}", at.display()));
        bundles.pop();
    }
    Ok(())
}

/// Which build of the vendor interface the phone's own partitions were
/// made for.
const VENDOR_INTERFACE: &str = "ro.vndk.version";

/// Where a recovery looks for the descriptions of the services the running
/// system carries, and the one the recovery writes there of the phone's
/// own.
const RECOVERY_DESCRIPTIONS: &str = "/system/etc/vintf/manifest";
const PHONE_DESCRIPTION: &str = "phone.xml";

/// The name init knows the service directory by, and the program it runs.
const DIRECTORY_SERVICE: &str = "servicemanager";
const DIRECTORY_PROGRAM: &str = "/system/bin/servicemanager";

/// Where init says which process each of its services runs as, one
/// property per service, the service's name following this.
const SERVICE_PIDS: &str = "init.svc_debug_pid.";

/// How long a service init starts again may take to register again.
const REGISTER_TIMEOUT: Duration = Duration::from_secs(10);

/// How long init may take to see a service it stopped gone.
const STOP_TIMEOUT: Duration = Duration::from_secs(5);

/// The loader a program built to run before anything is mounted asks for,
/// and where the installed system keeps the one it was built for: in the
/// bundle that carries the rest of its own runtime.
const EARLY_LOADER: &str = "/system/bin/bootstrap/linker64";
const RUNTIME_BUNDLE: &str = "com.android.runtime";
const BUNDLE_LOADER: &str = "bin/linker64";

/// Which programs may register which hardware services, and where the
/// directory for those services looks for that.
const RECOVERY_LABELS: &str = "/system/etc/selinux";

/// The driver the phone's hardware services talk over, as they expect to
/// find it and as a recovery has it.
const HARDWARE_DRIVER: &str = "/dev/hwbinder";
const HARDWARE_DRIVER_NODE: &str = "/dev/binderfs/hwbinder";

/// The directory for those services is itself one of them, and it turns
/// itself off when the running system does not describe it.
const HARDWARE_DIRECTORY: &str = "android.hidl.manager@1.2::IServiceManager/default";

/// What says the directory is off. It is read by the services, and in a
/// recovery there is nothing else to set it.
const DIRECTORY_OFF: &str = "hwservicemanager.disabled";

/// Where a recovery is given the descriptions of the services the running
/// system carries. A recovery has no framework of its own, so this is read
/// as the framework's description of what it offers.
const RECOVERY_MANIFEST: &str = "/system/etc/vintf/manifest.xml";

/// What the directory for the phone's hardware services of the older kind
/// needs before it will run inside a recovery. The program is the installed
/// system's own: it is built to run before any partition is mounted, so it
/// asks for a loader under a name a recovery does not carry; it decides what
/// may register from labels a recovery does not carry either; and it reads
/// the driver under a name that a recovery, which has the driver's own
/// filesystem, does not have.
///
/// `wanted` names the hardware services that will be asked for.
pub fn prepare_hardware_directory(wanted: &[String], legacy_fde: bool) -> Result<()> {
    // A loader and the lowest libraries are built together and agree
    // between them on how a program's own storage is laid out, so the
    // installed system's programs are loaded by the installed system's
    // loader rather than by the older one a recovery carries.
    let loader = Path::new(EARLY_LOADER);
    let from = bundle(RUNTIME_BUNDLE)?
        .map(|at| at.join(BUNDLE_LOADER))
        .filter(|p| p.is_file())
        // Android 9 and older have no runtime APEX. Their loader lives
        // directly on system, alongside the matching bionic libraries.
        .or_else(|| {
            [
                "/system_root/system/bin/linker64",
                "/system_root/bin/linker64",
                "/mnt/system/system/bin/linker64",
            ]
            .into_iter()
            .map(PathBuf::from)
            .find(|p| p.is_file())
        })
        .context("the installed system carries no runtime loader")?;
    let dir = loader.parent().expect("the loader is in a directory");
    fs::create_dir_all(dir).with_context(|| format!("make {}", dir.display()))?;
    // Made under the recovery's own umask the folder is root's alone, and
    // the programs that ask for this loader run as the users their init
    // scripts name: as the system's own folder is, it is open to all.
    fs::set_permissions(dir, std::os::unix::fs::PermissionsExt::from_mode(0o755))
        .with_context(|| format!("open {} to every user", dir.display()))?;
    if loader.exists() {
        fs::remove_file(loader).with_context(|| format!("take away {}", loader.display()))?;
    }
    std::os::unix::fs::symlink(&from, loader)
        .with_context(|| format!("point {} at {}", loader.display(), from.display()))?;
    // Recent libhidlbase checks these standard executable paths before it
    // talks to a hardware directory, even when that directory is running.
    let hardware_program = Path::new("/system/bin/hwservicemanager");
    let installed_hardware = [
        "/mnt/system_ext/bin/hwservicemanager",
        "/system_root/system/system_ext/bin/hwservicemanager",
        "/system_root/system/bin/hwservicemanager",
        "/system_root/bin/hwservicemanager",
    ]
    .iter()
    .map(Path::new)
    .find(|p| p.is_file());
    if let Some(installed_hardware) = installed_hardware.filter(|_| !hardware_program.exists()) {
        std::os::unix::fs::symlink(installed_hardware, hardware_program)
            .context("expose installed hardware service directory")?;
    }
    let driver = Path::new(HARDWARE_DRIVER);
    if !driver.exists() {
        std::os::unix::fs::symlink(HARDWARE_DRIVER_NODE, driver)
            .with_context(|| format!("point {HARDWARE_DRIVER} at {HARDWARE_DRIVER_NODE}"))?;
    }
    // The system's own init opens the driver to every program, as it does
    // /dev/binder; a recovery's, which uses none of it, leaves it root's
    // alone, and the directory and the services that register with it run
    // as the users their init scripts name.
    fs::set_permissions(driver, std::os::unix::fs::PermissionsExt::from_mode(0o666))
        .with_context(|| format!("open {HARDWARE_DRIVER} to every program"))?;
    fs::create_dir_all(RECOVERY_LABELS).with_context(|| format!("make {RECOVERY_LABELS}"))?;
    // The directory reads both of these as the user its init script names,
    // and what the recovery makes under its own umask is root's alone: they
    // are given the modes the system's own copies have.
    fs::set_permissions(
        RECOVERY_LABELS,
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .with_context(|| format!("open {RECOVERY_LABELS} to every user"))?;
    let system = ["/system_root/system", "/system_root", "/mnt/system/system"]
        .into_iter()
        .find(|root| Path::new(root).join("build.prop").is_file())
        .context("installed system build.prop is missing")?;
    let hardware_labels = Path::new(system).join("etc/selinux/plat_hwservice_contexts");
    let service_labels = Path::new(system).join("etc/selinux/plat_service_contexts");
    let mut labels = vec![hardware_labels.as_path()];
    if !Path::new(DIRECTORY_PROGRAM).is_file() {
        labels.push(service_labels.as_path());
    }
    for from in labels {
        let into = Path::new(RECOVERY_LABELS).join(from.file_name().expect("a named file"));
        if legacy_fde && from == hardware_labels && !from.exists() {
            fs::write(
                &into,
                concat!(
                    "android.hardware.keymaster::IKeymasterDevice u:object_r:hal_keymaster_hwservice:s0\n",
                    "android.hidl.manager::IServiceManager u:object_r:hidl_manager_hwservice:s0\n",
                    "android.hidl.base::IBase u:object_r:hidl_base_hwservice:s0\n"
                ),
            )?;
            // init may give recovery umask 0077. Unlike copy(), write()
            // does not inherit an installed file's readable mode, while
            // hwservicemanager runs as system rather than root.
            fs::set_permissions(&into, std::os::unix::fs::PermissionsExt::from_mode(0o644))
                .with_context(|| format!("let the hardware directory read {}", into.display()))?;
        } else {
            fs::copy(from, &into)
                .with_context(|| format!("copy {} to {}", from.display(), into.display()))?;
        }
    }
    fs::create_dir_all(RECOVERY_DESCRIPTIONS)
        .context("make recovery service description directory")?;
    fs::set_permissions(
        RECOVERY_DESCRIPTIONS,
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .context("let the service directory read the phone's descriptions")?;
    let manifest_dir = Path::new(RECOVERY_MANIFEST)
        .parent()
        .expect("manifest directory");
    fs::set_permissions(
        manifest_dir,
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .context("let service directories traverse recovery VINTF directory")?;
    // HIDL-only devices do not pass through publish_descriptions. Their
    // directory still reads every stock fragment as a framework fragment.
    // Fragments the recovery base shipped may use a manifest version newer
    // than the installed system's libvintf accepts (Android 15 reads 8.0),
    // which makes it reject the whole framework manifest.
    drop_shipped_descriptions(Path::new(RECOVERY_DESCRIPTIONS))?;
    say_framework(Path::new(RECOVERY_DESCRIPTIONS))?;
    fs::write(RECOVERY_MANIFEST, describe_hardware(wanted)?)
        .with_context(|| format!("write {RECOVERY_MANIFEST}"))?;
    fs::set_permissions(
        RECOVERY_MANIFEST,
        std::os::unix::fs::PermissionsExt::from_mode(0o644),
    )
    .with_context(|| format!("let every user read {RECOVERY_MANIFEST}"))?;
    // The directory turns itself off when it cannot find its own
    // description, and a run of it before this was written may have left
    // that behind.
    skyward_sys::set_prop(DIRECTORY_OFF, "false")?;
    Ok(())
}

/// The description a recovery offers of the hardware services that will be
/// asked for, and of the directory they are asked of. Each is named as the
/// package it is in and the rest of its name, which is how a description
/// holds the two.
fn describe_hardware(wanted: &[String]) -> Result<String> {
    let mut out = String::from("<manifest version=\"1.0\" type=\"framework\">\n");
    let mut seen = BTreeSet::new();
    for name in std::iter::once(HARDWARE_DIRECTORY).chain(wanted.iter().map(String::as_str)) {
        if !seen.insert(name) {
            continue;
        }
        let (package, rest) = name
            .split_once('@')
            .with_context(|| format!("{name} does not read as a hardware service's name"))?;
        out.push_str("    <hal format=\"hidl\">\n");
        out.push_str(&format!("        <name>{package}</name>\n"));
        out.push_str("        <transport>hwbinder</transport>\n");
        out.push_str(&format!("        <fqname>@{rest}</fqname>\n"));
        out.push_str("    </hal>\n");
    }
    out.push_str("</manifest>\n");
    Ok(out)
}

/// Open the bundle of libraries the phone's own partitions were built
/// against and give the directory they are in. A phone whose partitions
/// need no bundle has none to open.
pub fn libraries() -> Result<Option<PathBuf>> {
    let Some(version) = skyward_sys::prop(VENDOR_INTERFACE) else {
        return Ok(None);
    };
    let named = bundle(&format!("com.android.vndk.v{version}"))?;
    // Some Android 12 ports ship the vendor ABI bundle under "current".
    // Use that only when no numbered bundle was found in the installed OS.
    let at = match named {
        Some(at) => Some(at),
        None => bundle("com.android.vndk.current")?,
    };
    Ok(at.map(|at| at.join(BUNDLE_LIBS)))
}

/// Open modules explicitly named by the selected services' loader and
/// library paths, including legacy vendors with no ro.vndk.version.
pub fn prepare_bundles<'a>(
    services: impl Iterator<Item = &'a skyward_config::Service>,
) -> Result<()> {
    let names: BTreeSet<_> = services
        .flat_map(skyward_config::Service::runtime_paths)
        .filter_map(crate::bundles::named_by)
        .collect();
    for name in names {
        bundle(name)?;
    }
    Ok(())
}

/// Open the bundle of this name where it lies, and give where it is. A
/// bundle the phone does not carry gives nothing; one already open is left
/// as it is.
fn bundle(name: &str) -> Result<Option<PathBuf>> {
    let at = Path::new(BUNDLE_MOUNT).join(name);
    if skyward_block::mount::is_mount_point(&at)? {
        return Ok(Some(at));
    }
    let directories: Vec<_> = BUNDLE_DIRS.iter().map(Path::new).collect();
    let file = match crate::bundles::find(&directories, name) {
        None => return Ok(None),
        Some(crate::bundles::Source::Packaged(file)) => file,
        Some(crate::bundles::Source::Flattened(from)) => {
            fs::create_dir_all(&at).with_context(|| format!("make {}", at.display()))?;
            skyward_block::mount::bind(&from, &at)?;
            // The installed partitions were mounted read-only; the bind
            // inherits that flag and does not require a loop device.
            OPEN_BUNDLES
                .lock()
                .expect("bundle list poisoned")
                .push((at.clone(), None));
            skyward_sys::kmsg(&format!(
                "flattened APEX {} is mounted at {}",
                from.display(),
                at.display()
            ))?;
            return Ok(Some(at));
        }
    };
    let (offset, length, filesystem) = image(&file)?;
    // Android's loop worker uses the context of the opener's descriptor.
    // A legacy policy can deny kernel -> recovery:fd use although recovery
    // itself is permissive. Only the configured one-shot helper changes
    // domain; the recovery and its service children do not.
    let config = Path::new("/").join(skyward_config::ramdisk::CONFIG);
    let context = if config.is_file() {
        skyward_config::DeviceConfig::load(&config)?
            .recovery
            .apex_loop_context
    } else {
        None
    };
    let device =
        match context {
            None => skyward_block::loopdev::attach(&file, offset, length)?,
            Some(context) => {
                let output = std::process::Command::new("/system/bin/runcon")
                    .arg(&context)
                    .arg(std::env::current_exe().context("locate the APEX loop helper")?)
                    .arg("apex-loop")
                    .arg(&file)
                    .arg(offset.to_string())
                    .arg(length.to_string())
                    .output()
                    .with_context(|| format!("start the APEX loop helper in {context}"))?;
                ensure!(
                    output.status.success(),
                    "APEX loop helper in {context} ended with {}: {}",
                    output.status,
                    String::from_utf8_lossy(&output.stderr).trim()
                );
                let text = std::str::from_utf8(&output.stdout)
                    .context("APEX loop helper returned a non-text device")?
                    .trim();
                let device = PathBuf::from(text);
                ensure!(device.is_absolute() && device.exists()
                && device.file_name().and_then(|n| n.to_str())
                    .and_then(|n| n.strip_prefix("loop"))
                    .is_some_and(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit())),
                "APEX loop helper returned an invalid device: {text:?}");
                skyward_sys::kmsg(&format!(
                    "{} opened for {} by the {context} loop helper",
                    device.display(),
                    file.display()
                ))?;
                device
            }
        };
    OPEN_BUNDLES
        .lock()
        .expect("bundle list poisoned")
        .push((at.clone(), Some(device.clone())));
    fs::create_dir_all(&at).with_context(|| format!("make {}", at.display()))?;
    // A wrong filesystem driver can return EIO instead of EINVAL on older
    // kernels. Use the type found in the payload, keeping real errors fatal.
    let filesystem = match filesystem.as_deref() {
        Some(filesystem) => {
            skyward_block::mount::mount(&device, &at, filesystem, &["ro".into()])?;
            filesystem
        }
        None => skyward_block::mount::mount_ro(&device, &at)?,
    };
    skyward_sys::kmsg(&format!(
        "APEX {} is mounted at {} ({filesystem})",
        file.display(),
        at.display()
    ))?;
    Ok(Some(at))
}

/// Where the filesystem lies inside a bundle.
fn image(file: &Path) -> Result<(u64, u64, Option<String>)> {
    let f = fs::File::open(file).with_context(|| format!("open {}", file.display()))?;
    let mut bundle =
        zip::ZipArchive::new(f).with_context(|| format!("read what is in {}", file.display()))?;
    let mut entry = bundle
        .by_name(BUNDLE_IMAGE)
        .with_context(|| format!("{} holds no {BUNDLE_IMAGE}", file.display()))?;
    if entry.compression() != zip::CompressionMethod::Stored {
        anyhow::bail!(
            "{} keeps its {BUNDLE_IMAGE} packed, which cannot be opened where it lies",
            file.display()
        );
    }
    let start = entry
        .data_start()
        .with_context(|| format!("{BUNDLE_IMAGE} in {} says where it is not", file.display()))?;
    let size = entry.size();
    let filesystem = skyward_block::probe::filesystem_in(&mut entry)
        .with_context(|| format!("read {BUNDLE_IMAGE} filesystem in {}", file.display()))?;
    Ok((start, size, filesystem))
}

/// Tell the phone's service directory of the services in `wanted`, which
/// the phone's own programs register and the recovery itself may serve.
/// The directory turns away a hardware service the running system does
/// not describe, and a recovery starts up describing only the few services
/// of its own. The recovery writes one description of its own for them
/// all: where a phone tells of a service differs from phone to phone, in a
/// description of one program or in the one a whole partition shares, and
/// the directory reads the whole of its description directory at once, so
/// that one file it cannot make sense of leaves it describing nothing.
pub fn publish_descriptions(wanted: &[String]) -> Result<()> {
    let into = Path::new(RECOVERY_DESCRIPTIONS);
    fs::create_dir_all(into).with_context(|| format!("make {}", into.display()))?;
    // Both directories read these as the users their init scripts name,
    // and what the recovery makes under its own umask is root's alone: the
    // folder and the description are given the modes the system's own have.
    fs::set_permissions(into, std::os::unix::fs::PermissionsExt::from_mode(0o755))
        .with_context(|| format!("open {} to every user", into.display()))?;
    let to = into.join(PHONE_DESCRIPTION);
    drop_shipped_descriptions(into)?;
    // A service told of twice has the directory take none of what it
    // reads, so what the descriptions the recovery ships with tell of
    // already, as they do of the boot control on some phones, is left out.
    let mut shipped = vec![PathBuf::from(RECOVERY_MANIFEST)];
    for entry in fs::read_dir(into).with_context(|| format!("read {}", into.display()))? {
        shipped.push(
            entry
                .with_context(|| format!("read {}", into.display()))?
                .path(),
        );
    }
    let mut told = Vec::new();
    for path in shipped
        .iter()
        .filter(|p| **p != to && p.extension().is_some_and(|e| e == "xml") && p.is_file())
    {
        let text = fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
        let services = skyward_programs::description::read(&text)
            .with_context(|| format!("read {}", path.display()))?;
        told.extend(
            services
                .iter()
                .map(skyward_programs::description::Described::name),
        );
    }
    let untold: Vec<String> = wanted
        .iter()
        .filter(|name| !told.contains(name))
        .cloned()
        .collect();
    fs::write(&to, skyward_programs::description::offering(&untold)?)
        .with_context(|| format!("write {}", to.display()))?;
    fs::set_permissions(&to, std::os::unix::fs::PermissionsExt::from_mode(0o644))
        .with_context(|| format!("let every user read {}", to.display()))?;
    let rewritten = say_framework(into)?;
    // The directory reads the descriptions once and keeps to them, so one
    // that read them before these were written has to start again to see
    // these. One an earlier run of the recovery service had start again
    // knows them already, and is left with what has registered with it
    // since.
    // Some stock recoveries carry no servicemanager. Their configuration
    // starts the installed system's directory later, after these files are
    // ready. It cannot answer Binder calls yet, and init cannot restart it.
    crate::directory::refresh(
        Path::new(DIRECTORY_PROGRAM).is_file(),
        rewritten > 0,
        || {
            let binder = skyward_binder::driver::Binder::open()?;
            for name in wanted {
                if !skyward_binder::service::declared(&binder, name).with_context(|| {
                    format!("ask the service directory whether it knows {name} described")
                })? {
                    return Ok(true);
                }
            }
            Ok(false)
        },
        || {
            // Restarting the directory also requires every service already
            // registered with it to register again.
            let registered = registered()?;
            let was = crate::services::running(DIRECTORY_PROGRAM);
            skyward_sys::set_prop("ctl.restart", DIRECTORY_SERVICE)
                .context("have the service directory start again")?;
            answering_again(was)?;
            register_again(&registered)
        },
    )
}

/// Match Binder's protocol to the executable selected by the configuration.
/// Keep the recovery's SDK property intact for its other programs.
pub fn select_directory(services: &[skyward_config::Service]) -> Result<()> {
    let installed = services
        .iter()
        .any(|s| s.path == "/mnt/system/system/bin/servicemanager");
    let sdk = if installed {
        let file = "/mnt/system/system/build.prop";
        let props = fs::read_to_string(file).with_context(|| format!("read {file}"))?;
        props
            .lines()
            .find_map(|line| line.strip_prefix("ro.build.version.sdk="))
            .context("installed system gives no SDK version")?
            .trim()
            .to_string()
    } else {
        skyward_sys::prop("ro.build.version.sdk").context("recovery gives no SDK version")?
    };
    let _: u32 = sdk
        .parse()
        .context("service directory SDK is not a number")?;
    skyward_sys::set_prop("skyward.servicemanager.sdk", &sdk)?;
    skyward_sys::set_prop(
        "skyward.binder.header",
        if installed { "SYST" } else { "RECO" },
    )
}

/// What has registered with the service directory, each with the init
/// service whose process serves it; the directory's own entry is left out.
fn registered() -> Result<Vec<(String, String)>> {
    let Some(directory) = crate::services::running(DIRECTORY_PROGRAM) else {
        return Ok(Vec::new());
    };
    let binder = skyward_binder::driver::Binder::open()?;
    let started = skyward_sys::props(SERVICE_PIDS);
    let mut out = Vec::new();
    for name in skyward_binder::service::names(&binder)? {
        let Some(service) = skyward_binder::service::find(&binder, &name)? else {
            continue;
        };
        let pid = skyward_binder::service::pid(&service)
            .with_context(|| format!("ask which process serves {name}"))?;
        if pid == directory {
            continue;
        }
        let (prop, _) = started
            .iter()
            .find(|(_, value)| value.parse() == Ok(pid))
            .with_context(|| format!("{name} is served by process {pid}, which init does not run, so nothing would register it again"))?;
        out.push((name, prop[SERVICE_PIDS.len()..].to_string()));
    }
    Ok(out)
}

/// Have init start again the services behind what had registered, and wait
/// until each name is registered once more. A restart through init waits
/// out the pause it keeps between two starts of a service, seconds after
/// the service last started; stopping it and starting it does not.
fn register_again(registered: &[(String, String)]) -> Result<()> {
    let services: BTreeSet<&str> = registered
        .iter()
        .map(|(_, service)| service.as_str())
        .collect();
    for service in &services {
        skyward_sys::set_prop("ctl.stop", service)
            .with_context(|| format!("have init stop {service}"))?;
    }
    for service in &services {
        skyward_sys::wait_prop(&format!("init.svc.{service}"), "stopped", STOP_TIMEOUT)?;
        skyward_sys::set_prop("ctl.start", service)
            .with_context(|| format!("have init start {service} again"))?;
    }
    let binder = skyward_binder::driver::Binder::open()?;
    let until = Instant::now() + REGISTER_TIMEOUT;
    for (name, service) in registered {
        while skyward_binder::service::find(&binder, name)?.is_none() {
            ensure!(
                Instant::now() < until,
                "{name} has not registered again since init started {service} again"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        skyward_sys::kmsg(&format!("{name} registered again from {service}"))?;
    }
    Ok(())
}

/// A description of what the running system offers, rather than of what
/// the phone's own partitions carry. A recovery publishes a description
/// into the place both readers take as the framework's, and the newer of
/// the two readers drops the whole set over one description that says it
/// is the phone's.
fn as_framework(text: &str) -> String {
    text.replace("type=\"device\"", "type=\"framework\"")
        .replace("type='device'", "type='framework'")
}

/// Remove description fragments this recovery did not write. The recovery
/// base ramdisk ships a fragment declaring manifest version 9.0; an
/// installed Android 15 system reads manifests with libvintf 8.0 and
/// rejects the whole framework manifest over it, so hwservicemanager would
/// treat HIDL as unsupported and never register for keymaster to ask for
/// FBE keys. [phone.xml] written here stays.
fn drop_shipped_descriptions(dir: &Path) -> Result<()> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e).with_context(|| format!("read {}", dir.display())),
    };
    for entry in entries {
        let path = entry
            .with_context(|| format!("read {}", dir.display()))?
            .path();
        if path.extension().is_none_or(|extension| extension != "xml") {
            continue;
        }
        if path
            .file_name()
            .is_some_and(|name| name == PHONE_DESCRIPTION)
        {
            continue;
        }
        fs::remove_file(&path)
            .with_context(|| format!("remove shipped description {}", path.display()))?;
    }
    Ok(())
}

/// Say the same of the descriptions already there, which a recovery ships
/// with, and give how many had to be rewritten.
fn say_framework(dir: &Path) -> Result<usize> {
    let mut rewritten = 0;
    for entry in fs::read_dir(dir).with_context(|| format!("read {}", dir.display()))? {
        let path = entry
            .with_context(|| format!("read {}", dir.display()))?
            .path();
        if path.extension().is_none_or(|e| e != "xml") {
            continue;
        }
        let text = fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
        let said = as_framework(&text);
        if said != text {
            fs::write(&path, said).with_context(|| format!("rewrite {}", path.display()))?;
            rewritten += 1;
        }
    }
    Ok(rewritten)
}

/// Wait until the service directory is a new process and takes calls
/// again. init is only asked to restart it, so for a moment the one that
/// has not read the new descriptions is still the one answering.
fn answering_again(was: Option<u32>) -> Result<()> {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let now = crate::services::running(DIRECTORY_PROGRAM);
        // Looking the directory up in itself answers nothing, and that it
        // answers at all is the whole question.
        if now.is_some() && now != was && crate::services::reachable() {
            return Ok(());
        }
        if std::time::Instant::now() >= until {
            anyhow::bail!("the service directory did not come back");
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}
