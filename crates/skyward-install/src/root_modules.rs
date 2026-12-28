//! Recovery-side ROOT module management, adapted from mariusarva/skyward-pudding
//! (v0.5.18, GPL-3.0). Modules remain owned by Magisk/KernelSU/APatch: only their
//! standard disable/remove markers are changed; installers run their own CLI.

use anyhow::{Context, Result, ensure};
use std::collections::BTreeMap;
use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleRow {
    pub id: String,
    pub name: String,
    pub note: String,
    pub about: String,
    pub enabled: bool,
    pub removing: bool,
    pub pending: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Manager {
    Magisk,
    KernelSu,
    APatch,
}

impl Manager {
    pub fn name(self) -> &'static str {
        match self {
            Self::Magisk => "Magisk",
            Self::KernelSu => "KernelSU",
            Self::APatch => "APatch",
        }
    }

    fn candidates(self, adb: &Path) -> Vec<PathBuf> {
        match self {
            Self::Magisk => vec![adb.join("magisk/magisk"), adb.join("magisk/magisk64")],
            Self::KernelSu => vec![adb.join("ksu/bin/ksud"), adb.join("ksud")],
            Self::APatch => vec![adb.join("apd"), adb.join("ap/bin/apd")],
        }
    }

    pub fn program(self, adb: &Path) -> Result<PathBuf> {
        self.candidates(adb)
            .into_iter()
            .find(|p| p.is_file())
            .with_context(|| format!("{} installer not found in {}", self.name(), adb.display()))
    }

    /// APatch's APM installer requires a completed Android boot. Do not fake
    /// sys.boot_completed or extract its packages directly in recovery.
    pub fn can_install_in_recovery(self) -> bool {
        self != Self::APatch
    }

    /// Arguments are passed directly to exec, never interpolated into a shell.
    pub fn arguments(self, zip: &Path) -> Result<Vec<std::ffi::OsString>> {
        let mut args: Vec<std::ffi::OsString> = match self {
            Self::Magisk => vec!["--install-module".into()],
            Self::KernelSu => vec!["module".into(), "install".into()],
            Self::APatch => anyhow::bail!(
                "APatch does not support installing APM modules in recovery; install this ZIP using APatch in Android"
            ),
        };
        args.push(zip.as_os_str().to_owned());
        Ok(args)
    }
}

#[path = "root_modules/recovery.rs"]
mod recovery;

pub fn managers(adb: &Path) -> Vec<Manager> {
    [Manager::Magisk, Manager::KernelSu, Manager::APatch]
        .into_iter()
        .filter(|m| m.program(adb).is_ok())
        .collect()
}

/// A data/adb tree. Directory descriptors pin every mutation to the inspected
/// module even if a path is replaced; neither directories nor marker files
/// are followed through symbolic links.
pub struct Store {
    adb: PathBuf,
}

impl Store {
    pub fn new(adb: impl Into<PathBuf>) -> Self {
        Self { adb: adb.into() }
    }

    pub fn read(&self) -> Result<Vec<ModuleRow>> {
        let mut found: BTreeMap<String, ModuleRow> = BTreeMap::new();
        for (name, pending) in [("modules", false), ("modules_update", true)] {
            let Some(base) = open_dir(&self.adb.join(name))? else {
                continue;
            };
            for entry in fs::read_dir(format!("/proc/self/fd/{}", base.as_raw_fd()))? {
                let entry = entry?;
                let Some(id) = entry.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                if !valid_id(&id) {
                    continue;
                }
                let dir = match child_dir(&base, &id) {
                    Ok(Some(dir)) => dir,
                    Ok(None) => continue,
                    // Ignore links and non-directories, not errors on real modules.
                    Err(e)
                        if e.downcast_ref::<std::io::Error>().is_some_and(|e| {
                            matches!(e.raw_os_error(), Some(libc::ELOOP | libc::ENOTDIR))
                        }) =>
                    {
                        continue;
                    }
                    Err(e) => return Err(e),
                };
                let Some(prop) = property(&dir)? else {
                    continue;
                };
                let field = |key: &str| {
                    prop.lines()
                        .filter_map(|line| line.trim().split_once('='))
                        .find(|(k, _)| k.trim() == key)
                        .map(|(_, v)| v.trim().to_string())
                        .unwrap_or_default()
                };
                let (title, version, author) = (field("name"), field("version"), field("author"));
                let note = [version, author]
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · ");
                let row = ModuleRow {
                    id: id.clone(),
                    name: if title.is_empty() { id.clone() } else { title },
                    note,
                    about: field("description"),
                    enabled: !exists_at(&dir, "disable")?,
                    removing: exists_at(&dir, "remove")?,
                    pending,
                };
                match found.get_mut(&id) {
                    Some(old) => {
                        old.pending |= pending;
                        old.removing |= row.removing;
                        old.enabled &= row.enabled;
                    }
                    None => {
                        found.insert(id, row);
                    }
                }
            }
        }
        let mut rows: Vec<_> = found.into_values().collect();
        rows.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then(a.id.cmp(&b.id))
        });
        Ok(rows)
    }

    pub fn switch(&self, id: &str, on: bool) -> Result<()> {
        self.mark(id, "disable", !on)
    }
    pub fn remove(&self, id: &str, remove: bool) -> Result<()> {
        self.mark(id, "remove", remove)
    }

    fn mark(&self, id: &str, flag: &str, set: bool) -> Result<()> {
        ensure!(valid_id(id), "invalid module directory name");
        let mut dirs = Vec::new();
        for name in ["modules", "modules_update"] {
            if let Some(base) = open_dir(&self.adb.join(name))?
                && let Some(dir) = child_dir(&base, id)?
            {
                ensure!(property(&dir)?.is_some(), "{id} has no module.prop");
                dirs.push(dir);
            }
        }
        ensure!(!dirs.is_empty(), "module {id} no longer exists");
        // APatch also sets ap/update for uninstall/undo. Preserve that signal,
        // including older APatch releases, without calling apd in recovery.
        let ap = if flag == "remove" && Manager::APatch.program(&self.adb).is_ok() {
            open_dir(&self.adb.join("ap"))?
        } else {
            None
        };
        if let Some(ap) = &ap {
            if let Some(mode) = mode_at(ap, "update")? {
                ensure!(
                    mode & libc::S_IFMT == libc::S_IFREG,
                    "APatch update marker is not a regular file"
                );
            }
        }
        // Check all marker types before changing either active or staged copy.
        for dir in &dirs {
            if let Some(mode) = mode_at(dir, flag)? {
                ensure!(
                    mode & libc::S_IFMT == libc::S_IFREG,
                    "{id}/{flag} is not a regular marker file"
                );
            }
        }
        for dir in dirs {
            write_marker(&dir, flag, set)?;
        }
        if let Some(ap) = ap {
            write_marker(&ap, "update", true)?;
        }
        Ok(())
    }
}

fn write_marker(dir: &File, flag: &str, set: bool) -> Result<()> {
    let name = CString::new(flag)?;
    if set {
        let fd = unsafe {
            libc::openat(
                dir.as_raw_fd(),
                name.as_ptr(),
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                0o644,
            )
        };
        if fd >= 0 {
            unsafe { File::from_raw_fd(fd) }.sync_all()?;
        } else {
            let e = std::io::Error::last_os_error();
            if e.kind() != ErrorKind::AlreadyExists {
                return Err(e.into());
            }
            ensure!(
                mode_at(dir, flag)?.is_some_and(|m| m & libc::S_IFMT == libc::S_IFREG),
                "module marker changed while being written"
            );
        }
    } else if unsafe { libc::unlinkat(dir.as_raw_fd(), name.as_ptr(), 0) } != 0 {
        let e = std::io::Error::last_os_error();
        if e.kind() != ErrorKind::NotFound {
            return Err(e.into());
        }
    }
    dir.sync_all()?;
    Ok(())
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && !id.starts_with('.')
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
}

fn open_dir(path: &Path) -> Result<Option<File>> {
    match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
    {
        Ok(dir) => Ok(Some(dir)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("open {}", path.display())),
    }
}

fn child_dir(base: &File, id: &str) -> Result<Option<File>> {
    let id = CString::new(id)?;
    let fd = unsafe {
        libc::openat(
            base.as_raw_fd(),
            id.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd >= 0 {
        return Ok(Some(unsafe { File::from_raw_fd(fd) }));
    }
    let e = std::io::Error::last_os_error();
    if e.kind() == ErrorKind::NotFound {
        Ok(None)
    } else {
        Err(e.into())
    }
}

fn property(dir: &File) -> Result<Option<String>> {
    let fd = unsafe {
        libc::openat(
            dir.as_raw_fd(),
            c"module.prop".as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        let e = std::io::Error::last_os_error();
        if e.kind() == ErrorKind::NotFound || e.raw_os_error() == Some(libc::ELOOP) {
            return Ok(None);
        }
        return Err(e.into());
    }
    let file = unsafe { File::from_raw_fd(fd) };
    if !file.metadata()?.is_file() {
        return Ok(None);
    }
    let mut text = String::new();
    file.take(65537).read_to_string(&mut text)?;
    ensure!(text.len() <= 65536, "module.prop exceeds 64 KiB");
    if text.trim().is_empty() {
        Ok(None)
    } else {
        Ok(Some(text))
    }
}

fn mode_at(dir: &File, name: &str) -> Result<Option<libc::mode_t>> {
    let name = CString::new(name)?;
    let mut st = std::mem::MaybeUninit::<libc::stat>::uninit();
    if unsafe {
        libc::fstatat(
            dir.as_raw_fd(),
            name.as_ptr(),
            st.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } == 0
    {
        return Ok(Some(unsafe { st.assume_init() }.st_mode));
    }
    let e = std::io::Error::last_os_error();
    if e.kind() == ErrorKind::NotFound {
        Ok(None)
    } else {
        Err(e.into())
    }
}
fn exists_at(dir: &File, name: &str) -> Result<bool> {
    Ok(mode_at(dir, name)?.is_some())
}

/// Reject ordinary ROM packages before invoking a ROOT module installer.
pub fn validate_zip(path: &Path) -> Result<()> {
    let file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    ensure!(
        file.metadata()?.is_file(),
        "a module package must be a regular file"
    );
    let mut zip = zip::ZipArchive::new(file).context("read module ZIP")?;
    let mut prop = zip
        .by_name("module.prop")
        .context("this ZIP has no module.prop at its root; it is not a ROOT module")?;
    ensure!(prop.size() <= 65536, "module.prop exceeds 64 KiB");
    let mut text = String::new();
    (&mut prop).take(65537).read_to_string(&mut text)?;
    ensure!(text.len() <= 65536, "module.prop exceeds 64 KiB");
    let id = text
        .lines()
        .find_map(|l| l.trim().strip_prefix("id="))
        .unwrap_or("")
        .trim();
    ensure!(valid_id(id), "module.prop has no valid id");
    Ok(())
}

#[cfg(target_os = "android")]
pub enum Event {
    Line(String),
    Ended(std::result::Result<String, String>),
}
#[cfg(target_os = "android")]
pub struct Worker {
    inner: skyward_sys::worker::Worker<Event>,
}
#[cfg(target_os = "android")]
impl Worker {
    pub fn start(path: PathBuf, manager: Manager) -> Result<Self> {
        let inner = skyward_sys::worker::Worker::start("root-modules", move |tell| {
            let end = run(&path, manager, &tell)
                .map(|()| manager.name().to_owned())
                .map_err(|e| format!("{e:#}"));
            tell.tell(Event::Ended(end));
        })?;
        Ok(Self { inner })
    }
    pub fn fd(&self) -> std::os::fd::RawFd {
        self.inner.fd()
    }
    pub fn events(&self) -> Vec<Event> {
        self.inner.events()
    }
}
#[cfg(target_os = "android")]
fn run(path: &Path, manager: Manager, tell: &skyward_sys::worker::Teller<Event>) -> Result<()> {
    use std::process::{Command, Stdio};
    validate_zip(path)?;
    let adb = Path::new("/data/adb");
    let mut recovery = if manager == Manager::KernelSu {
        Some(recovery::Install::prepare(adb, path)?)
    } else {
        None
    };
    let mut command = if let Some(install) = &recovery {
        tell.tell(Event::Line("KernelSU recovery installer: scripts run with BOOTMODE=false; changes take effect after reboot".into()));
        install.command()?
    } else {
        let program = manager.program(adb)?;
        let mut command = Command::new(program);
        command.args(manager.arguments(path)?);
        command
    };
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("start {} module installer", manager.name()))?;
    let readers: Vec<_> = [
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    ]
    .into_iter()
    .flatten()
    .map(|pipe| {
        let tell = tell.clone();
        std::thread::spawn(move || drain(pipe, &tell))
    })
    .collect();
    let status = child.wait()?;
    for reader in readers {
        let _ = reader.join();
    }
    ensure!(
        status.success(),
        "{} module installer exited with {status}; see the output log",
        manager.name()
    );
    if let Some(install) = recovery.as_mut() {
        install.finish()?;
    }
    Ok(())
}
#[cfg(target_os = "android")]
fn drain(mut pipe: Box<dyn Read + Send>, tell: &skyward_sys::worker::Teller<Event>) {
    let mut buf = [0; 4096];
    let mut line = Vec::new();
    let mut sent = 0;
    loop {
        let n = match pipe.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        for &b in &buf[..n] {
            if b == b'\n' {
                if sent < 2000 {
                    tell.tell(Event::Line(
                        String::from_utf8_lossy(&line)
                            .trim_end_matches('\r')
                            .to_owned(),
                    ));
                    sent += 1;
                }
                line.clear();
            } else if line.len() < 4096 {
                line.push(b);
            }
        }
    }
    if !line.is_empty() && sent < 2000 {
        tell.tell(Event::Line(String::from_utf8_lossy(&line).into_owned()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    fn module(adb: &Path, tree: &str, id: &str, name: &str) {
        let dir = adb.join(tree).join(id);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("module.prop"),
            format!("id={id}\nname={name}\nversion=v1\nauthor=Author\ndescription=Description\n"),
        )
        .unwrap();
    }
    #[test]
    fn installed_and_staged_modules_merge_and_flags_apply_to_both() {
        let root = tempfile::tempdir().unwrap();
        let adb = root.path();
        module(adb, "modules", "one", "One");
        module(adb, "modules_update", "one", "New One");
        module(adb, "modules_update", "two", "Two");
        let store = Store::new(adb);
        let rows = store.read().unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows[0].pending);
        assert_eq!(rows[0].name, "One");
        store.switch("one", false).unwrap();
        store.remove("one", true).unwrap();
        for tree in ["modules", "modules_update"] {
            assert!(adb.join(tree).join("one/disable").is_file());
            assert!(adb.join(tree).join("one/remove").is_file());
        }
        let row = store.read().unwrap().remove(0);
        assert!(!row.enabled && row.removing);
        store.switch("one", true).unwrap();
        store.remove("one", false).unwrap();
        let row = store.read().unwrap().remove(0);
        assert!(row.enabled && !row.removing);
    }
    #[test]
    fn symlinked_modules_and_properties_are_never_followed() {
        let root = tempfile::tempdir().unwrap();
        let adb = root.path().join("adb");
        module(&adb, "modules", "one", "One");
        symlink(root.path(), adb.join("modules/link")).unwrap();
        fs::create_dir(adb.join("modules/prop_link")).unwrap();
        fs::write(root.path().join("external"), "id=outside\nname=Outside").unwrap();
        symlink(
            root.path().join("external"),
            adb.join("modules/prop_link/module.prop"),
        )
        .unwrap();
        let store = Store::new(&adb);
        assert_eq!(store.read().unwrap().len(), 1);
        assert!(store.switch("link", false).is_err());
        assert!(!root.path().join("disable").exists());
    }
    #[test]
    fn markers_do_not_truncate_links_and_ids_cannot_escape() {
        let root = tempfile::tempdir().unwrap();
        let adb = root.path();
        module(adb, "modules", "one", "One");
        let outside = adb.join("outside");
        fs::write(&outside, "keep").unwrap();
        symlink(&outside, adb.join("modules/one/disable")).unwrap();
        let store = Store::new(adb);
        assert!(store.switch("one", false).is_err());
        assert!(store.switch("one", true).is_err());
        for id in ["../outside", "/tmp", ".", "", "one/other"] {
            assert!(store.remove(id, true).is_err());
        }
        assert_eq!(fs::read_to_string(outside).unwrap(), "keep");
        assert!(store.remove("missing", true).is_err());
    }
    #[test]
    fn a_missing_tree_is_empty_but_an_unreadable_tree_is_not_hidden() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::new(root.path());
        assert!(store.read().unwrap().is_empty());
        fs::write(root.path().join("modules"), b"not a directory").unwrap();
        assert!(store.read().is_err());
    }
    #[test]
    fn module_zip_is_distinguished_from_rom_and_bad_module_ids() {
        use std::io::Write;
        let root = tempfile::tempdir().unwrap();
        for (name, property, good) in [
            ("module.zip", Some("id=hello\nname=Hello\n"), true),
            ("rom.zip", None, false),
            ("bad.zip", Some("id=../escape\n"), false),
        ] {
            let path = root.path().join(name);
            let mut zip = zip::ZipWriter::new(File::create(&path).unwrap());
            zip.start_file(
                if property.is_some() {
                    "module.prop"
                } else {
                    "payload.bin"
                },
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
            zip.write_all(property.unwrap_or("payload").as_bytes())
                .unwrap();
            zip.finish().unwrap();
            assert_eq!(validate_zip(&path).is_ok(), good);
        }
    }
    #[test]
    fn manager_selection_is_explicit_and_paths_are_single_arguments() {
        let root = tempfile::tempdir().unwrap();
        let adb = root.path();
        fs::create_dir_all(adb.join("ksu/bin")).unwrap();
        fs::write(adb.join("ksu/bin/ksud"), b"").unwrap();
        assert_eq!(managers(adb), [Manager::KernelSu]);
        fs::create_dir_all(adb.join("magisk")).unwrap();
        fs::write(adb.join("magisk/magisk"), b"").unwrap();
        assert_eq!(managers(adb), [Manager::Magisk, Manager::KernelSu]);
        assert_eq!(
            Manager::Magisk
                .arguments(Path::new("/sdcard/a ; b.zip"))
                .unwrap(),
            ["--install-module", "/sdcard/a ; b.zip"]
        );
    }

    #[test]
    fn apatch_detection_supports_both_paths_but_refuses_recovery_install() {
        let root = tempfile::tempdir().unwrap();
        let adb = root.path();
        fs::create_dir_all(adb.join("ap/bin")).unwrap();
        fs::write(adb.join("apd"), b"apd").unwrap();
        assert_eq!(managers(adb), [Manager::APatch]);
        assert_eq!(Manager::APatch.name(), "APatch");
        assert_eq!(Manager::APatch.program(adb).unwrap(), adb.join("apd"));
        fs::remove_file(adb.join("apd")).unwrap();
        fs::write(adb.join("ap/bin/apd"), b"apd").unwrap();
        assert_eq!(
            Manager::APatch.program(adb).unwrap(),
            adb.join("ap/bin/apd")
        );
        assert!(!Manager::APatch.can_install_in_recovery());
        assert!(Manager::Magisk.can_install_in_recovery());
        assert!(Manager::KernelSu.can_install_in_recovery());
        let error = Manager::APatch
            .arguments(Path::new("/sdcard/apm.zip"))
            .unwrap_err()
            .to_string();
        assert!(error.contains("Android") && error.contains("recovery"));
        assert_eq!(
            Manager::KernelSu
                .arguments(Path::new("/sdcard/a ; b.zip"))
                .unwrap(),
            ["module", "install", "/sdcard/a ; b.zip"]
        );
        fs::create_dir_all(adb.join("magisk")).unwrap();
        fs::write(adb.join("magisk/magisk"), b"").unwrap();
        fs::create_dir_all(adb.join("ksu/bin")).unwrap();
        fs::write(adb.join("ksu/bin/ksud"), b"").unwrap();
        assert_eq!(
            managers(adb),
            [Manager::Magisk, Manager::KernelSu, Manager::APatch]
        );
    }
    #[test]
    fn apm_markers_and_update_signal_are_written_without_touching_kpm() {
        let root = tempfile::tempdir().unwrap();
        let adb = root.path();
        fs::create_dir_all(adb.join("ap/kpm/kernel-module")).unwrap();
        fs::write(
            adb.join("ap/kpm/kernel-module/module.prop"),
            b"id=kernel-module\n",
        )
        .unwrap();
        fs::write(adb.join("apd"), b"apd").unwrap();
        module(adb, "modules", "apm", "APM");
        module(adb, "modules_update", "apm", "APM new");
        let store = Store::new(adb);
        assert_eq!(store.read().unwrap().len(), 1);
        store.switch("apm", false).unwrap();
        assert!(!adb.join("ap/update").exists());
        store.remove("apm", true).unwrap();
        assert!(adb.join("ap/update").is_file());
        for tree in ["modules", "modules_update"] {
            assert!(adb.join(tree).join("apm/remove").is_file());
        }
        fs::remove_file(adb.join("ap/update")).unwrap();
        store.remove("apm", false).unwrap();
        assert!(adb.join("ap/update").is_file());
        for tree in ["modules", "modules_update"] {
            assert!(!adb.join(tree).join("apm/remove").exists());
        }
        assert!(!adb.join("ap/kpm/kernel-module/disable").exists());
        assert!(!adb.join("ap/kpm/kernel-module/remove").exists());
    }
    #[test]
    fn apatch_update_links_are_rejected_before_changing_module_flags() {
        let root = tempfile::tempdir().unwrap();
        let adb = root.path();
        fs::create_dir(adb.join("ap")).unwrap();
        fs::write(adb.join("apd"), b"apd").unwrap();
        module(adb, "modules", "one", "One");
        let outside = adb.join("outside");
        fs::write(&outside, b"keep").unwrap();
        symlink(&outside, adb.join("ap/update")).unwrap();
        assert!(Store::new(adb).remove("one", true).is_err());
        assert!(!adb.join("modules/one/remove").exists());
        assert_eq!(fs::read_to_string(outside).unwrap(), "keep");
    }
    #[test]
    fn orphaned_apd_does_not_block_other_managers_module_removal() {
        let root = tempfile::tempdir().unwrap();
        let adb = root.path();
        fs::write(adb.join("apd"), b"old apd").unwrap();
        module(adb, "modules", "one", "One");
        Store::new(adb).remove("one", true).unwrap();
        assert!(adb.join("modules/one/remove").is_file());
        assert!(!adb.join("ap").exists());
    }
}
