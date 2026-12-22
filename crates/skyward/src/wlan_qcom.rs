//! SDM845 WLAN firmware support, opted into by the device configuration.
//! The modem asks rmt_storage for writable storage even for Wi-Fi. Give it
//! private tmpfs copies and a mount namespace with no physical block paths.
//! Keep firmware services across WLAN toggles; stop power clients before
//! storage, and refuse installation if the modem cannot be shut down.

use anyhow::{Context, Result, ensure};
use skyward_block::{loopdev, mount};
use skyward_programs::secure::Started;
use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const HOME: &str = "/skyward/run/wlan-qcom";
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
pub fn start(programs: &[Started], libraries: Option<&Path>) -> Result<()> {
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
    let storage = Storage::prepare()?;
    *runtime = Some(Runtime {
        power: Default::default(),
        infrastructure: Default::default(),
        storage,
        ready: false,
    });
    let current = runtime.as_mut().expect("WLAN storage prepared");
    let result = (|| {
        let split = programs
            .iter()
            .position(|p| p.service.path == "/vendor/bin/pm-service")
            .context("WLAN modem power service is not configured")?;
        let block_view = current.storage.isolation(false)?;
        let rfs_view = current.storage.isolation(true)?;
        current.infrastructure =
            crate::services::start_group_with(&programs[..split], libraries, |s| {
                match s.path.as_str() {
                    "/vendor/bin/rmt_storage" => Some(block_view.clone()),
                    "/vendor/bin/tftp_server" => Some(rfs_view.clone()),
                    _ => None,
                }
            })?;
        // rmt_storage must have opened its private block devices before
        // pm-service can power the modem, whose requests arrive immediately.
        current.storage.wait_for_remote_storage()?;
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

pub fn stop_for_install() -> Result<()> {
    let mut runtime = RUNTIME.lock().expect("WLAN firmware state poisoned");
    if let Some(current) = runtime.as_mut() {
        current.stop()?;
        runtime.take();
    }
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
    loops: Vec<PathBuf>,
    modem: PathBuf,
    restart: String,
    permissions: Vec<(PathBuf, u32, u32, u32)>,
    mounted: bool,
    owned: bool,
    policy_set: bool,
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
    fn prepare() -> Result<Self> {
        let modem = fs::read_dir("/sys/bus/msm_subsys/devices")?
            .flatten()
            .map(|e| e.path())
            .find(|p| fs::read_to_string(p.join("name")).is_ok_and(|n| n.trim() == "modem"))
            .context("no SDM845 modem subsystem")?;
        ensure!(
            fs::read_to_string(modem.join("state"))?.trim() != "ONLINE",
            "modem is already online outside the WLAN session; restart recovery"
        );
        let restart = fs::read_to_string(modem.join("restart_level"))?;
        let mut storage = Self {
            loops: Vec::new(),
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
        mount::mount(
            Path::new("tmpfs"),
            Path::new(HOME),
            "tmpfs",
            &[
                "size=48m".into(),
                "mode=700".into(),
                "nosuid".into(),
                "nodev".into(),
                "noexec".into(),
            ],
        )?;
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
            let mut output = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&destination)?;
            let length = io::copy(
                &mut Read::by_ref(&mut input).take(MAX_PARTITION + 1),
                &mut output,
            )?;
            total += length;
            ensure!(
                length > 0 && length <= MAX_PARTITION && total <= MAX_TOTAL,
                "remote-storage copy exceeds its RAM limit"
            );
            drop(output);
            storage.loops.push(attach_ram(&destination)?);
            // Prove the loop worker can read its backing descriptor before
            // allowing any service to power the modem.
            let mut probe = [0_u8; 512];
            File::open(storage.loops.last().expect("RAM loop attached"))?
                .read_exact(&mut probe)
                .context("read WLAN RAM loop before powering modem")?;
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
        ] {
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

    fn isolation(&self, rfs: bool) -> Result<Arc<dyn crate::services::Isolation>> {
        let mut nodes = Vec::new();
        for (name, path) in PARTITIONS.iter().zip(&self.loops) {
            let meta = fs::metadata(path)?;
            ensure!(
                meta.file_type().is_block_device() && libc::major(meta.rdev()) == 7,
                "WLAN remote storage must use loop devices only"
            );
            nodes.push((
                CString::new(format!("/dev/block/bootdevice/by-name/{name}"))?,
                meta.rdev(),
            ));
        }
        Ok(Arc::new(Isolated {
            nodes,
            persist: if rfs {
                Some(CString::new(format!("{HOME}/persist"))?)
            } else {
                None
            },
        }))
    }

    fn wait_for_remote_storage(&self) -> Result<()> {
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(pid) = crate::services::running("/vendor/bin/rmt_storage")
                && let Ok(files) = fs::read_dir(format!("/proc/{pid}/fd"))
                && files.flatten().any(|fd| {
                    fs::metadata(fd.path()).is_ok_and(|m| {
                        m.file_type().is_block_device()
                            && self
                                .loops
                                .iter()
                                .any(|p| fs::metadata(p).is_ok_and(|l| l.rdev() == m.rdev()))
                    })
                })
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
        while let Some(path) = self.loops.last() {
            loopdev::detach(path)?;
            self.loops.pop();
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
