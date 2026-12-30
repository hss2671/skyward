//! Recovery preferences live on /metadata by default, or on a physical
//! /cache partition where explicitly configured. Both are available before
//! userdata is opened. WLAN passwords are only persisted on /metadata.

use anyhow::{Context, Result};
use skyward_block::mount;
use skyward_config::SettingsStorage;
use skyward_net::saved::SavedNetworks;
use skyward_ui::settings::{Kept, Settings};
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

fn settings_file(storage: SettingsStorage) -> &'static str {
    match storage {
        SettingsStorage::Metadata => "/metadata/skyward/settings.json",
        SettingsStorage::Cache => "/cache/skyward/settings.json",
    }
}

/// The networks joined. Their passwords are in it, so it is root's alone
/// to read and to write.
const NETWORKS: &str = "/metadata/skyward/networks.json";
const NETWORKS_MODE: u32 = 0o600;

/// What the settings file holds. The recovery starts as well where it
/// cannot be read, as with /metadata damaged, so why goes to the kernel
/// log.
pub fn read(storage: SettingsStorage) -> Result<Kept> {
    match with_storage(storage, || read_file(settings_file(storage))) {
        Ok(kept) => Ok(kept),
        Err(e) => {
            skyward_sys::kmsg(&format!("the settings were not read: {e:#}"))?;
            Ok(Kept::Unreadable)
        }
    }
}

fn read_file(file: &str) -> Result<Kept> {
    match fs::read_to_string(file) {
        Ok(text) => match Settings::read(&text) {
            Ok(settings) => Ok(Kept::Held(Box::new(settings))),
            Err(e) => {
                skyward_sys::kmsg(&format!(
                    "{file} does not read as settings, and is written afresh: {e:#}"
                ))?;
                Ok(Kept::Nothing)
            }
        },
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Kept::Nothing),
        Err(e) => Err(e).with_context(|| format!("read {file}")),
    }
}

/// What the file of networks holds, read as the settings are.
pub fn read_networks(storage: SettingsStorage) -> Result<Kept<SavedNetworks>> {
    if storage == SettingsStorage::Cache {
        // The keeper leaves the file alone; networks still work in this session.
        return Ok(Kept::Unreadable);
    }
    match with_storage(storage, read_networks_file) {
        Ok(kept) => Ok(kept),
        Err(e) => {
            skyward_sys::kmsg(&format!("the networks kept were not read: {e:#}"))?;
            Ok(Kept::Unreadable)
        }
    }
}

fn read_networks_file() -> Result<Kept<SavedNetworks>> {
    match fs::read_to_string(NETWORKS) {
        Ok(text) => match SavedNetworks::read(&text) {
            Ok(networks) => Ok(Kept::Held(Box::new(networks))),
            Err(e) => {
                skyward_sys::kmsg(&format!(
                    "{NETWORKS} does not read as networks, and is written afresh: {e:#}"
                ))?;
                Ok(Kept::Nothing)
            }
        },
        // A file is written even with no network to keep, so that one
        // missing later tells of a /metadata made afresh.
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Kept::Nothing),
        Err(e) => Err(e).with_context(|| format!("read {NETWORKS}")),
    }
}

/// Write `settings` whole: into a file beside theirs, flushed, then moved
/// over it, with /metadata writable only meanwhile.
pub fn write(storage: SettingsStorage, settings: &Settings) -> Result<()> {
    write_whole(storage, settings_file(storage), &settings.text(), None)
}

/// Write `networks` whole, as the settings are written, into a file no one
/// but root reads.
pub fn write_networks(storage: SettingsStorage, networks: &SavedNetworks) -> Result<()> {
    anyhow::ensure!(
        storage == SettingsStorage::Metadata,
        "WLAN networks are only persisted on /metadata"
    );
    write_whole(storage, NETWORKS, &networks.text(), Some(NETWORKS_MODE))
}

fn write_whole(storage: SettingsStorage, file: &str, text: &str, mode: Option<u32>) -> Result<()> {
    with_storage(storage, || {
        if storage == SettingsStorage::Cache {
            return write_file(file, text, mode);
        }
        skyward_vab::metadata_writable(true)?;
        let wrote = write_file(file, text, mode);
        let back = skyward_vab::metadata_writable(false);
        wrote?;
        back
    })
}

/// Write `text` into a file beside `file`, then move it over `file`. With a
/// `mode`, the file is made anew with it, so that what an earlier write
/// left behind lends it no other.
fn write_file(file: &str, text: &str, mode: Option<u32>) -> Result<()> {
    let writing = format!("{file}.new");
    let folder = Path::new(file)
        .parent()
        .context("the settings file needs a parent folder")?;
    fs::create_dir_all(folder).with_context(|| format!("make {}", folder.display()))?;
    let mut made = match mode {
        None => File::create(&writing).with_context(|| format!("make {writing}"))?,
        Some(mode) => {
            match fs::remove_file(&writing) {
                Err(e) if e.kind() != ErrorKind::NotFound => {
                    return Err(e).with_context(|| format!("take away {writing}"));
                }
                _ => {}
            }
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(mode)
                .open(&writing)
                .with_context(|| format!("make {writing}"))?
        }
    };
    made.write_all(text.as_bytes())
        .with_context(|| format!("write {writing}"))?;
    made.sync_all()
        .with_context(|| format!("write {writing}"))?;
    fs::rename(&writing, file).with_context(|| format!("move {writing} over {file}"))?;
    File::open(folder)
        .and_then(|handle| handle.sync_all())
        .with_context(|| format!("write {}", folder.display()))
}

/// Use an existing mount or mount from the recovery table for this operation.
fn with_storage<T>(storage: SettingsStorage, work: impl FnOnce() -> Result<T>) -> Result<T> {
    let (name, point) = match storage {
        SettingsStorage::Metadata => ("metadata", "/metadata"),
        SettingsStorage::Cache => ("cache", "/cache"),
    };
    if mount::is_mount_point(Path::new(point))? {
        return work();
    }
    let at = skyward_block::fstab::mount(name)?;
    let done = if at == Path::new(point) {
        work()
    } else {
        Err(anyhow::anyhow!(
            "{name} mounted at {}, expected {point}",
            at.display()
        ))
    };
    let unmounted = mount::umount(&at);
    let done = done?;
    unmounted?;
    Ok(done)
}
