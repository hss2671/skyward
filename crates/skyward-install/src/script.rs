//! What an install script tells the recovery while it runs, a line at a
//! time over the pipe it is handed, as Android's recovery hears it; and the
//! progress bar those lines move.

use std::time::Duration;

/// The persistent scratch folder older block-image updaters expect the
/// recovery to prepare. The caller mounts the phone's real cache first:
/// putting this only on rootfs cannot retain an interrupted update's stash.
#[cfg(any(target_os = "android", test))]
pub(crate) fn prepare_cache_dir(cache: &std::path::Path) -> anyhow::Result<std::path::PathBuf> {
    use anyhow::Context;
    use std::os::unix::ffi::OsStrExt;

    let directory = cache.join("recovery");
    std::fs::create_dir_all(&directory)
        .with_context(|| format!("create {}", directory.display()))?;
    // An existing directory on a read-only cache also passes create_dir_all.
    // Refuse before the script can write firmware or boot partitions.
    let path = std::ffi::CString::new(directory.as_os_str().as_bytes())?;
    if unsafe { libc::access(path.as_ptr(), libc::W_OK | libc::X_OK) } != 0 {
        return Err(std::io::Error::last_os_error()).with_context(|| {
            format!("use {} for the install script's stash", directory.display())
        });
    }
    Ok(directory)
}

/// Recent statically linked Bionic updaters abort while initializing their
/// random state if this kernel cannot clear a private mapping after fork.
/// Detect the specific ELF diagnostic, not the ROM's Android version: old
/// vendor kernels may backport the syscall behavior, while newer ones may not.
#[cfg(any(target_os = "android", test))]
fn needs_wipe_on_fork(binary: &[u8]) -> bool {
    const DIAGNOSTIC: &[u8] = b"arc4random data MADV_WIPEONFORK failed";
    binary.len() >= 64
        && &binary[..7] == b"\x7fELF\x02\x01\x01"
        && u16::from_le_bytes([binary[18], binary[19]]) == 183
        && binary
            .windows(DIAGNOSTIC.len())
            .any(|window| window == DIAGNOSTIC)
}

/// Probe real behavior before installed services or partitions are released.
/// Never fake success or patch out the updater's random-state protection.
#[cfg(any(target_os = "android", test))]
pub(crate) fn check_kernel(binary: &[u8]) -> anyhow::Result<()> {
    use anyhow::Context;
    if !needs_wipe_on_fork(binary) {
        return Ok(());
    }
    // The numeric Linux UAPI value is stable, including with older NDKs.
    const MADV_WIPEONFORK: libc::c_int = 18;
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    anyhow::ensure!(
        page > 0,
        "cannot determine page size for installer kernel check"
    );
    let page = page as usize;
    let mapping = unsafe {
        libc::mmap(
            std::ptr::null_mut(),
            page,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
            -1,
            0,
        )
    };
    if mapping == libc::MAP_FAILED {
        return Err(std::io::Error::last_os_error())
            .context("allocate installer kernel-check mapping");
    }
    let result = unsafe { libc::madvise(mapping, page, MADV_WIPEONFORK) };
    let error = (result != 0).then(std::io::Error::last_os_error);
    unsafe {
        libc::munmap(mapping, page);
    }
    if let Some(error) = error {
        anyhow::bail!(
            "刷机包安装器需要 MADV_WIPEONFORK，但当前 recovery 内核无法提供（{error}）。需要支持该功能的兼容 recovery 内核，或由 ROM 维护者重编兼容安装器；本次尚未启动安装器。 / Installer requires MADV_WIPEONFORK; use a compatible recovery kernel or an updater rebuilt for this kernel. The installer has not been started."
        );
    }
    Ok(())
}

/// Refuse the known MIO-KITCHEN direct-write script before it touches any
/// partition if it has missing inputs or would write sparse data as raw.
/// This is a targeted compatibility check, not a shell parser.
#[cfg(any(target_os = "android", test))]
pub(crate) fn check_direct_super<R: std::io::Read + std::io::Seek>(
    binary: &[u8],
    zip: &mut zip::ZipArchive<R>,
) -> anyhow::Result<()> {
    use anyhow::Context;
    use std::io::Read;

    let Ok(text) = std::str::from_utf8(binary) else {
        return Ok(());
    };
    if !text.contains("M.K.C Recovery Flash Script")
        || !text.contains("| /tmp/bin/zstd -c -d >")
        || !text.lines().any(|line| {
            line.trim()
                == "package_extract_zstd \"images/super.img.zst\" \"/dev/block/by-name/super\""
        })
    {
        return Ok(());
    }

    let mut issues = Vec::new();
    for name in ["images/modem.img.zst", "images/vm-bootsys.img.zst"] {
        if text.contains(name) {
            match zip.by_name(name) {
                Ok(entry) if entry.is_file() && entry.size() != 0 => {}
                Ok(_) | Err(zip::result::ZipError::FileNotFound) => {
                    issues.push(format!("缺少有效的 {name}"))
                }
                Err(error) => return Err(error).with_context(|| format!("read {name}")),
            }
        }
    }
    let super_image = zip
        .by_name("images/super.img.zst")
        .context("open images/super.img.zst")?;
    let mut decoder =
        zstd::stream::read::Decoder::new(super_image).context("open super Zstandard stream")?;
    decoder
        .window_log_max(27)
        .context("limit super Zstandard preflight memory")?;
    let mut magic = [0; 4];
    decoder
        .read_exact(&mut magic)
        .context("read the decoded super image header")?;
    if u32::from_le_bytes(magic) == 0xed26_ff3a {
        issues.push("super 解压后为 Android sparse，但此脚本会直接按 raw 写入".into());
    }
    anyhow::ensure!(
        issues.is_empty(),
        "拒绝启动不兼容的刷机脚本：{}。本次尚未写入分区。",
        issues.join("；")
    );
    Ok(())
}

/// What a line the script wrote asks for.
#[derive(Debug, Clone, PartialEq)]
pub enum Request {
    /// The bar's next `share` is this step's, filled by itself over
    /// `seconds` when they are more than none, and by `set_progress`
    /// otherwise.
    Progress { share: f32, seconds: f32 },
    /// How far through its step the script is, 0 to 1.
    SetProgress(f32),
    /// A line to show the user. An empty one only ends the line before
    /// it, in the recoveries these scripts are written for.
    Print(String),
    /// Erase the cache partition once the script has succeeded.
    WipeCache,
    /// A line for the log alone.
    Log(String),
    /// Something a recovery with another kind of screen does, which this
    /// one takes note of: clear_display, enable_reboot or retry_update.
    Other(String),
}

/// The request in `line`, without its line ending; `None` for one this
/// recovery does not know, or whose numbers do not read.
pub fn parse(line: &str) -> Option<Request> {
    let line = line.trim_end_matches(['\r', '\n']);
    let (command, args) = line.split_once(' ').unwrap_or((line, ""));
    let numbers = || {
        args.split_whitespace()
            .map(|n| n.parse::<f32>().ok())
            .collect::<Option<Vec<f32>>>()
    };
    match command {
        "progress" => match numbers()?.as_slice() {
            [share, seconds] => Some(Request::Progress {
                share: *share,
                seconds: *seconds,
            }),
            _ => None,
        },
        "set_progress" => match numbers()?.as_slice() {
            [fraction] => Some(Request::SetProgress(*fraction)),
            _ => None,
        },
        // What follows the command shows as it was written, its leading
        // spaces too, as recoveries that run these scripts show it.
        "ui_print" => Some(Request::Print(args.to_string())),
        "wipe_cache" => Some(Request::WipeCache),
        "log" => Some(Request::Log(args.trim().to_string())),
        "clear_display" | "enable_reboot" | "retry_update" => {
            Some(Request::Other(command.to_string()))
        }
        _ => None,
    }
}

/// The bar as the script moves it: each `progress` begins a step after the
/// last one's, and a step goes forward only, by `set_progress` or by the
/// time it said it takes, whichever is further. A `set_progress` before any
/// step moves the whole bar.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Bar {
    start: f32,
    size: f32,
    fraction: f32,
    seconds: f32,
    /// When the step under way began, from when the script started.
    began: Duration,
    stepped: bool,
    /// How far a `set_progress` before any step moved the whole bar.
    loose: Option<f32>,
}

impl Bar {
    /// Hear a request at `at`, from when the script started; only those
    /// that move the bar change it.
    pub fn hear(&mut self, request: &Request, at: Duration) {
        match *request {
            Request::Progress { share, seconds } => {
                self.start += self.size;
                self.size = share.max(0.0);
                self.fraction = 0.0;
                self.seconds = seconds;
                self.began = at;
                self.stepped = true;
            }
            Request::SetProgress(fraction) if self.stepped => {
                self.fraction = self.fraction.max(fraction.clamp(0.0, 1.0))
            }
            Request::SetProgress(fraction) => self.loose = Some(fraction.clamp(0.0, 1.0)),
            _ => {}
        }
    }

    /// How far the bar is at `at`, 0 to 1; none before the script first
    /// moves it.
    pub fn share(&self, at: Duration) -> Option<f32> {
        if !self.stepped {
            return self.loose;
        }
        let timed = match self.seconds > 0.0 {
            true => (at.saturating_sub(self.began).as_secs_f32() / self.seconds).min(1.0),
            false => 0.0,
        };
        Some((self.start + self.fraction.max(timed) * self.size).clamp(0.0, 1.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIRECT_SUPER: &[u8] = b"M.K.C Recovery Flash Script\n| /tmp/bin/zstd -c -d >$2\npackage_extract_zstd \"images/super.img.zst\" \"/dev/block/by-name/super\"\n";

    fn super_archive(header: &[u8]) -> zip::ZipArchive<std::io::Cursor<Vec<u8>>> {
        use std::io::Write;
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        zip.start_file(
            "images/super.img.zst",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        zip.write_all(&zstd::encode_all(header, 1).unwrap())
            .unwrap();
        zip::ZipArchive::new(zip.finish().unwrap()).unwrap()
    }

    #[test]
    fn direct_super_rejects_sparse_and_missing_inputs() {
        let mut zip = super_archive(&0xed26_ff3au32.to_le_bytes());
        let mut script = DIRECT_SUPER.to_vec();
        script.extend_from_slice(
            b"package_extract_zstd images/modem.img.zst /dev/block/by-name/modem_a\n",
        );
        let error = check_direct_super(&script, &mut zip)
            .unwrap_err()
            .to_string();
        assert!(error.contains("Android sparse"));
        assert!(error.contains("images/modem.img.zst"));
    }

    #[test]
    fn direct_super_accepts_non_sparse_header_and_leaves_other_scripts_alone() {
        assert!(check_direct_super(DIRECT_SUPER, &mut super_archive(&[0; 4])).is_ok());
        assert!(check_direct_super(b"#!/sbin/sh\n", &mut super_archive(&[])).is_ok());
        assert!(check_direct_super(DIRECT_SUPER, &mut super_archive(&[])).is_err());
    }

    fn modern_bionic_updater() -> Vec<u8> {
        let mut binary = vec![0; 64];
        binary[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
        binary[18..20].copy_from_slice(&183u16.to_le_bytes());
        binary.extend_from_slice(b"arc4random data MADV_WIPEONFORK failed: %m\0");
        binary
    }

    #[test]
    fn kernel_preflight_only_matches_the_specific_arm64_bionic_elf() {
        let binary = modern_bionic_updater();
        assert!(needs_wipe_on_fork(&binary));
        assert!(!needs_wipe_on_fork(
            b"#!/sbin/sh\n# arc4random data MADV_WIPEONFORK failed"
        ));
        assert!(!needs_wipe_on_fork(&binary[..63]));
        let mut wrong_arch = binary.clone();
        wrong_arch[18..20].copy_from_slice(&62u16.to_le_bytes());
        assert!(!needs_wipe_on_fork(&wrong_arch));
        let mut old_elf = binary;
        old_elf.truncate(64);
        assert!(!needs_wipe_on_fork(&old_elf));
        assert!(check_kernel(&old_elf).is_ok());
    }

    #[test]
    fn modern_bionic_kernel_probe_reports_the_actual_host_capability() {
        // Either outcome is valid on a test host. Failure must explain the
        // required recovery kernel rather than silently ignoring madvise.
        if let Err(error) = check_kernel(&modern_bionic_updater()) {
            assert!(error.to_string().contains("MADV_WIPEONFORK"));
        }
    }

    #[test]
    fn a_script_cache_is_prepared_without_removing_an_existing_stash() {
        let cache = tempfile::tempdir().unwrap();
        let recovery = prepare_cache_dir(cache.path()).unwrap();
        assert!(recovery.is_dir());
        let stash = recovery.join("interrupted-update");
        std::fs::create_dir(&stash).unwrap();
        std::fs::write(stash.join("0"), b"needed to resume").unwrap();
        assert_eq!(prepare_cache_dir(cache.path()).unwrap(), recovery);
        assert_eq!(std::fs::read(stash.join("0")).unwrap(), b"needed to resume");
    }

    #[test]
    fn an_unusable_cache_directory_stops_preparation() {
        let cache = tempfile::tempdir().unwrap();
        let obstacle = cache.path().join("recovery");
        std::fs::write(&obstacle, b"keep this").unwrap();
        assert!(prepare_cache_dir(cache.path()).is_err());
        assert_eq!(std::fs::read(&obstacle).unwrap(), b"keep this");
    }

    #[test]
    fn requests_read_as_android_s_recovery_reads_them() {
        assert_eq!(
            parse("progress 0.5 10\n"),
            Some(Request::Progress {
                share: 0.5,
                seconds: 10.0
            })
        );
        assert_eq!(parse("set_progress 0.25"), Some(Request::SetProgress(0.25)));
        assert_eq!(
            parse("ui_print - Installing"),
            Some(Request::Print("- Installing".into()))
        );
        assert_eq!(
            parse("ui_print   *  Magisk  *\r\n"),
            Some(Request::Print("  *  Magisk  *".into())),
            "leading spaces stay"
        );
        assert_eq!(
            parse("ui_print"),
            Some(Request::Print(String::new())),
            "an empty one"
        );
        assert_eq!(parse("ui_print "), Some(Request::Print(String::new())));
        assert_eq!(parse("wipe_cache"), Some(Request::WipeCache));
        assert_eq!(
            parse("log E1001: Failed to update system image."),
            Some(Request::Log("E1001: Failed to update system image.".into()))
        );
        assert_eq!(
            parse("enable_reboot"),
            Some(Request::Other("enable_reboot".into()))
        );
    }

    #[test]
    fn what_does_not_read_asks_for_nothing() {
        assert_eq!(parse("progress 0.5"), None);
        assert_eq!(parse("progress half 10"), None);
        assert_eq!(parse("set_progress"), None);
        assert_eq!(parse("set_progress 0.1 0.2"), None);
        assert_eq!(parse("reboot_now"), None);
        assert_eq!(parse(""), None);
    }

    fn at(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    #[test]
    fn steps_follow_one_another_and_go_forward_only() {
        let mut bar = Bar::default();
        assert_eq!(bar.share(at(0)), None, "nothing until the script moves it");
        bar.hear(
            &Request::Progress {
                share: 0.5,
                seconds: 0.0,
            },
            at(0),
        );
        assert_eq!(bar.share(at(0)), Some(0.0));
        bar.hear(&Request::SetProgress(0.5), at(10));
        assert_eq!(bar.share(at(10)), Some(0.25));
        bar.hear(&Request::SetProgress(0.2), at(20));
        assert_eq!(bar.share(at(20)), Some(0.25), "it does not go back");
        bar.hear(
            &Request::Progress {
                share: 0.25,
                seconds: 0.0,
            },
            at(30),
        );
        bar.hear(&Request::SetProgress(1.0), at(40));
        assert_eq!(
            bar.share(at(40)),
            Some(0.75),
            "the second step begins where the first one's share ends"
        );
        bar.hear(
            &Request::Progress {
                share: 0.25,
                seconds: 0.0,
            },
            at(50),
        );
        bar.hear(&Request::SetProgress(2.0), at(60));
        assert_eq!(
            bar.share(at(60)),
            Some(1.0),
            "a fraction past the end stops at it"
        );
    }

    #[test]
    fn a_step_with_a_time_fills_by_itself() {
        let mut bar = Bar::default();
        bar.hear(
            &Request::Progress {
                share: 0.4,
                seconds: 10.0,
            },
            at(1_000),
        );
        assert_eq!(bar.share(at(6_000)), Some(0.2));
        bar.hear(&Request::SetProgress(0.75), at(6_000));
        assert_eq!(
            bar.share(at(6_000)),
            Some(0.3),
            "set further than the time has filled it"
        );
        assert_eq!(
            bar.share(at(30_000)),
            Some(0.4),
            "filled, it waits at the step's end"
        );
    }

    #[test]
    fn a_fraction_before_any_step_moves_the_whole_bar() {
        let mut bar = Bar::default();
        bar.hear(&Request::SetProgress(0.3), at(0));
        assert_eq!(bar.share(at(0)), Some(0.3));
        bar.hear(&Request::Print("- Done".into()), at(5));
        assert_eq!(bar.share(at(5)), Some(0.3), "printing moves nothing");
    }
}
