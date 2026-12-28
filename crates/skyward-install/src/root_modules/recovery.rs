//! KernelSU's shell installer running in a recovery mount namespace. Its Android
//! daemon intentionally requires boot completion, so it is not our entry point.
#![cfg(any(target_os = "android", test))]
use super::*;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

const INSTALLER: &str = include_str!("../../assets/root-modules/kernelsu-installer.sh");
const ADAPTER: &str = include_str!("../../assets/root-modules/recovery.sh");

pub(super) struct Install {
    adb: PathBuf,
    id: String,
    work: PathBuf,
    saved: bool,
    committed: bool,
    armed: bool,
    busybox: PathBuf,
}

fn directory(path: &Path) -> Result<File> {
    if !path.try_exists()? {
        fs::create_dir(path)?;
    }
    open_dir(path)?.with_context(|| format!("open {}", path.display()))
}

fn prop_field<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines()
        .filter_map(|l| l.trim().split_once('='))
        .find(|(k, _)| k.trim() == key)
        .map(|(_, v)| v.trim())
}

fn module_id(path: &Path) -> Result<String> {
    validate_zip(path)?;
    let mut zip = zip::ZipArchive::new(File::open(path)?)?;
    let mut prop = String::new();
    zip.by_name("module.prop")?.read_to_string(&mut prop)?;
    ensure!(
        prop_field(&prop, "metamodule").is_none_or(|v| !matches!(v, "1" | "true")),
        "install KernelSU metamodules from Android; recovery supports standard modules"
    );
    let id = prop_field(&prop, "id")
        .context("module ID is missing")?
        .to_owned();
    // Check the entire directory before any shell extracts the package.
    let mut total = 0u64;
    for i in 0..zip.len() {
        let mut file = zip.by_index(i)?;
        ensure!(
            file.enclosed_name().is_some() && !file.name().contains(['\\', '\n', '\r']),
            "unsafe module ZIP path"
        );
        total = total
            .checked_add(file.size())
            .context("module ZIP size overflow")?;
        ensure!(
            total <= 4 * 1024 * 1024 * 1024,
            "module ZIP exceeds 4 GiB unpacked"
        );
        ensure!(
            !Path::new(file.name())
                .components()
                .any(|c| c == std::path::Component::ParentDir),
            "parent traversal in module ZIP"
        );
        if file.is_symlink() {
            let mut target = String::new();
            (&mut file).take(4097).read_to_string(&mut target)?;
            ensure!(
                target.len() <= 4096 && !Path::new(&target).is_absolute(),
                "unsafe module symlink"
            );
            let mut depth = Path::new(file.name())
                .parent()
                .map_or(0, |p| p.components().count());
            for c in Path::new(&target).components() {
                match c {
                    std::path::Component::ParentDir => {
                        ensure!(depth > 0, "module symlink escapes its directory");
                        depth -= 1;
                    }
                    std::path::Component::Normal(_) => depth += 1,
                    std::path::Component::CurDir => {}
                    _ => anyhow::bail!("unsafe module symlink"),
                }
            }
        }
    }
    Ok(id)
}

impl Install {
    pub(super) fn prepare(adb: &Path, zip: &Path) -> Result<Self> {
        let id = module_id(zip)?;
        Manager::KernelSu.program(adb)?;
        let busybox = adb.join("ksu/bin/busybox");
        ensure!(
            busybox.is_file(),
            "KernelSU BusyBox is missing; open KernelSU in Android once first"
        );
        let _adb = open_dir(adb)?.context("data/adb is not open")?;
        // Custom metamodule installers require Android hooks. Never silently bypass them.
        ensure!(
            !adb.join("metamodule").try_exists()?,
            "KernelSU metamodule detected; install this module in Android"
        );
        for m in Store::new(adb).read()? {
            for tree in ["modules", "modules_update"] {
                let path = adb.join(tree).join(&m.id);
                if let Some(dir) = open_dir(&path)? {
                    if let Some(prop) = property(&dir)? {
                        ensure!(
                            prop_field(&prop, "metamodule")
                                .is_none_or(|v| !matches!(v, "1" | "true")),
                            "KernelSU metamodule detected; use its Android installer"
                        );
                    }
                }
            }
        }
        for tree in ["modules", "modules_update"] {
            let dir = directory(&adb.join(tree))?;
            if let Some(module) = child_dir(&dir, &id)? {
                ensure!(
                    property(&module)?.is_some(),
                    "existing module has no module.prop"
                );
                for flag in ["disable", "remove", "update"] {
                    ensure!(
                        mode_at(&module, flag)?.is_none_or(|m| m & libc::S_IFMT == libc::S_IFREG),
                        "invalid module marker {flag}"
                    );
                }
            }
        }
        let work = adb.join(".skyward-module-stage");
        // Acquire scratch before constructing the cleanup guard. Failure must not
        // remove another operation's backup or the existing pending module.
        fs::create_dir(&work)
            .context("prepare module scratch; a previous interrupted install may need recovery")?;
        let mut i = Self {
            adb: adb.into(),
            id,
            work,
            saved: false,
            committed: false,
            armed: false,
            busybox,
        };
        fs::set_permissions(&i.work, fs::Permissions::from_mode(0o700))?;
        // Use a private copy so MTP/OTG changes cannot replace a validated archive.
        fs::copy(zip, i.work.join("module.zip"))?;
        ensure!(
            module_id(&i.work.join("module.zip"))? == i.id,
            "module ZIP changed during copy"
        );
        fs::create_dir(i.work.join("tmp"))?;
        let mut script = File::create(i.work.join("install.sh"))?;
        writeln!(script, "{INSTALLER}\n{ADAPTER}")?;
        script.sync_all()?;
        let stage = i.stage();
        if stage.try_exists()? {
            fs::rename(&stage, i.work.join("previous"))?;
            i.saved = true;
        }
        i.armed = true;
        Ok(i)
    }

    fn stage(&self) -> PathBuf {
        self.adb.join("modules_update").join(&self.id)
    }

    pub(super) fn command(&self) -> Result<Command> {
        let mut command = Command::new(&self.busybox);
        command
            .args(["sh"])
            .arg(self.work.join("install.sh"))
            .env("ASH_STANDALONE", "1")
            .env("BOOTMODE", "false")
            .env("KSU", "true")
            .env("SKYWARD_ADB", &self.adb)
            .env("SKYWARD_MODULE_ID", &self.id)
            .env("SKYWARD_MODULE_ROOT", self.adb.join("modules_update"))
            .env("SKYWARD_TMP", self.work.join("tmp"))
            .env("ZIPFILE", self.work.join("module.zip"))
            .env(
                "PATH",
                "/data/adb/ksu/bin:/system/bin:/system/xbin:/vendor/bin",
            )
            .env("KSU_MODULE", &self.id)
            .current_dir("/");
        #[cfg(target_os = "android")]
        {
            let system = [
                "/mnt/system/system",
                "/mnt/system",
                "/system_root/system",
                "/system",
            ]
            .into_iter()
            .map(Path::new)
            .find(|p| p.join("build.prop").is_file())
            .context("installed Android system is not mounted; open data first")?;
            command.env("SKYWARD_SYSTEM", system);
            // Actual kernel/userspace versions, never recovery's API or invented KSU versions.
            let program = Manager::KernelSu.program(&self.adb)?;
            let output = Command::new(&program).args(["debug", "info"]).output()?;
            if output.status.success() {
                for (field, env) in [
                    ("version", "KSU_KERNEL_VER_CODE"),
                    ("uapi_version", "KSU_UAPI_VER"),
                    ("runtime_mode", "KSU_RUNTIME_MODE"),
                    ("late_load", "KSU_LATE_LOAD"),
                ] {
                    if let Some(value) = String::from_utf8_lossy(&output.stdout)
                        .lines()
                        .filter_map(|l| l.split_once(':'))
                        .find(|(k, _)| *k == field)
                        .map(|(_, v)| v.trim().to_owned())
                    {
                        command.env(
                            env,
                            if field == "late_load" {
                                if value == "true" {
                                    "1".into()
                                } else {
                                    "0".into()
                                }
                            } else {
                                value
                            },
                        );
                    }
                }
            }
            let output = Command::new(&program).arg("--version").output()?;
            if output.status.success() {
                command.env("KSU_VER", String::from_utf8_lossy(&output.stdout).trim());
            }
            let output = Command::new(&program).args(["debug", "version"]).output()?;
            if output.status.success() {
                if let Some(code) = String::from_utf8_lossy(&output.stdout)
                    .split_whitespace()
                    .find(|v| v.bytes().all(|b| b.is_ascii_digit()))
                {
                    command.env("KSU_VER_CODE", code);
                }
            }
            use std::os::unix::process::CommandExt;
            unsafe {
                command.pre_exec(|| {
                    if libc::unshare(libc::CLONE_NEWNS) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    if libc::mount(
                        std::ptr::null(),
                        c"/".as_ptr(),
                        std::ptr::null(),
                        (libc::MS_REC | libc::MS_PRIVATE) as _,
                        std::ptr::null(),
                    ) != 0
                    {
                        return Err(std::io::Error::last_os_error());
                    }
                    libc::umask(0o022);
                    Ok(())
                });
            }
        }
        Ok(command)
    }

    pub(super) fn finish(&mut self) -> Result<()> {
        let stage =
            open_dir(&self.stage())?.context("installer did not produce a staged module")?;
        let prop = property(&stage)?.context("installed module.prop is missing")?;
        ensure!(
            prop_field(&prop, "id") == Some(self.id.as_str()),
            "installed module ID changed"
        );
        let active_base = directory(&self.adb.join("modules"))?;
        let active = if let Some(dir) = child_dir(&active_base, &self.id)? {
            dir
        } else {
            fs::create_dir(self.adb.join("modules").join(&self.id))?;
            child_dir(&active_base, &self.id)?.context("create module placeholder")?
        };
        for dir in [&active, &stage] {
            for flag in ["disable", "remove", "update"] {
                ensure!(
                    mode_at(dir, flag)?.is_none_or(|m| m & libc::S_IFMT == libc::S_IFREG),
                    "invalid module marker {flag}"
                );
            }
        }
        if property(&active)?.is_none() {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .custom_flags(libc::O_NOFOLLOW)
                .open(self.adb.join("modules").join(&self.id).join("module.prop"))?;
            file.write_all(prop.as_bytes())?;
            file.sync_all()?;
        }
        write_marker(&active, "update", true)?;
        for dir in [&active, &stage] {
            for flag in ["disable", "remove"] {
                write_marker(dir, flag, false)?;
            }
        }
        stage.sync_all()?;
        self.committed = true;
        Ok(())
    }
}
impl Drop for Install {
    fn drop(&mut self) {
        if self.armed && !self.committed {
            let stage = self.stage();
            if fs::symlink_metadata(&stage).is_ok() {
                let _ = fs::remove_dir_all(&stage);
            }
            if self.saved && fs::rename(self.work.join("previous"), &stage).is_err() {
                // Keep the only backup if rollback cannot finish.
                return;
            }
        }
        let _ = fs::remove_dir_all(&self.work);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let adb = tmp.path().join("adb");
        fs::create_dir_all(adb.join("ksu/bin")).unwrap();
        fs::write(adb.join("ksud"), b"daemon").unwrap();
        fs::write(adb.join("ksu/bin/busybox"), b"busybox").unwrap();
        let zip = tmp.path().join("module ; test.zip");
        let mut z = zip::ZipWriter::new(File::create(&zip).unwrap());
        z.start_file("module.prop", zip::write::SimpleFileOptions::default())
            .unwrap();
        z.write_all(b"id=test\nname=Test\n").unwrap();
        z.finish().unwrap();
        let scratch = tmp.path().join("run");
        fs::create_dir(&scratch).unwrap();
        (tmp, adb, zip, scratch)
    }
    fn staged(adb: &Path, contents: &str) {
        let dir = adb.join("modules_update/test");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("module.prop"), "id=test\nname=Test\n").unwrap();
        fs::write(dir.join("content"), contents).unwrap();
    }
    #[test]
    fn failure_restores_previous_pending_module_and_leaves_active_untouched() {
        let (_tmp, adb, zip, _scratch) = fixture();
        staged(&adb, "old");
        fs::create_dir_all(adb.join("modules/test")).unwrap();
        fs::write(
            adb.join("modules/test/module.prop"),
            "id=test\nname=Active\n",
        )
        .unwrap();
        let active = fs::read(adb.join("modules/test/module.prop")).unwrap();
        {
            let i = Install::prepare(&adb, &zip).unwrap();
            assert!(i.saved);
            assert!(!i.stage().exists());
            staged(&adb, "broken");
        }
        assert_eq!(
            fs::read_to_string(adb.join("modules_update/test/content")).unwrap(),
            "old"
        );
        assert_eq!(
            fs::read(adb.join("modules/test/module.prop")).unwrap(),
            active
        );
        assert!(!adb.join(".skyward-module-stage").exists());
    }
    #[test]
    fn success_keeps_staged_files_and_marks_update_without_running_service() {
        let (_tmp, adb, zip, _scratch) = fixture();
        staged(&adb, "old");
        fs::create_dir_all(adb.join("modules/test")).unwrap();
        fs::write(
            adb.join("modules/test/module.prop"),
            "id=test\nname=Active\n",
        )
        .unwrap();
        fs::write(adb.join("modules/test/disable"), "").unwrap();
        fs::write(adb.join("modules/test/remove"), "").unwrap();
        let mut i = Install::prepare(&adb, &zip).unwrap();
        staged(&adb, "new");
        i.finish().unwrap();
        drop(i);
        assert_eq!(
            fs::read_to_string(adb.join("modules_update/test/content")).unwrap(),
            "new"
        );
        assert!(adb.join("modules/test/update").is_file());
        assert!(!adb.join("modules/test/disable").exists());
        assert!(!adb.join("modules/test/remove").exists());
        assert!(!adb.join(".skyward-module-stage").exists());
    }
    #[test]
    fn stale_scratch_and_zip_copy_errors_never_delete_pending_modules() {
        let (_tmp, adb, zip, _scratch) = fixture();
        staged(&adb, "old");
        let work = adb.join(".skyward-module-stage");
        fs::create_dir(&work).unwrap();
        fs::write(work.join("backup"), "keep").unwrap();
        assert!(Install::prepare(&adb, &zip).is_err());
        assert_eq!(fs::read_to_string(work.join("backup")).unwrap(), "keep");
        assert_eq!(
            fs::read_to_string(adb.join("modules_update/test/content")).unwrap(),
            "old"
        );
    }
    #[test]
    fn symlinked_staging_is_rejected_before_work_is_created() {
        let (_tmp, adb, zip, _scratch) = fixture();
        let outside = _scratch.join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("keep"), "keep").unwrap();
        symlink(&outside, adb.join("modules_update")).unwrap();
        assert!(Install::prepare(&adb, &zip).is_err());
        assert!(outside.join("keep").exists());
        assert!(!adb.join(".skyward-module-stage").exists());
    }
    #[test]
    fn command_uses_the_validated_copy_and_explicit_recovery_mode() {
        let (_tmp, adb, zip, _scratch) = fixture();
        let i = Install::prepare(&adb, &zip).unwrap();
        let command = i.command().unwrap();
        let env: BTreeMap<_, _> = command.get_envs().collect();
        assert_eq!(
            env.get(std::ffi::OsStr::new("BOOTMODE")).unwrap().unwrap(),
            "false"
        );
        assert_eq!(
            env.get(std::ffi::OsStr::new("KSU")).unwrap().unwrap(),
            "true"
        );
        assert!(i.work.join("module.zip").is_file());
        assert!(INSTALLER.contains("local MODDIRNAME=modules_update"));
        assert!(ADAPTER.contains(".replace"));
        assert!(!ADAPTER.contains("sys.boot_completed"));
    }
    #[test]
    fn invalid_zip_and_metamodules_are_refused_before_modification() {
        let (_tmp, adb, zip, _scratch) = fixture();
        staged(&adb, "old");
        let mut z = zip::ZipWriter::new(File::create(&zip).unwrap());
        z.start_file("module.prop", zip::write::SimpleFileOptions::default())
            .unwrap();
        z.write_all(b"id=test\nmetamodule=1\n").unwrap();
        z.finish().unwrap();
        assert!(Install::prepare(&adb, &zip).is_err());
        assert_eq!(
            fs::read_to_string(adb.join("modules_update/test/content")).unwrap(),
            "old"
        );
    }
}
