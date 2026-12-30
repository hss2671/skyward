//! Qualcomm WLAN firmware support, opted into by the device configuration.
//! The modem asks rmt_storage for writable storage even for Wi-Fi. Give it
//! private copies in RAM and a mount namespace with no physical block paths.
//! Keep firmware services across WLAN toggles. A ROM install needs a recovery
//! session in which the firmware stack has not been started.

use anyhow::{Context, Result, ensure};
use skyward_block::{loopdev, mount};
use skyward_programs::secure::Started;
use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const HOME: &str = "/skyward/run/wlan-qcom";
const MIUI_VENDOR: &str = "/system_root/vendor";
const MIUI_LINKER: &str = "/system_root/bin/linker64";
const COMPACT_MODULE: &str = "/skyward/jason-wlan.ko.lzma";
const COMPACT_MODULE_LIMIT: usize = 16 * 1024 * 1024;

/// The compact boot image stores only a compressed module. Decompress it to
/// a bounded anonymous file when Wi-Fi is first requested, before modem power.
pub fn load_compact_jason_module() -> Result<bool> {
    let input = match File::open(COMPACT_MODULE) {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(err).context("open compact Jason WLAN module"),
    };
    if Path::new("/sys/module/wlan").is_dir() {
        return Ok(true);
    }
    let fd = unsafe { libc::memfd_create(c"jason-wlan.ko".as_ptr(), libc::MFD_CLOEXEC) };
    if fd < 0 {
        return Err(io::Error::last_os_error()).context("allocate RAM file for Jason WLAN module");
    }
    let mut output = io::BufWriter::new(unsafe { File::from_raw_fd(fd) });
    let options = lzma_rs::decompress::Options {
        memlimit: Some(COMPACT_MODULE_LIMIT),
        ..Default::default()
    };
    let mut bounded = LimitedWriter {
        inner: &mut output,
        remaining: COMPACT_MODULE_LIMIT,
    };
    lzma_rs::lzma_decompress_with_options(&mut BufReader::new(input), &mut bounded, &options)
        .context("decompress Jason WLAN module")?;
    output.flush()?;
    // The kernel denies writes while reading a module. Hand it a read-only
    // descriptor and close the writer so finit_module does not hit ETXTBSY.
    let module = File::open(format!("/proc/self/fd/{}", output.get_ref().as_raw_fd()))
        .context("reopen the Jason WLAN module read-only")?;
    drop(output);
    skyward_modules::insmod_file(&module, "").context("load compact Jason WLAN module")?;
    skyward_sys::kmsg("loaded the compact Jason WLAN module into the matching kernel")?;
    Ok(true)
}

struct LimitedWriter<W> {
    inner: W,
    remaining: usize,
}

impl<W: Write> Write for LimitedWriter<W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if data.len() > self.remaining {
            return Err(io::Error::other("decompressed WLAN module is too large"));
        }
        let written = self.inner.write(data)?;
        self.remaining -= written;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// Android 9 MIUI ships its vendor binaries and matching libraries inside system.
/// Its linker must be used as the ELF interpreter, not as a command wrapper.
pub fn jason_miui_runtime(cfg: &skyward_config::Wlan) -> skyward_config::Wlan {
    let mut cfg = cfg.clone();
    for service in &mut cfg.services {
        if let Some(path) = service.path.strip_prefix("/vendor/") {
            service.path = format!("{MIUI_VENDOR}/{path}");
            service.loader = None;
            service.interpreter = Some(MIUI_LINKER.into());
            service.libraries = [
                "/system_root/vendor/lib64",
                "/system_root/lib64/vndk-sp-28",
                "/system_root/lib64",
            ]
            .map(String::from)
            .into();
        }
    }
    for file in &mut cfg.firmware {
        if file.partition.is_none()
            && let Some(path) = file.path.strip_prefix("/vendor/")
        {
            file.path = format!("{MIUI_VENDOR}/{path}");
        }
    }
    cfg
}

const PARTITIONS: [&str; 4] = ["modemst1", "modemst2", "fsc", "fsg"];
const MAX_PARTITION: u64 = 12 * 1024 * 1024;
const MAX_TOTAL: u64 = 40 * 1024 * 1024;
static RUNTIME: Mutex<Option<Runtime>> = Mutex::new(None);

struct Runtime {
    // Shutdown in this order, only releasing backing files after all users exit.
    power: crate::services::Group,
    infrastructure: crate::services::Group,
    storage: Storage,
    ready: bool,
}

/// Start once per recovery. Switching the network interface off does not
/// remove services that a running modem still depends on.
pub fn start(
    programs: &[Started],
    libraries: Option<&Path>,
    zram: bool,
    miui_pie: bool,
) -> Result<()> {
    let mut runtime = RUNTIME.lock().expect("WLAN firmware state poisoned");
    ensure!(
        !crate::services::installing(),
        "restart recovery to use WLAN after installation"
    );
    if runtime.as_ref().is_some_and(|r| r.ready) {
        return Ok(());
    }
    if let Some(previous) = runtime.as_mut() {
        previous.stop()?;
        runtime.take();
    }
    // Resolve all paths before reading NV or starting a power client.
    for program in programs {
        ensure!(
            Path::new(&program.service.path).is_file(),
            "{} is missing",
            program.service.path
        );
        ensure!(
            crate::services::running(&program.service.path).is_none(),
            "{} already runs outside this WLAN session; restart recovery",
            program.service.path
        );
    }
    if miui_pie {
        for path in [
            "/system_root/vendor/rfs",
            "/system_root/vendor/firmware_mnt",
            "/vendor/firmware_mnt/image",
        ] {
            ensure!(
                Path::new(path).is_dir(),
                "MIUI WLAN runtime is missing {path}"
            );
        }
    }
    let storage = Storage::prepare(zram, miui_pie)?;
    *runtime = Some(Runtime {
        power: Default::default(),
        infrastructure: Default::default(),
        storage,
        ready: false,
    });
    let current = runtime.as_mut().expect("WLAN storage prepared");
    let result = (|| {
        let vendor = if miui_pie { MIUI_VENDOR } else { "/vendor" };
        let split = programs
            .iter()
            .position(|p| p.service.path == format!("{vendor}/bin/pm-service"))
            .context("WLAN modem power service is not configured")?;
        let rmt = format!("{vendor}/bin/rmt_storage");
        let tftp = format!("{vendor}/bin/tftp_server");
        let mapper = format!("{vendor}/bin/pd-mapper");
        let block_view = current.storage.isolation(false, false)?;
        let rfs_view = current.storage.isolation(true, miui_pie)?;
        let vendor_view: Arc<dyn crate::services::Isolation> = Arc::new(Isolated {
            nodes: Vec::new(),
            persist: None,
            miui_vendor: true,
        });
        current.infrastructure =
            crate::services::start_group_with(&programs[..split], libraries, |s| {
                if s.path == rmt {
                    Some(block_view.clone())
                } else if s.path == tftp {
                    Some(rfs_view.clone())
                } else if miui_pie && s.path == mapper {
                    Some(vendor_view.clone())
                } else {
                    None
                }
            })?;
        // rmt_storage must have opened its private block devices before
        // pm-service can power the modem, whose requests arrive immediately.
        current
            .storage
            .wait_for_remote_storage(&current.infrastructure, &rmt)?;
        current.power = crate::services::start_group(&programs[split..], libraries)?;
        current.ready = true;
        skyward_sys::kmsg("WLAN firmware dependencies started with isolated RAM remote storage")
    })();
    if result.is_err() {
        // Preserve infrastructure on a failed shutdown: removing remote
        // storage from a still-online modem could cause a subsystem crash.
        if let Err(error) = current.stop() {
            let _ = skyward_sys::kmsg(&format!(
                "WLAN firmware retained until safe shutdown: {error:#}"
            ));
        } else {
            runtime.take();
        }
    }
    result
}

/// Dropping the modem's power clients at install time can reset the device
/// before the updater runs. Leave the active stack alone and require a fresh
/// session instead. Set the install flag under the same lock as `start` so
/// that a pending WLAN request cannot power the modem after this check.
pub fn begin_install(mark_installing: impl FnOnce()) -> Result<()> {
    let runtime = RUNTIME.lock().expect("WLAN firmware state poisoned");
    if runtime.is_some() {
        let _ = skyward_sys::kmsg(
            "install: Qualcomm WLAN firmware is active; reboot recovery and leave Wi-Fi off before installing",
        );
        anyhow::bail!(
            "Restart recovery and leave Wi-Fi off before installing a ROM (重启 Recovery，保持 Wi-Fi 关闭后再刷入 ROM)"
        );
    }
    mark_installing();
    Ok(())
}

impl Runtime {
    fn stop(&mut self) -> Result<()> {
        self.ready = false;
        self.power.stop()?;
        let until = Instant::now() + Duration::from_secs(20);
        while fs::read_to_string(self.storage.modem.join("state"))?.trim() == "ONLINE" {
            ensure!(
                Instant::now() < until,
                "modem remains online; keeping remote storage and refusing to overwrite vendor"
            );
            thread::sleep(Duration::from_millis(100));
        }
        // OFFLINING is not yet safe either; wait for a completed transition.
        let state = fs::read_to_string(self.storage.modem.join("state"))?;
        ensure!(
            state.trim() == "OFFLINE" || state.trim() == "OFFLINING",
            "unexpected modem state {state:?}"
        );
        if state.trim() == "OFFLINING" {
            // A never-started subsystem is also reported as OFFLINING by this
            // kernel. No power-service FD may remain before storage is stopped.
            ensure!(
                !modem_has_users()?,
                "modem shutdown still has open power clients"
            );
        }
        self.infrastructure.stop()?;
        self.storage.cleanup()
    }
}

fn modem_has_users() -> Result<bool> {
    for process in fs::read_dir("/proc")?.flatten() {
        if process
            .file_name()
            .to_string_lossy()
            .parse::<u32>()
            .is_err()
        {
            continue;
        }
        let Ok(files) = fs::read_dir(process.path().join("fd")) else {
            continue;
        };
        if files
            .flatten()
            .any(|f| fs::read_link(f.path()).is_ok_and(|p| p == Path::new("/dev/subsys_modem")))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

struct Storage {
    backings: Vec<Backing>,
    modem: PathBuf,
    restart: String,
    permissions: Vec<(PathBuf, u32, u32, u32)>,
    mounted: bool,
    owned: bool,
    policy_set: bool,
}

enum Backing {
    Loop(PathBuf),
    Zram { id: u32, node: PathBuf },
}

impl Backing {
    fn path(&self) -> &Path {
        match self {
            Self::Loop(path) => path,
            Self::Zram { node, .. } => node,
        }
    }

    fn is_expected_device(&self, device: libc::dev_t) -> bool {
        match self {
            Self::Loop(_) => libc::major(device) == 7,
            Self::Zram { id, .. } => zram_device(*id).is_ok_and(|expected| expected == device),
        }
    }

    fn release(&self) -> Result<()> {
        match self {
            Self::Loop(path) => loopdev::detach(path),
            Self::Zram { id, .. } => remove_zram(*id),
        }
    }
}

fn zram_device(id: u32) -> Result<libc::dev_t> {
    let attr = fs::read_to_string(format!("/sys/block/zram{id}/dev"))?;
    let (major, minor) = attr.trim().split_once(':').context("invalid zram dev")?;
    Ok(libc::makedev(major.parse()?, minor.parse()?))
}

fn remove_zram(id: u32) -> Result<()> {
    // hot_remove resets and frees only the device hot_add allocated for us.
    fs::write("/sys/class/zram-control/hot_remove", id.to_string())
        .with_context(|| format!("remove private WLAN zram{id}"))
}

// Legacy SELinux policies may deny kernel -> recovery:fd use. Match the
// existing APEX helper: change only the opener's configured domain, leaving
// the UI and firmware services in their normal contexts.
fn attach_ram(file: &Path) -> Result<PathBuf> {
    let config = Path::new("/").join(skyward_config::ramdisk::CONFIG);
    let context = skyward_config::DeviceConfig::load(&config)?
        .recovery
        .apex_loop_context;
    let Some(context) = context else {
        return loopdev::attach_ram(file);
    };
    let output = std::process::Command::new("/system/bin/runcon")
        .arg(&context)
        .arg(std::env::current_exe().context("locate WLAN RAM loop helper")?)
        .arg("wlan-ram-loop")
        .arg(file)
        .output()
        .with_context(|| format!("start WLAN RAM loop helper in {context}"))?;
    ensure!(
        output.status.success(),
        "WLAN RAM loop helper in {context} ended with {}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr).trim()
    );
    let text = std::str::from_utf8(&output.stdout)
        .context("WLAN RAM loop helper returned a non-text device")?
        .trim();
    let device = PathBuf::from(text);
    ensure!(device.is_absolute(), "invalid WLAN RAM loop path: {text:?}");
    let metadata = fs::metadata(&device).context("inspect WLAN RAM loop device")?;
    ensure!(
        metadata.file_type().is_block_device() && libc::major(metadata.rdev()) == 7,
        "WLAN RAM loop helper did not return a loop device: {text:?}"
    );
    skyward_sys::kmsg(&format!(
        "WLAN RAM loop {} opened by {context} helper",
        device.display()
    ))?;
    Ok(device)
}

impl Storage {
    fn prepare(zram: bool, miui_pie: bool) -> Result<Self> {
        let modem = fs::read_dir("/sys/bus/msm_subsys/devices")?
            .flatten()
            .map(|e| e.path())
            .find(|p| fs::read_to_string(p.join("name")).is_ok_and(|n| n.trim() == "modem"))
            .context("no Qualcomm modem subsystem")?;
        ensure!(
            fs::read_to_string(modem.join("state"))?.trim() != "ONLINE",
            "modem is already online outside the WLAN session; restart recovery"
        );
        let restart = fs::read_to_string(modem.join("restart_level"))?;
        let mut storage = Self {
            backings: Vec::new(),
            modem,
            restart,
            permissions: Vec::new(),
            mounted: false,
            owned: false,
            policy_set: false,
        };
        fs::create_dir(HOME)
            .context("make private WLAN RAM workspace; restart recovery if a stale one remains")?;
        storage.owned = true;
        fs::set_permissions(HOME, fs::Permissions::from_mode(0o700))?;
        let mut options = vec![
            "size=48m".into(),
            "mode=700".into(),
            "nosuid".into(),
            "noexec".into(),
        ];
        if !zram {
            options.push("nodev".into());
        }
        mount::mount(Path::new("tmpfs"), Path::new(HOME), "tmpfs", &options)?;
        storage.mounted = true;
        let mut total = 0;
        for name in PARTITIONS {
            let source = Path::new("/dev/block/bootdevice/by-name").join(name);
            let mut input = File::open(&source)
                .with_context(|| format!("read {name} for RAM remote storage"))?;
            ensure!(
                input.metadata()?.file_type().is_block_device(),
                "{name} is not a physical partition"
            );
            let destination = Path::new(HOME).join(name);
            let length = skyward_block::size_bytes(&source)?;
            total += length;
            ensure!(
                length > 0 && length <= MAX_PARTITION && total <= MAX_TOTAL,
                "remote-storage copy exceeds its RAM limit"
            );
            if zram {
                storage.add_zram(&destination, length)?;
                let mut output = OpenOptions::new().write(true).open(&destination)?;
                let size = io::copy(&mut Read::by_ref(&mut input).take(length), &mut output)?;
                ensure!(size == length, "short copy for {name}");
            } else {
                let mut output = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(&destination)?;
                let size = io::copy(&mut Read::by_ref(&mut input).take(length), &mut output)?;
                ensure!(size == length, "short copy for {name}");
                drop(output);
                storage
                    .backings
                    .push(Backing::Loop(attach_ram(&destination)?));
            }
            // Prove the private RAM device is readable before starting firmware.
            let mut probe = [0_u8; 512];
            File::open(storage.backings.last().expect("RAM device prepared").path())?
                .read_exact(&mut probe)
                .with_context(|| format!("read WLAN RAM copy of {name} before powering modem"))?;
        }
        // tftp_server drops to vendor_rfs and follows /vendor/rfs links.
        // Its private persist view is RAM, even if the real persist is mounted.
        let persist = Path::new(HOME).join("persist");
        for name in [
            "",
            "rfs",
            "rfs/msm",
            "rfs/msm/mpss",
            "rfs/mdm",
            "rfs/mdm/mpss",
            "rfs/apq",
            "rfs/apq/gnss",
            "rfs/shared",
            "hlos_rfs",
            "hlos_rfs/shared",
        ]
        .into_iter()
        .chain(miui_pie.then_some("rfs/msm/adsp"))
        {
            let path = persist.join(name);
            fs::create_dir_all(&path)?;
            fs::set_permissions(
                &path,
                fs::Permissions::from_mode(if name.is_empty() { 0o755 } else { 0o775 }),
            )?;
            if !name.is_empty() {
                std::os::unix::fs::chown(&path, Some(2903), Some(2903))?;
            }
        }
        fs::create_dir_all("/mnt/vendor/persist")?;
        for name in ["/sys/power/wake_lock", "/sys/power/wake_unlock"] {
            let path = Path::new(name);
            let metadata = fs::metadata(path)?;
            storage.permissions.push((
                path.into(),
                metadata.uid(),
                metadata.gid(),
                metadata.mode() & 0o7777,
            ));
            std::os::unix::fs::chown(path, None, Some(1000))?;
            fs::set_permissions(path, fs::Permissions::from_mode(0o664))?;
        }
        // Firmware failures must not reboot the recovery. Restore the original
        // policy only after all power clients and dependencies have stopped.
        fs::write(storage.modem.join("restart_level"), "RELATED")?;
        storage.policy_set = true;
        Ok(storage)
    }

    fn add_zram(&mut self, node: &Path, length: u64) -> Result<()> {
        let id: u32 = fs::read_to_string("/sys/class/zram-control/hot_add")?
            .trim()
            .parse()
            .context("allocate a private WLAN zram device")?;
        self.backings.push(Backing::Zram {
            id,
            node: node.to_owned(),
        });
        fs::write(format!("/sys/block/zram{id}/disksize"), length.to_string())?;
        let mount_node = CString::new(node.as_os_str().as_bytes())?;
        let device = zram_device(id)?;
        if unsafe { libc::mknod(mount_node.as_ptr(), libc::S_IFBLK | 0o600, device) } != 0 {
            return Err(io::Error::last_os_error()).context("create private WLAN zram node");
        }
        ensure!(
            skyward_block::size_bytes(node)? == length,
            "zram rounded the size of {}",
            node.display()
        );
        Ok(())
    }

    fn isolation(
        &self,
        rfs: bool,
        miui_vendor: bool,
    ) -> Result<Arc<dyn crate::services::Isolation>> {
        let mut nodes = Vec::new();
        for (name, backing) in PARTITIONS.iter().zip(&self.backings) {
            let meta = fs::metadata(backing.path())?;
            ensure!(
                meta.file_type().is_block_device() && backing.is_expected_device(meta.rdev()),
                "WLAN remote storage must use only its private RAM block devices"
            );
            nodes.push((
                CString::new(format!("/dev/block/bootdevice/by-name/{name}"))?,
                meta.rdev(),
            ));
        }
        Ok(Arc::new(Isolated {
            nodes,
            miui_vendor,
            persist: if rfs {
                Some(CString::new(format!("{HOME}/persist"))?)
            } else {
                None
            },
        }))
    }

    fn wait_for_remote_storage(&self, group: &crate::services::Group, path: &str) -> Result<()> {
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            if group.with_pid(path, |pid| {
                fs::read_dir(format!("/proc/{pid}/fd")).is_ok_and(|files| {
                    files.flatten().any(|fd| {
                        fs::metadata(fd.path()).is_ok_and(|m| {
                            m.file_type().is_block_device()
                                && self.backings.iter().any(|p| {
                                    fs::metadata(p.path()).is_ok_and(|l| l.rdev() == m.rdev())
                                })
                        })
                    })
                })
            }) == Some(true)
            {
                return Ok(());
            }
            ensure!(
                Instant::now() < until,
                "rmt_storage opened no RAM block device; modem not powered"
            );
            thread::sleep(Duration::from_millis(100));
        }
    }

    fn cleanup(&mut self) -> Result<()> {
        if !self.owned {
            return Ok(());
        }
        while let Some(backing) = self.backings.last() {
            backing.release()?;
            self.backings.pop();
        }
        if self.mounted {
            mount::umount(Path::new(HOME))?;
            self.mounted = false;
        }
        while let Some((path, uid, gid, mode)) = self.permissions.last() {
            std::os::unix::fs::chown(path, Some(*uid), Some(*gid))?;
            fs::set_permissions(path, fs::Permissions::from_mode(*mode))?;
            self.permissions.pop();
        }
        if self.policy_set {
            fs::write(self.modem.join("restart_level"), &self.restart)?;
            self.policy_set = false;
        }
        match fs::remove_dir(HOME) {
            Ok(()) => {
                self.owned = false;
                Ok(())
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                self.owned = false;
                Ok(())
            }
            Err(error) => Err(error).context("remove private WLAN RAM workspace"),
        }
    }
}

impl Drop for Storage {
    fn drop(&mut self) {
        if let Err(error) = self.cleanup() {
            let _ = skyward_sys::kmsg(&format!("could not release WLAN RAM storage: {error:#}"));
        }
    }
}

/// Everything is allocated before fork; enter() performs only syscalls.
struct Isolated {
    nodes: Vec<(CString, libc::dev_t)>,
    persist: Option<CString>,
    miui_vendor: bool,
}

impl crate::services::Isolation for Isolated {
    fn enter(&self) -> io::Result<()> {
        let done = |result| {
            if result == 0 {
                Ok(())
            } else {
                Err(io::Error::last_os_error())
            }
        };
        let null = std::ptr::null();
        unsafe {
            done(libc::unshare(libc::CLONE_NEWNS))?;
            done(libc::mount(
                null,
                c"/".as_ptr(),
                null,
                libc::MS_REC | libc::MS_PRIVATE,
                null.cast(),
            ))?;
            if self.miui_vendor {
                // /firmware can point to /vendor/firmware_mnt. Carry the real
                // modem mount into the MIUI vendor tree before hiding /vendor,
                // then include that child mount in the private vendor view.
                done(libc::mount(
                    c"/vendor/firmware_mnt".as_ptr(),
                    c"/system_root/vendor/firmware_mnt".as_ptr(),
                    null,
                    libc::MS_BIND,
                    null.cast(),
                ))?;
                done(libc::mount(
                    c"/system_root/vendor".as_ptr(),
                    c"/vendor".as_ptr(),
                    null,
                    libc::MS_BIND | libc::MS_REC,
                    null.cast(),
                ))?;
            }
            if !self.nodes.is_empty() {
                done(libc::mount(
                    c"tmpfs".as_ptr(),
                    c"/dev/block".as_ptr(),
                    c"tmpfs".as_ptr(),
                    libc::MS_NOSUID,
                    c"size=1m,mode=755".as_ptr().cast(),
                ))?;
                done(libc::mkdir(c"/dev/block/bootdevice".as_ptr(), 0o755))?;
                done(libc::mkdir(
                    c"/dev/block/bootdevice/by-name".as_ptr(),
                    0o755,
                ))?;
                for (path, device) in &self.nodes {
                    done(libc::mknod(path.as_ptr(), libc::S_IFBLK | 0o600, *device))?;
                }
            }
            if let Some(source) = &self.persist {
                done(libc::mount(
                    source.as_ptr(),
                    c"/mnt/vendor/persist".as_ptr(),
                    null,
                    libc::MS_BIND,
                    null.cast(),
                ))?;
            }
        }
        Ok(())
    }
}
