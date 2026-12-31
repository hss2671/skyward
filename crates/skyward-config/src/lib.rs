use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

/// Recovery ramdisk files Skyward reads, adds or changes, as archive paths
/// (they sit under `/` once the kernel unpacks the ramdisk).
pub mod ramdisk {
    /// The device configuration, copied from `devices/<codename>.toml`.
    pub const CONFIG: &str = "skyward/device.toml";
    /// The UI typeface.
    pub const FONT: &str = "skyward/MiSansVF.ttf";
    /// The terminal's monospaced typeface.
    pub const MONO: &str = "skyward/KirkMono-Regular.ttf";
    /// The monospaced typeface's licence, which travels with every copy of
    /// it.
    pub const MONO_LICENSE: &str = "skyward/KirkMono-OFL.txt";
    /// The recovery service binary init starts.
    pub const RECOVERY: &str = "system/bin/recovery";
    /// The first program of a system installed beside the installed one,
    /// which Skyward puts in that system's init_boot image: linked
    /// statically, since it runs before any system's libraries are there.
    pub const SYSTEM_INIT: &str = "skyward/system-init";
    /// The commands install scripts written for other recoveries run that
    /// Skyward answers itself: 7za, avbctl, resetprop and zstd, which a
    /// stock recovery does not carry, and unzip, whose stock version holds
    /// all that `-p` takes out in memory. Each is a link to the recovery
    /// service binary beside it, which runs the command it is started as.
    pub const COMMANDS: [&str; 5] = [
        "system/bin/7za",
        "system/bin/avbctl",
        "system/bin/resetprop",
        "system/bin/unzip",
        "system/bin/zstd",
    ];
    /// The first property file init loads in recovery mode.
    pub const PROP_DEFAULT: &str = "prop.default";
    /// The scheduling profiles libprocessgroup reads.
    pub const TASK_PROFILES: &str = "system/etc/task_profiles.json";
    /// The init rules that set up file transfer's USB function.
    pub const MTP_RC: &str = "system/etc/init/skyward-mtp.rc";
    /// Table lines this recovery adds of its own, for a partition the
    /// phone's table says nothing about.
    pub const FSTAB: &str = "system/etc/skyward.fstab";

    /// Whether the running root is Skyward's recovery ramdisk.
    pub fn in_recovery() -> bool {
        std::path::Path::new("/").join(CONFIG).exists()
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct DeviceConfig {
    pub device: Device,
    /// Capabilities of the bootloader's verified boot on this phone.
    #[serde(default)]
    pub avb: Avb,
    /// Compatibility choices applied while packing the stock ramdisk.
    #[serde(default)]
    pub recovery: Recovery,
    #[serde(default)]
    pub display: Display,
    #[serde(default)]
    pub modules: Modules,
    #[serde(default)]
    pub touch: Touch,
    #[serde(default)]
    pub partitions: Partitions,
    /// Table lines the phone's own table lacks, which the packer writes to
    /// the ramdisk so that the recovery's table has them. A phone that
    /// keeps no partition for something every recovery asks for -- a
    /// metadata partition, say -- names the one that answers for it here.
    #[serde(default)]
    pub fstab: Vec<FstabLine>,
    /// Where the firmware the phone's drivers ask for is, on phones whose
    /// recovery leaves it out of their reach.
    #[serde(default)]
    pub firmware: Option<FirmwarePartition>,
    #[serde(default, rename = "service")]
    pub services: Vec<Service>,
    /// Complete alternative lists for a known installed ROM on a legacy device.
    #[serde(default, rename = "service_profile")]
    pub service_profiles: Vec<ServiceProfile>,
    /// The vibration motor's click, on phones that have one.
    #[serde(default)]
    pub haptics: Option<Haptics>,
    /// The recovery's own logd, on phones whose recovery leaves out
    /// libraries it needs.
    #[serde(default)]
    pub logd: Option<Logd>,
    /// Libraries of the phone's own partitions that the recovery's own
    /// library folder lacks, put there before the programs that use the
    /// phone's keys start.
    #[serde(default)]
    pub libraries: Option<Libraries>,
    /// Files the phone's own init hands to an account as it boots, before
    /// the programs that open them start; a recovery runs none of init's
    /// boot actions.
    #[serde(default)]
    pub owners: Vec<Owners>,
    #[serde(default)]
    pub wipe: Wipe,
    #[serde(default)]
    pub backup: Backup,
    /// The phone's WLAN, on phones whose driver the recovery brings up.
    #[serde(default)]
    pub wlan: Option<Wlan>,
    /// Where the phone maker answers which system is the newest, on phones
    /// whose server the recovery knows.
    #[serde(default)]
    pub update: Option<Update>,
    /// The stock build the recovery is made on.
    #[serde(default)]
    pub stock: Option<Stock>,
    /// The kernel the recovery is built with, where it is not the stock
    /// image's own: one built from the phone's kernel sources.
    #[serde(default)]
    pub kernel: Option<Kernel>,
}

/// Whether the phone's bootloader takes the vbmeta flags a recovery writes.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Avb {
    /// False where the bootloader checks vbmeta itself: a flag written here
    /// leaves the phone at the bootloader instead of starting, so the flags
    /// may only be restored to enabled.
    #[serde(default = "default_true")]
    pub writable: bool,
    /// False where turning the bootloader's verification off leaves the
    /// phone at the bootloader: dm-verity may still be turned off, which is
    /// the flag a recovery writes to install over a verified system.
    #[serde(default = "default_true")]
    pub verification: bool,
}

impl Default for Avb {
    fn default() -> Self {
        Self { writable: true, verification: true }
    }
}

/// Opt-in changes to the stock recovery runtime.
#[derive(Debug, Clone, Deserialize)]
pub struct Recovery {
    /// Override stock ramdisk compression only where the kernel supports it.
    /// None preserves the base image's format for existing devices.
    #[serde(default)]
    pub ramdisk_compression: Option<RamdiskCompression>,
    /// Write the image without an AVB footer, as third-party recoveries for
    /// phones whose bootloader is left with verification on are made: the
    /// footer this packer writes is unsigned and such a bootloader refuses
    /// it, while an image it cannot check at all still starts.
    #[serde(default)]
    pub no_avb: bool,
    /// Keep userspace fastboot and its dedicated ramdisk resources. This is
    /// independent of A/B slots and defaults to enabled for existing devices.
    #[serde(default = "default_true")]
    pub fastbootd: bool,
    /// Where recovery preferences are kept before userdata is opened.
    #[serde(default)]
    pub settings_storage: SettingsStorage,
    /// Include the packer's bundled static ARM64 AWK for ROM install scripts.
    /// Disabled by default to preserve other devices' ramdisk contents and size.
    #[serde(default)]
    pub awk: bool,
    /// Include the packer's bundled static ARM64 NTFS reader and its source.
    #[serde(default)]
    pub ntfs3g: bool,
    /// Bundle the ARM64 legacy RPMB ioctl adapter. Only services explicitly
    /// preloading it are affected; disabled for all other configurations.
    #[serde(default)]
    pub legacy_rpmb_compat: bool,
    /// Keep the device's explicitly configured key services and loader/library
    /// overrides instead of discovering a second set from installed partitions.
    #[serde(default)]
    pub manual_key_services: bool,
    /// Keep recovery's own libraries ahead of a different installed Android
    /// release in the stock ld.config.txt recovery namespace.
    #[serde(default)]
    pub ramdisk_libraries_first: bool,
    /// Use only ramdisk libraries for stock recovery executables. A newer
    /// installed library may be ABI-incompatible even when ramdisk wins
    /// the search for every library that both builds carry.
    #[serde(default)]
    pub ramdisk_libraries_only: bool,
    /// Keep the base image's original property file in normal packed output,
    /// so it agrees with the boot header and retains stock ADB settings.
    #[serde(default)]
    pub preserve_stock_properties: bool,
    /// Retain stdout/stderr from recovery and its child services in the
    /// diagnostic log when stock init connects them to /dev/null.
    #[serde(default)]
    pub capture_stdio: bool,
    /// Set matching legacy header and Keymaster version properties.
    /// Applies only to non-A/B, v0-v2 recovery images.
    #[serde(default)]
    pub legacy_version: Option<LegacyRecoveryVersion>,
    /// Use Keymaster 3 for direct-mounted v1/v2 FBE, independently of any
    /// boot-header override. The on-disk mode chooses the keyring API.
    /// Only non-A/B layouts support it.
    #[serde(default)]
    pub legacy_fbe: bool,
    /// Authenticate legacy DE key storage read-only to select inlinecrypt
    /// before opening user data. Requires a kernel supporting both paths.
    /// Off by default; never applied to A/B metadata-encrypted data.
    #[serde(default)]
    pub legacy_fbe_auto: bool,
    /// Use the modern KeyMint/wrapped-key FBE path even though a legacy
    /// header version is set.
    #[serde(default)]
    pub modern_fbe: bool,
    /// Opt in to Qualcomm eMMC cryptfs 1.3 / KDF5 FDE using this kernel's
    /// whole-userdata ICE path. Requires verified matching security services.
    #[serde(default)]
    pub legacy_fde: bool,
    /// Optional SELinux domain for the short-lived APEX loop helper.
    /// Some legacy policies deny kernel threads access to recovery-owned
    /// file descriptors even when the recovery domain is permissive.
    /// The UI and hardware services keep their original domain.
    #[serde(default)]
    pub apex_loop_context: Option<String>,
}

impl Default for Recovery {
    fn default() -> Self {
        Self {
            ramdisk_compression: None,
            no_avb: false,
            fastbootd: true,
            settings_storage: SettingsStorage::default(),
            awk: false,
            ntfs3g: false,
            legacy_rpmb_compat: false,
            manual_key_services: false,
            ramdisk_libraries_first: false,
            ramdisk_libraries_only: false,
            preserve_stock_properties: false,
            capture_stdio: false,
            legacy_version: None,
            legacy_fbe: false,
            legacy_fbe_auto: false,
            modern_fbe: false,
            legacy_fde: false,
            apex_loop_context: None,
        }
    }
}

/// The partition used to store recovery preferences.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SettingsStorage {
    #[default]
    Metadata,
    /// For a legacy layout with a real cache partition and no metadata.
    Cache,
}

/// A kernel-supported initramfs encoding, explicitly selected by a device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RamdiskCompression {
    Gzip,
    Lz4,
    Lzma,
}

impl Recovery {
    pub fn uses_legacy_fbe(&self) -> bool {
        // A raised header version usually goes with legacy FBE, but a
        // Keymaster 4 phone may carry one and still need the modern
        // wrapped-key path, which it says with modern_fbe.
        self.legacy_fbe || (self.legacy_version.is_some() && !self.modern_fbe)
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct LegacyRecoveryVersion {
    pub release: String,
    pub security_patch: String,
}

impl LegacyRecoveryVersion {
    /// The legacy header's 7+7+7 version bits and 7+4 patch bits.
    pub fn encoded(&self) -> Result<u32> {
        let version: Vec<u32> = self.release.split('.').map(str::parse).collect::<std::result::Result<_, _>>().context("legacy release must be three numbers")?;
        ensure!(version.len() == 3 && version.iter().all(|n| *n <= 127), "legacy release needs three components in 0..127");
        let patch: Vec<u32> = self.security_patch.split('-').map(str::parse).collect::<std::result::Result<_, _>>().context("legacy patch must be YYYY-MM-DD")?;
        ensure!(self.security_patch.len() == 10 && patch.len() == 3, "legacy patch must be YYYY-MM-DD");
        let [year, month, day] = patch[..] else { unreachable!() };
        ensure!((2000..=2127).contains(&year) && (1..=12).contains(&month), "legacy patch year/month outside header limits");
        let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
        let days = match month { 2 if leap => 29, 2 => 28, 4 | 6 | 9 | 11 => 30, _ => 31 };
        ensure!((1..=days).contains(&day), "legacy patch day is invalid");
        Ok((version[0] << 25) | (version[1] << 18) | (version[2] << 11) | ((year - 2000) << 4) | month)
    }
}

/// The stock build a recovery is made on: the phone maker's full update
/// package of it, whose recovery partition the recovery is built on top
/// of, and that partition as it should come out of the package.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Stock {
    /// The build's version, such as OS4.0.4.0.XPACNXM.
    pub version: String,
    /// Where the package is downloaded from, over HTTPS.
    #[serde(default)]
    pub package: Option<String>,
    /// Where the partition's image is downloaded from, over HTTPS, on a
    /// phone whose package holds none or is not served.
    #[serde(default)]
    pub image: Option<String>,
    /// The recovery partition's SHA-256, in lowercase hex.
    pub recovery: String,
    /// The partition the recovery is built on: `recovery` where the phone
    /// keeps one, `boot` on a phone whose recovery is that image's.
    #[serde(default = "default_stock_partition")]
    pub partition: String,
}

fn default_stock_partition() -> String {
    "recovery".into()
}

/// A kernel to build the recovery with, an uncompressed arm64 `Image`, and
/// where it is on the internet with its SHA-256 to check it against.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Kernel {
    pub url: String,
    pub sha256: String,
}

/// What brings the phone's WLAN up inside a recovery, which loads none of
/// it: the driver, what it reads as it starts, and the phone's own
/// wpa_supplicant, which joins networks.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Wlan {
    /// Driver dependencies started on demand, in this order, before any
    /// firmware-triggering writes. Qualcomm remote-storage dependencies stay
    /// up across toggles and are stopped before an installation.
    #[serde(default)]
    pub services: Vec<Service>,
    /// Qualcomm remote storage needed by the WLAN firmware. Physical
    /// modem partitions are read-only inputs to private RAM-backed copies.
    /// Opt in only with the matching driver dependencies in services.
    #[serde(default)]
    pub qcom_remote_storage: bool,
    /// Allocate fresh zram block devices for remote storage on kernels whose
    /// loop driver cannot read tmpfs safely. Leave existing zram untouched.
    #[serde(default)]
    pub qcom_remote_storage_zram: bool,
    /// Use the bundled-vendor runtime when Jason boots a MIUI Android 9 system.
    #[serde(default)]
    pub jason_miui_pie: bool,
    /// The driver's kernel modules; what they depend on loads first.
    pub modules: Vec<String>,
    /// What is written once they are in, each value to its file, such as
    /// what tells a platform driver it may start the chip.
    #[serde(default)]
    pub writes: Vec<Write>,
    /// Files the driver asks the kernel's firmware loader for that are not
    /// where the loader looks in a recovery.
    #[serde(default)]
    pub firmware: Vec<Firmware>,
    /// The network interface the driver makes.
    pub interface: String,
    /// The supplicant executable (installed or provided by recovery).
    pub supplicant: String,
    /// Optional matching runtime loader for an installed-system library set.
    #[serde(default)]
    pub loader: Option<String>,
    /// Libraries that must retain the vendor ABI despite newer system libraries.
    #[serde(default)]
    pub preload: Vec<String>,
    /// Directories for its LD_LIBRARY_PATH, searched in order and before
    /// the libraries of the vendor interface the phone was built against.
    #[serde(default)]
    pub libraries: Vec<String>,
    /// The service it registers with the service directory as it starts,
    /// which the directory takes only from a program the running system
    /// describes. "auto" discovers the installed vendor's HIDL/AIDL supplicant.
    /// An empty string denotes a standalone supplicant with no Binder service.
    pub service: String,
    /// The page the stock system asks over plain HTTP to tell whether a
    /// network reaches the internet, which answers 204 with nothing.
    pub probe: String,
}

/// A value written to a file, such as a switch in sysfs.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Write {
    pub path: String,
    pub value: String,
}

/// The partition holding the firmware images of a phone's processors and
/// radios, which their drivers ask the kernel's firmware loader for, and of
/// the apps its secure world runs. It is mounted where and as the phone's
/// own table mounts it, and shown as well at the folder whose image folder
/// the recovery's own ueventd looks in.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct FirmwarePartition {
    /// The partition's name, without the slot it is of.
    pub partition: String,
}

/// A file a driver asks the firmware loader for, and where it is.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Firmware {
    /// The name the driver asks for, from the top of the loader's folders.
    pub name: String,
    /// Where the file is: a path in the running recovery, or from the top
    /// of `partition`.
    pub path: String,
    /// Read a private view of this partition, reusing an existing mount
    /// without child mounts, or mounting it read-only while the file is read.
    #[serde(default)]
    pub partition: Option<String>,
    /// Whether the phone may be without the file, as it is without the
    /// MAC address until its own system has written one into the folder
    /// its init makes for it: the driver then starts without the file, as
    /// it does in the phone's own system. Any other failure to read it
    /// still ends bringing the WLAN up.
    #[serde(default)]
    pub optional: bool,
}

/// The phone maker's update server, which the stock updater asks about the
/// installed system.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Update {
    /// Where the questions are sent.
    pub server: String,
}

/// What a backup takes in and leaves out beyond what every Android phone
/// keeps the same.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Backup {
    /// The partitions that keep the baseband's settings, with the phone's
    /// own identity, and the sensors' calibration.
    #[serde(default)]
    pub efs: Vec<String>,
    /// The partitions a backup can take, in the order to offer them. Where
    /// this names none, the phone's own table and its boot partitions say:
    /// a phone that keeps its vendor files under another name, or has no
    /// use for backing one partition up, is said here rather than guessed.
    #[serde(default)]
    pub partitions: Vec<String>,
    /// Folders in the data partition, from its top, that the phone's own
    /// secure world keeps in step with itself, as its own storage and the
    /// fingerprint templates: an older copy written back would not open.
    /// A `*` stands for any one name.
    #[serde(default)]
    pub data_skipped: Vec<String>,
}

/// One line of the recovery's own table: a partition, where it is mounted,
/// what it holds, and how to mount it -- the five fields a recovery's table
/// is read as, and no fewer, since a line of fewer is no entry at all.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct FstabLine {
    pub device: String,
    pub mount_point: String,
    pub filesystem: String,
    #[serde(default = "FstabLine::as_defaults")]
    pub options: String,
    #[serde(default = "FstabLine::as_defaults")]
    pub extras: String,
}

impl FstabLine {
    fn as_defaults() -> String {
        "defaults".into()
    }

    /// The line as a recovery's table writes it.
    pub fn text(&self) -> String {
        format!(
            "{} {} {} {} {}",
            self.device, self.mount_point, self.filesystem, self.options, self.extras
        )
    }
}

/// What erasing on the wipe page takes in beyond the places every Android
/// phone keeps the same.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Wipe {
    /// Folders in the data partition where the phone's own programs keep
    /// their logs and dumps: their files go with the logs and crash
    /// records, the folders staying.
    #[serde(default)]
    pub logs: Vec<String>,
    /// The partitions the wipe page offers to make afresh, in the order to
    /// offer them: `data`, `cache`, `metadata`, `system`, `vendor`. A name
    /// the phone's own table has no line for is not offered, so a phone
    /// whose vendor files are in a partition of another name, or that has
    /// no metadata partition at all, says it here rather than in the page.
    /// Where this names none, every one of them is offered, as far as the
    /// phone has it.
    #[serde(default)]
    pub formats: Vec<String>,
    /// Recreate the ext4 userdata filesystem after a full factory reset on
    /// legacy phones whose installed system cannot initialize a blank partition.
    #[serde(default)]
    pub format_data_on_reset: bool,
}

/// The data partition, which the folders erasing takes in are in.
const DATA: &str = "/data";

/// Whether `path` is written from the top of the tree, as every path a
/// phone keeps is. `Path::is_absolute` asks for a drive as well on Windows,
/// where a configuration is still read: the preview tool reads one, and a
/// packer built there reads the one it is given.
fn from_the_top(path: &Path) -> bool {
    path.has_root()
}

/// The vibration motor, played through the kernel's force-feedback events:
/// its click, a waveform its driver keeps or one made from samples at the
/// motor's resonant frequency, which the driver plays as they are given,
/// and the ticks of the screen going off by the power key, made too; or,
/// where the kernel's input devices take no force-feedback effects at all,
/// as a timed drive written into the driver's own folder.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Haptics {
    /// The driver's number for a click waveform it keeps, on phones whose
    /// driver plays the waveforms it keeps.
    #[serde(default)]
    pub click: Option<i16>,
    /// The file the driver says the motor's resonant frequency in, in
    /// tenths of a hertz whatever its label, on phones whose click is made
    /// from samples.
    #[serde(default)]
    pub resonance: Option<String>,
    /// A driver reached through a folder of its own rather than through the
    /// kernel's force-feedback events, which plays a timed drive: the folder
    /// holding `duration` and `activate`. On these the input devices report
    /// no force-feedback capability at all, so a click of samples could not
    /// be loaded even if the motor's frequency were known.
    #[serde(default)]
    pub timed: Option<String>,
    /// A legacy timed_output driver folder. Its enable file takes the
    /// duration in milliseconds, or 0 to stop, without duration/activate.
    #[serde(default)]
    pub timed_output: Option<String>,
    /// How long a drive lasts at the slider's fullest, in whole
    /// milliseconds, for such a driver.
    #[serde(default = "Haptics::shortest_drive")]
    pub drive: u32,
    /// A value written to the driver's `gain` file before each timed drive,
    /// where the driver's own default amplitude is too weak.
    #[serde(default)]
    pub gain: Option<String>,
    pub strength: Strength,
    /// Whether the strength goes into the samples made, each made that
    /// share of itself and played at the driver's full magnitude, on
    /// phones whose driver plays samples at only two strengths whatever
    /// magnitude between none and the full one it is given.
    #[serde(default)]
    pub scale_samples: bool,
}

impl Haptics {
    /// A drive long enough to be felt as a click and short enough not to be
    /// a buzz under the finger.
    fn shortest_drive() -> u32 {
        40
    }
}

/// How strongly the click plays, each as a share of the most its waveform
/// drives the motor with. The strength slider goes from the lightest to the
/// strongest, each step the same factor stronger.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct Strength {
    pub lightest: f32,
    pub strongest: f32,
}

/// What the recovery's own logd, which keeps what programs log for
/// logcat, needs from the installed system before it can start.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Logd {
    /// Libraries of the installed system it loads that the recovery's own
    /// library folder lacks, put there before it is started.
    pub libraries: Vec<String>,
}

/// Libraries of the phone's own partitions to put beside the recovery's
/// own before the programs that use the phone's keys start.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Libraries {
    /// Each an absolute path to the file the phone keeps, which is put
    /// under the recovery's own library folder as the name it has.
    pub paths: Vec<String>,
}

/// Files the phone's own init hands to one account as it boots, each given
/// the same mode, as a run of its chown and chmod lines does: device nodes,
/// and the kernel's switches that the phone's own programs open.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Owners {
    pub user: String,
    pub group: String,
    /// The mode init's chmod lines give them, written as an octal number.
    pub mode: u32,
    pub paths: Vec<String>,
}

/// A name as each language the pages speak writes it: Chinese in
/// simplified and in traditional characters, and English.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Names {
    pub hans: String,
    pub hant: String,
    pub en: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Device {
    pub codename: String,
    #[serde(default)]
    pub brand: String,
    #[serde(default)]
    pub model: String,
    #[serde(default = "default_true")]
    pub ab: bool,
    /// SoC marketing name shown on the About page.
    #[serde(default)]
    pub soc: Option<Names>,
    /// System property that carries the vendor OS version.
    #[serde(default = "default_os_version_prop")]
    pub os_version_prop: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Display {
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    #[serde(default)]
    pub density: u32,
    /// Marketed screen diagonal in inches.
    #[serde(default)]
    pub diagonal: Option<f32>,
    /// Optional normal maximum in the backlight sysfs scale, for panels
    /// whose boot display name cannot be resolved to the brightness node.
    /// With no override, discover the normal limit from the device tree.
    #[serde(default)]
    pub normal_max_brightness: Option<u32>,
    /// Keep the display controller powered while showing a black frame.
    /// For older drivers whose panel power cycle can hang recovery. This
    /// also prevents system suspend and uses more power with the screen off.
    #[serde(default)]
    pub keep_powered: bool,
    /// Use blocking KMS commits without userspace page-flip events. Some
    /// older Qualcomm kernels crash while delivering those events.
    #[serde(default)]
    pub blocking_commits: bool,
    /// Run blocking commits on a dedicated thread so drawing the next
    /// frame can overlap the ioctl. Requires blocking_commits.
    #[serde(default)]
    pub pipelined_commits: bool,
    /// Keep a working fbdev panel powered when presenting its first frame.
    /// Older panels still perform their original startup power cycle by default;
    /// wake after screen-off retains the full power and mapping recovery path.
    #[serde(default)]
    pub fbdev_skip_initial_power_cycle: bool,
    /// Opt in to Qualcomm WALT's per-thread TASK_BOOST_ON_MAX hint for the
    /// UI thread. Requires the matching /proc/<tid>/sched_boost ABI.
    /// Does not restrict CPU affinity or change thermal/frequency limits.
    #[serde(default)]
    pub qcom_ui_boost: bool,
    /// How round the screen's corners are, as a radius in pixels; a page
    /// sliding over another rounds its leading corners to it.
    #[serde(default)]
    pub corner_radius: u32,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Modules {
    /// Partitions the phone keeps its kernel modules on, searched in order.
    #[serde(default = "default_module_sources")]
    pub sources: Vec<String>,
    /// Modules the recovery loads at startup that first-stage init leaves
    /// out, such as the touchscreen driver. Dependencies come from the
    /// source's modules.dep and load first.
    #[serde(default)]
    pub load: Vec<String>,
    /// Replace an unbound first-stage copy from the selected module source.
    #[serde(default)]
    pub reload: Vec<String>,
    /// Firmware made visible before these modules probe their hardware.
    #[serde(default)]
    pub firmware: Vec<Firmware>,
}

impl Default for Modules {
    fn default() -> Self {
        Self {
            sources: default_module_sources(),
            load: Vec::new(),
            reload: Vec::new(),
            firmware: Vec::new(),
        }
    }
}

/// The touchscreen, on phones whose touch controller is to be told
/// something before a recovery can read touches from it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Touch {
    /// What is written once the touchscreen's input device has appeared,
    /// each value to its file: the driver makes that device as the last
    /// step of starting the controller.
    #[serde(default)]
    pub writes: Vec<Write>,
}

/// Partitions as the phone itself mounts them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Partitions {
    /// Partitions the phone's own programs and drivers use where its own
    /// table mounts them, mounted there as that table says before any of
    /// them starts.
    #[serde(default)]
    pub mounted: Vec<String>,
}

/// A program from the phone's own partitions that the recovery keeps
/// running, such as the touch processing of a panel that hands raw frames
/// to the host.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Service {
    pub path: String,
    /// Explicit dynamic loader matching this program's libraries, when
    /// the recovery loader belongs to an older Android release.
    #[serde(default)]
    pub loader: Option<String>,
    /// Pre-APEX linkers do not accept an executable argument. Stage a RAM
    /// copy with this ELF interpreter instead; never change installed files.
    #[serde(default)]
    pub interpreter: Option<String>,
    /// Explicit, per-service preload libraries (for the legacy RPMB ABI).
    #[serde(default)]
    pub preload: Vec<String>,
    /// Extra installed VINTF description needed before this program starts.
    #[serde(default)]
    pub description: Option<String>,
    /// What the program is given after its own path, as init gives a
    /// service the words after its path.
    #[serde(default)]
    pub args: Vec<String>,
    /// Directories for LD_LIBRARY_PATH, searched in order.
    #[serde(default)]
    pub libraries: Vec<String>,
    /// Environment set for this service only. Absolute path values can name
    /// an installed APEX that must be mounted before the service starts.
    #[serde(default)]
    pub environment: BTreeMap<String, String>,
    /// The program runs once, to its end, as a service of init's marked
    /// oneshot does: it is not started again, the programs after it start
    /// once it has ended, and it has to end well.
    #[serde(default)]
    pub oneshot: bool,
    /// A property the program sets once it is ready for the rest. Programs
    /// are started in the order they are written, and one that says it has
    /// something to wait for holds up the ones after it.
    #[serde(default)]
    pub ready_property: Option<String>,
    /// A service the program registers with the phone's service directory
    /// once it is ready.
    #[serde(default)]
    pub ready_service: Option<String>,
    /// Services the program registers besides that one, which the
    /// directory takes only when they are described to it as well.
    #[serde(default)]
    pub registers: Vec<String>,
    /// A service the program registers with the other directory, the one
    /// the phone's hardware services of the older kind use. It is written
    /// as the interface and then which of them it is.
    #[serde(default)]
    pub ready_hardware_service: Option<String>,
    /// Where one model's hardware comes in more than one build, the
    /// installed system's own properties say which build it is: the program
    /// runs only where the property has this value.
    #[serde(default)]
    pub when: Option<Property>,
    /// The user the program runs as, as the phone's own init runs it, by
    /// the name Android gives the account; root where none is given. What
    /// the program makes in the data partition is then that user's, as it
    /// is when the phone runs it, and the phone's own copy of the program
    /// can still read and remove it.
    #[serde(default)]
    pub user: Option<String>,
    /// Its group and then the others it is in, as init's group line names
    /// them.
    #[serde(default)]
    pub groups: Vec<String>,
    /// What it may do of what only root may, as init's capabilities line
    /// names it: it keeps these alone, through its change of user.
    #[serde(default)]
    pub capabilities: Vec<String>,
}

/// The configured programs needed together for one tested ROM build.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceProfile {
    pub name: String,
    pub fingerprint: String,
    /// Optional build incremental. When omitted, selection uses explicit
    /// property conditions such as Android release and patch level.
    #[serde(default)]
    pub incremental: Option<String>,
    /// Extra properties that distinguish ports that reuse a stock fingerprint.
    #[serde(default)]
    pub when: Vec<Property>,
    pub vendor_files: Vec<String>,
    #[serde(rename = "service")]
    pub services: Vec<Service>,
}

/// The kernel's capabilities, by the names init's capabilities lines give
/// them, in the order the kernel numbers them.
const CAPABILITIES: [&str; 41] = [
    "CHOWN",
    "DAC_OVERRIDE",
    "DAC_READ_SEARCH",
    "FOWNER",
    "FSETID",
    "KILL",
    "SETGID",
    "SETUID",
    "SETPCAP",
    "LINUX_IMMUTABLE",
    "NET_BIND_SERVICE",
    "NET_BROADCAST",
    "NET_ADMIN",
    "NET_RAW",
    "IPC_LOCK",
    "IPC_OWNER",
    "SYS_MODULE",
    "SYS_RAWIO",
    "SYS_CHROOT",
    "SYS_PTRACE",
    "SYS_PACCT",
    "SYS_ADMIN",
    "SYS_BOOT",
    "SYS_NICE",
    "SYS_RESOURCE",
    "SYS_TIME",
    "SYS_TTY_CONFIG",
    "MKNOD",
    "LEASE",
    "AUDIT_WRITE",
    "AUDIT_CONTROL",
    "SETFCAP",
    "MAC_OVERRIDE",
    "MAC_ADMIN",
    "SYSLOG",
    "WAKE_ALARM",
    "BLOCK_SUSPEND",
    "AUDIT_READ",
    "PERFMON",
    "BPF",
    "CHECKPOINT_RESTORE",
];

/// The kernel's number for a capability, by the name init's capabilities
/// line gives it.
pub fn capability(name: &str) -> Option<u32> {
    CAPABILITIES
        .iter()
        .position(|c| *c == name)
        .map(|n| n as u32)
}

/// A property of the installed system, and a value it may have.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Property {
    pub property: String,
    pub value: String,
}

impl Service {
    /// Extra files or directories the service needs at launch.
    pub fn runtime_paths(&self) -> impl Iterator<Item = &Path> {
        self.loader
            .iter()
            .chain(&self.interpreter)
            .chain(&self.preload)
            .chain(&self.libraries)
            .chain(
                self.environment
                    .values()
                    .filter(|s| Path::new(s).is_absolute()),
            )
            .map(Path::new)
    }

    /// Whether the program or its runtime dependencies are under `dir`.
    pub fn uses(&self, dir: &Path) -> bool {
        Path::new(&self.path).starts_with(dir)
            || self.runtime_paths().any(|path| path.starts_with(dir))
    }

    /// Whether the program is this phone's to run, by the installed
    /// system's own properties.
    pub fn runs_on(&self, props: &HashMap<String, String>) -> bool {
        self.when
            .as_ref()
            .is_none_or(|p| props.get(&p.property) == Some(&p.value))
    }
}

fn default_true() -> bool {
    true
}

fn default_os_version_prop() -> String {
    "ro.build.display.id".into()
}

fn default_module_sources() -> Vec<String> {
    vec!["vendor_boot".into(), "vendor_dlkm".into(), "vendor".into()]
}

/// The phone a device configuration is for, read on its own: the
/// configuration a newer build of Skyward carries may hold what this build
/// does not read.
pub fn codename(text: &str) -> Result<String> {
    #[derive(Deserialize)]
    struct Named {
        device: NamedDevice,
    }
    #[derive(Deserialize)]
    struct NamedDevice {
        codename: String,
    }
    let named: Named = toml::from_str(text).context("parse device config")?;
    Ok(named.device.codename)
}

impl DeviceConfig {
    /// Select before starting any programs. No match uses the normal list;
    /// a known build missing its expected vendor files is an error instead.
    pub fn service_profile(
        &self,
        props: &HashMap<String, String>,
        is_file: impl Fn(&Path) -> bool,
    ) -> Result<Option<&ServiceProfile>> {
        let matches = |profile: &&ServiceProfile| {
            props.get("ro.build.fingerprint") == Some(&profile.fingerprint)
                && profile.incremental.as_ref().is_none_or(|incremental| {
                    props.get("ro.build.version.incremental") == Some(incremental)
                })
                && profile
                    .when
                    .iter()
                    .all(|p| props.get(&p.property) == Some(&p.value))
        };
        let Some(profile) = self.service_profiles.iter().find(matches) else {
            return Ok(None);
        };
        for file in &profile.vendor_files {
            ensure!(
                is_file(Path::new(file)),
                "service profile {}: expected vendor file {file} is missing",
                profile.name
            );
        }
        Ok(Some(profile))
    }

    pub fn load(path: impl AsRef<Path>) -> Result<Self> {
        let p = path.as_ref();
        let text =
            std::fs::read_to_string(p).with_context(|| format!("read config {}", p.display()))?;
        Self::parse(&text)
    }

    pub fn parse(text: &str) -> Result<Self> {
        let cfg: DeviceConfig = toml::from_str(text).context("parse device config")?;
        if let Some(version) = &cfg.recovery.legacy_version {
            ensure!(!cfg.device.ab, "legacy_version is only for non-A/B recovery");
            version.encoded()?;
        }
        ensure!(
            !cfg.recovery.legacy_fbe || !cfg.device.ab,
            "legacy_fbe is only for non-A/B recovery"
        );
        ensure!(
            !cfg.recovery.legacy_fde || !cfg.device.ab,
            "legacy_fde is only for non-A/B recovery"
        );
        ensure!(
            cfg.service_profiles.is_empty() || !cfg.device.ab,
            "service profiles are only for non-A/B recovery"
        );
        let mut names = HashSet::new();
        let mut builds = HashSet::new();
        for profile in &cfg.service_profiles {
            ensure!(
                !profile.name.is_empty()
                    && profile
                        .name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)),
                "invalid service profile name {:?}",
                profile.name
            );
            ensure!(
                names.insert(&profile.name),
                "duplicate service profile name {}",
                profile.name
            );
            ensure!(
                !profile.fingerprint.is_empty()
                    && !profile.fingerprint.contains(char::is_whitespace),
                "service profile {}: expected a complete build fingerprint",
                profile.name
            );
            if let Some(incremental) = &profile.incremental {
                ensure!(
                    !incremental.is_empty() && !incremental.contains(char::is_whitespace),
                    "service profile {}: expected a build incremental version",
                    profile.name
                );
            } else {
                ensure!(
                    !profile.when.is_empty(),
                    "service profile {}: an omitted incremental requires a property condition",
                    profile.name
                );
            }
            ensure!(
                builds.insert((&profile.fingerprint, profile.incremental.as_deref())),
                "service profile {}: duplicate build fingerprint and incremental version",
                profile.name
            );
            let mut property_names = HashSet::new();
            for condition in &profile.when {
                ensure!(
                    condition.property.starts_with("ro.")
                        && condition.property.len() > 3
                        && condition
                            .property
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
                        && !condition.value.is_empty(),
                    "service profile {}: expected a nonempty installed read-only property condition",
                    profile.name
                );
                ensure!(
                    property_names.insert(&condition.property),
                    "service profile {}: duplicate property condition {}",
                    profile.name,
                    condition.property
                );
            }
            ensure!(
                !profile.vendor_files.is_empty() && !profile.services.is_empty(),
                "service profile {}: at least one vendor file and one service are required",
                profile.name
            );
            for file in &profile.vendor_files {
                let path = Path::new(file);
                let plain = path.components().all(|c| {
                    matches!(
                        c,
                        std::path::Component::RootDir | std::path::Component::Normal(_)
                    )
                });
                ensure!(
                    plain && path.starts_with("/vendor") && path != Path::new("/vendor"),
                    "service profile {}: {file} is not a file path under /vendor",
                    profile.name
                );
            }
        }
        let recovery_services = || {
            cfg.services
                .iter()
                .chain(cfg.service_profiles.iter().flat_map(|p| &p.services))
        };
        let all_services = || recovery_services().chain(cfg.wlan.iter().flat_map(|w| &w.services));
        for service in all_services() {
            ensure!(
                service.loader.is_none() || service.interpreter.is_none(),
                "service cannot set both loader and interpreter"
            );
        }
        ensure!(
            !cfg.recovery.legacy_fbe_auto || (!cfg.device.ab && cfg.recovery.uses_legacy_fbe()),
            "legacy_fbe_auto requires non-A/B legacy FBE"
        );
        if let Some(context) = &cfg.recovery.apex_loop_context {
            ensure!(
                !context.is_empty()
                    && context.split(':').count() >= 4
                    && context
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"_:-,.".contains(&c)),
                "apex_loop_context must be a SELinux context without whitespace"
            );
        }
        ensure!(
            cfg.display.normal_max_brightness != Some(0),
            "[display] normal_max_brightness must be greater than zero"
        );
        ensure!(
            !cfg.display.pipelined_commits || cfg.display.blocking_commits,
            "[display] pipelined_commits requires blocking_commits"
        );
        for name in &cfg.modules.reload {
            ensure!(
                cfg.modules.load.contains(name),
                "[modules] reload: {name} is not in load"
            );
            ensure!(
                !name.is_empty()
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'),
                "[modules] reload: {name} is not a module name"
            );
        }
        for file in &cfg.modules.firmware {
            validate_firmware(file)?;
        }
        ensure!(
            !cfg.wipe.format_data_on_reset || !cfg.device.ab,
            "[wipe] format_data_on_reset requires a non-A/B device"
        );
        for log in &cfg.wipe.logs {
            let path = Path::new(log);
            let plain = path.components().all(|c| {
                matches!(
                    c,
                    std::path::Component::RootDir | std::path::Component::Normal(_)
                )
            });
            ensure!(
                from_the_top(path) && plain && path.starts_with(DATA) && path != Path::new(DATA),
                "[wipe] logs: {log} is not a folder inside {DATA}"
            );
        }
        for name in &cfg.backup.efs {
            ensure!(
                !name.is_empty() && !name.contains('/'),
                "[backup] efs: {name} is not a partition's name"
            );
        }
        if let Some(firmware) = &cfg.firmware {
            let name = &firmware.partition;
            ensure!(
                !name.is_empty() && !name.contains('/'),
                "[firmware] partition: {name} is not a partition's name"
            );
        }
        for name in &cfg.partitions.mounted {
            ensure!(
                !name.is_empty() && !name.contains('/'),
                "[partitions] mounted: {name} is not a partition's name"
            );
        }
        for s in all_services().filter(|s| s.oneshot) {
            let waits = s.ready_property.is_some()
                || s.ready_service.is_some()
                || s.ready_hardware_service.is_some();
            ensure!(
                !waits && s.registers.is_empty(),
                "[[service]] {}: a program run once is ready when it ends, and registers nothing",
                s.path
            );
        }
        for s in all_services() {
            ensure!(
                s.user.is_none() || !s.groups.is_empty(),
                "[[service]] {}: a program given a user is given its group too",
                s.path
            );
            for name in s.user.iter().chain(&s.groups) {
                ensure!(
                    !name.is_empty() && !name.contains(char::is_whitespace),
                    "[[service]] {}: {name:?} is not an account's name",
                    s.path
                );
            }
            for name in &s.capabilities {
                ensure!(
                    capability(name).is_some(),
                    "[[service]] {}: {name} is not a capability init knows",
                    s.path
                );
            }
        }
        for folder in &cfg.backup.data_skipped {
            let path = Path::new(folder);
            let plain = path
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_)));
            ensure!(
                plain && !folder.is_empty(),
                "[backup] data_skipped: {folder} is not a path from the top of {DATA}"
            );
        }
        if let Some(haptics) = &cfg.haptics {
            // A motor is reached through exactly one backend: through the kernel's
            // force-feedback events, where its click is a waveform the
            // driver keeps or samples made at the motor's resonant
            // frequency, or through a driver folder of its own that plays
            // a timed drive. The ticks are made from samples where the
            // frequency is known, and are the click's own waveform where
            // it is not.
            let events = haptics.click.is_some() || haptics.resonance.is_some();
            let kinds = [
                events,
                haptics.timed.is_some(),
                haptics.timed_output.is_some(),
            ]
            .into_iter()
            .filter(|has| *has)
            .count();
            ensure!(
                kinds == 1,
                "[haptics] names a motor reached one way: a kept waveform, the file it says the motor's resonant frequency in, or a driver folder using timed or timed_output"
            );
            if let Some(file) = &haptics.resonance {
                ensure!(
                    Path::new(file).is_absolute(),
                    "[haptics] resonance: {file} is not an absolute path"
                );
            }
            if let Some(folder) = &haptics.timed {
                ensure!(
                    Path::new(folder).is_absolute(),
                    "[haptics] timed: {folder} is not an absolute path"
                );
            }
            if let Some(folder) = &haptics.timed_output {
                ensure!(
                    Path::new(folder).is_absolute(),
                    "[haptics] timed_output: {folder} is not an absolute path"
                );
            }
            if haptics.timed.is_some() || haptics.timed_output.is_some() {
                ensure!(
                    haptics.drive > 0,
                    "[haptics] drive: a drive of no milliseconds is no click"
                );
            }
            let Strength {
                lightest,
                strongest,
            } = haptics.strength;
            ensure!(
                0.0 < lightest && lightest < strongest && strongest <= 1.0,
                "[haptics] strength: {lightest} and {strongest} are not shares rising from above 0 to at most 1"
            );
        }
        if let Some(logd) = &cfg.logd {
            for library in &logd.libraries {
                let path = Path::new(library);
                let plain = path.components().all(|c| {
                    matches!(
                        c,
                        std::path::Component::RootDir | std::path::Component::Normal(_)
                    )
                });
                ensure!(
                    from_the_top(path) && plain && path.file_name().is_some(),
                    "[logd] libraries: {library} is not an absolute path to a file"
                );
            }
        }
        if let Some(libraries) = &cfg.libraries {
            for library in &libraries.paths {
                let path = Path::new(library);
                let plain = path.components().all(|c| {
                    matches!(
                        c,
                        std::path::Component::RootDir | std::path::Component::Normal(_)
                    )
                });
                ensure!(
                    from_the_top(path) && plain && path.file_name().is_some(),
                    "[libraries] paths: {library} is not an absolute path to a file"
                );
            }
        }
        for owners in &cfg.owners {
            for name in [&owners.user, &owners.group] {
                ensure!(
                    !name.is_empty() && !name.contains(char::is_whitespace),
                    "[[owners]] {name:?} is not an account's name"
                );
            }
            ensure!(
                owners.mode <= 0o7777,
                "[[owners]] mode {:o} is not a file's mode",
                owners.mode
            );
            ensure!(
                !owners.paths.is_empty(),
                "[[owners]] for {}:{} names no file",
                owners.user,
                owners.group
            );
            for file in &owners.paths {
                let path = Path::new(file);
                let plain = path.components().all(|c| {
                    matches!(
                        c,
                        std::path::Component::RootDir | std::path::Component::Normal(_)
                    )
                });
                ensure!(
                    from_the_top(path) && plain && path.file_name().is_some(),
                    "[[owners]] paths: {file} is not an absolute path to a file"
                );
            }
        }
        if let Some(stock) = &cfg.stock {
            match (&stock.package, &stock.image) {
                (Some(package), None) => {
                    let name = package.rsplit('/').next().unwrap_or_default();
                    ensure!(
                        package.starts_with("https://") && name.ends_with(".zip") && name.contains(&stock.version) && !stock.version.is_empty(),
                        "[stock] package: {package} is not an HTTPS address of the full package of {}",
                        stock.version
                    );
                }
                (None, Some(image)) => {
                    let name = image.rsplit('/').next().unwrap_or_default();
                    ensure!(
                        image.starts_with("https://") && !name.is_empty() && !stock.version.is_empty(),
                        "[stock] image: {image} is not an HTTPS address of the image of {}",
                        stock.version
                    );
                }
                _ => ensure!(false, "[stock]: exactly one of package and image is named"),
            }
            ensure!(
                stock.recovery.len() == 64
                    && stock
                        .recovery
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
                "[stock] recovery: {} is not a SHA-256 in lowercase hex",
                stock.recovery
            );
            ensure!(!stock.partition.is_empty() && !stock.partition.contains('/'), "[stock] partition: {} is not a partition's name", stock.partition);
        }
        if let Some(kernel) = &cfg.kernel {
            ensure!(kernel.url.starts_with("https://"), "[kernel] url: {} is not an HTTPS address", kernel.url);
            ensure!(
                kernel.sha256.len() == 64 && kernel.sha256.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
                "[kernel] sha256: {} is not a SHA-256 in lowercase hex",
                kernel.sha256
            );
        }
        if let Some(wlan) = &cfg.wlan {
            ensure!(
                !wlan.qcom_remote_storage_zram || wlan.qcom_remote_storage,
                "[wlan] qcom_remote_storage_zram requires qcom_remote_storage"
            );
            ensure!(
                !wlan.jason_miui_pie || (wlan.qcom_remote_storage && cfg.device.codename == "jason"),
                "[wlan] jason_miui_pie requires the Jason Qualcomm dependency stack"
            );
            if wlan.qcom_remote_storage {
                let sdm660 = [
                    "/skyward/qrtr-ns",
                    "/vendor/bin/vndservicemanager",
                    "/vendor/bin/pd-mapper",
                    "/vendor/bin/tftp_server",
                    "/vendor/bin/rmt_storage",
                    "/vendor/bin/pm-service",
                    "/vendor/bin/pm-proxy",
                    "/vendor/bin/cnss-daemon",
                ];
                let sdm845 = [
                    "/vendor/bin/qrtr-ns",
                    "/vendor/bin/vndservicemanager",
                    "/vendor/bin/pd-mapper",
                    "/vendor/bin/tftp_server",
                    "/vendor/bin/rmt_storage",
                    "/vendor/bin/pm-service",
                    "/vendor/bin/cnss-daemon",
                ];
                // Both SDM660 profiles use the static QRTR helper and the
                // pm-proxy stage; polaris (SDM845) keeps the vendor helper.
                let required: &[&str] =
                    if matches!(cfg.device.codename.as_str(), "jason" | "wayne") {
                        &sdm660
                    } else {
                        &sdm845
                    };
                let paths: Vec<_> = wlan.services.iter().map(|s| s.path.as_str()).collect();
                ensure!(
                    paths == required,
                    "[wlan] qcom_remote_storage requires the ordered dependency stack for {}",
                    cfg.device.codename
                );
                ensure!(
                    wlan.services.iter().all(|s| s.when.is_none() && !s.oneshot),
                    "[wlan] remote-storage dependencies must be unconditional supervised services"
                );
                ensure!(
                    recovery_services().all(|s| !required.contains(&s.path.as_str())),
                    "[wlan] remote-storage dependencies must not also start at recovery boot"
                );
            }
            for path in wlan.loader.iter().chain(&wlan.preload) {
                ensure!(
                    Path::new(path).is_absolute(),
                    "[wlan] loader/preload: {path} is not an absolute path"
                );
            }
            ensure!(
                wlan.probe.starts_with("http://"),
                "[wlan] probe: {} is not a plain HTTP address",
                wlan.probe
            );
            for file in &wlan.firmware {
                validate_firmware(file)?;
            }
        }
        Ok(cfg)
    }
}

fn validate_firmware(file: &Firmware) -> Result<()> {
    let name = Path::new(&file.name);
    let plain = name
        .components()
        .all(|c| matches!(c, std::path::Component::Normal(_)));
    ensure!(
        plain && !file.name.is_empty(),
        "firmware: {} is not a name from the top of the loader's folders",
        file.name
    );
    let path = Path::new(&file.path);
    match &file.partition {
        Some(partition) => {
            let plain = path
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_)));
            ensure!(
                !partition.is_empty() && !partition.contains('/'),
                "firmware: {partition} is not a partition's name"
            );
            ensure!(
                plain && !file.path.is_empty(),
                "firmware: {} is not a path from the top of {partition}",
                file.path
            );
        }
        None => ensure!(
            path.is_absolute(),
            "firmware: {} is not an absolute path",
            file.path
        ),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SERVICE_PROFILES: &str = r#"
[device]
codename = "test"
ab = false

[[service]]
path = "/vendor/bin/default-hal"

[[service_profile]]
name = "rom_a"
fingerprint = "brand/test/test:16/BUILD/A:user/release-keys"
incremental = "rom-build-1"
when = [{ property = "ro.test.port", value = "port_a" }]
vendor_files = ["/vendor/etc/init/a.rc", "/vendor/bin/a-hal"]

[[service_profile.service]]
path = "/vendor/bin/a-hal"

[[service_profile]]
name = "rom_b"
fingerprint = "brand/test/test:16/BUILD/A:user/release-keys"
incremental = "rom-build-2"
vendor_files = ["/vendor/etc/init/b.rc"]

[[service_profile.service]]
path = "/vendor/bin/b-hal"
"#;

    #[test]
    fn selects_one_service_profile_from_the_installed_rom() {
        let cfg = DeviceConfig::parse(SERVICE_PROFILES).unwrap();
        let properties = |revision: &str, port: &str| {
            HashMap::from([
                (
                    "ro.build.fingerprint".into(),
                    "brand/test/test:16/BUILD/A:user/release-keys".into(),
                ),
                ("ro.build.version.incremental".into(), revision.into()),
                ("ro.test.port".into(), port.into()),
            ])
        };
        // Both ROMs reuse the same fingerprint; the installed build distinguishes them.
        let a = cfg
            .service_profile(&properties("rom-build-1", "port_a"), |p| {
                p == Path::new("/vendor/etc/init/a.rc") || p == Path::new("/vendor/bin/a-hal")
            })
            .unwrap()
            .unwrap();
        assert_eq!(a.name, "rom_a");
        assert_eq!(
            a.services
                .iter()
                .map(|s| s.path.as_str())
                .collect::<Vec<_>>(),
            ["/vendor/bin/a-hal"]
        );

        let b = cfg
            .service_profile(&properties("rom-build-2", "port_a"), |p| {
                p == Path::new("/vendor/etc/init/b.rc")
            })
            .unwrap()
            .unwrap();
        assert_eq!(b.name, "rom_b");
        assert_eq!(
            b.services
                .iter()
                .map(|s| s.path.as_str())
                .collect::<Vec<_>>(),
            ["/vendor/bin/b-hal"]
        );
        assert!(
            cfg.service_profile(&properties("rom-build-3", "port_a"), |_| panic!(
                "unknown build checked vendor"
            ))
            .unwrap()
            .is_none()
        );
        assert!(
            cfg.service_profile(&properties("rom-build-1", "other_port"), |_| panic!(
                "wrong port checked vendor"
            ))
            .unwrap()
            .is_none()
        );
        assert!(
            cfg.service_profile(&HashMap::new(), |_| panic!(
                "missing fingerprint checked vendor"
            ))
            .unwrap()
            .is_none()
        );
        assert_eq!(cfg.services[0].path, "/vendor/bin/default-hal");
        let missing = cfg
            .service_profile(&properties("rom-build-1", "port_a"), |p| {
                p == Path::new("/vendor/etc/init/a.rc")
            })
            .unwrap_err();
        assert!(missing.to_string().contains("/vendor/bin/a-hal"));
    }

    #[test]
    fn rejects_ambiguous_or_invalid_service_profiles() {
        for (old, new, expected) in [
            (
                "rom-build-2",
                "rom-build-1",
                "duplicate build fingerprint and incremental version",
            ),
            (
                "ro.test.port",
                "persist.test.port",
                "installed read-only property",
            ),
            (
                "name = \"rom_b\"",
                "name = \"rom_a\"",
                "duplicate service profile name",
            ),
            (
                "/vendor/etc/init/b.rc",
                "/vendor/../system/etc/b.rc",
                "not a file path under /vendor",
            ),
            ("ab = false", "ab = true", "only for non-A/B"),
            (
                "path = \"/vendor/bin/b-hal\"",
                "path = \"/vendor/bin/b-hal\"\nuser = \"system\"",
                "given its group too",
            ),
        ] {
            let error = DeviceConfig::parse(&SERVICE_PROFILES.replace(old, new)).unwrap_err();
            assert!(
                error.to_string().contains(expected),
                "expected {expected}: {error:#}"
            );
        }
    }

    #[test]
    fn apex_loop_context_is_explicit_and_validated() {
        let plain = "[device]\ncodename = 'test'\n";
        assert!(
            DeviceConfig::parse(plain)
                .unwrap()
                .recovery
                .apex_loop_context
                .is_none()
        );
        let configured = format!("{plain}[recovery]\napex_loop_context = 'u:r:su:s0'\n");
        assert_eq!(
            DeviceConfig::parse(&configured)
                .unwrap()
                .recovery
                .apex_loop_context
                .as_deref(),
            Some("u:r:su:s0")
        );
        for context in ["", "su", "u:r:su:s0 bad", "u:r:su:s0;bad"] {
            let text = format!("{plain}[recovery]\napex_loop_context = '{context}'\n");
            assert!(DeviceConfig::parse(&text).is_err(), "{context}");
        }
    }

    #[test]
    fn ramdisk_compression_is_explicit_and_existing_devices_keep_stock() {
        let with = |value: &str| {
            DeviceConfig::parse(&format!(
                "[device]\ncodename = 'test'\n[recovery]\nramdisk_compression = '{value}'\n"
            ))
        };
        assert!(Recovery::default().ramdisk_compression.is_none());
        for (name, format) in [
            ("gzip", RamdiskCompression::Gzip),
            ("lz4", RamdiskCompression::Lz4),
            ("lzma", RamdiskCompression::Lzma),
        ] {
            assert_eq!(
                with(name).unwrap().recovery.ramdisk_compression,
                Some(format)
            );
        }
        assert!(
            with("xz").is_err(),
            "XZ is not LZMA-alone and this kernel cannot unpack it"
        );
        assert!(with("").is_err());
        let devices = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../devices");
        for path in std::fs::read_dir(devices).unwrap() {
            let path = path.unwrap().path();
            if path.extension().is_some_and(|s| s == "toml") {
                let cfg = DeviceConfig::load(&path).unwrap();
                assert_eq!(
                    cfg.recovery.ramdisk_compression,
                    (path.file_stem().unwrap() == "jason-los23")
                        .then_some(RamdiskCompression::Lzma),
                    "{}",
                    path.display()
                );
            }
        }
    }

    #[test]
    fn bundled_awk_is_opt_in_and_enabled_for_polaris() {
        assert!(!Recovery::default().awk);
        for text in [
            "[device]\ncodename = 'test'\n",
            "[device]\ncodename = 'test'\n[recovery]\ncapture_stdio = true\n",
            "[device]\ncodename = 'test'\n[recovery]\nawk = false\n",
        ] {
            assert!(!DeviceConfig::parse(text).unwrap().recovery.awk);
        }
        assert!(
            DeviceConfig::parse("[device]\ncodename = 'test'\n[recovery]\nawk = true\n")
                .unwrap()
                .recovery
                .awk
        );
        for (text, enabled) in [
            (include_str!("../tests/fixtures/polaris.toml"), true),
            (include_str!("../tests/fixtures/diting.toml"), false),
            (include_str!("../tests/fixtures/wayne.toml"), false),
            (include_str!("../tests/fixtures/jason.toml"), false),
        ] {
            assert_eq!(DeviceConfig::parse(text).unwrap().recovery.awk, enabled);
        }
    }

    #[test]
    fn fastbootd_defaults_on_independently_of_slots_and_only_polaris_opts_out() {
        assert!(Recovery::default().fastbootd);
        for config in [
            "[device]\ncodename = 'test'\n",
            "[device]\ncodename = 'test'\nab = false\n",
            "[device]\ncodename = 'test'\n[recovery]\ncapture_stdio = true\n",
        ] {
            assert!(DeviceConfig::parse(config).unwrap().recovery.fastbootd);
        }
        assert!(
            !DeviceConfig::parse("[device]\ncodename = 'test'\n[recovery]\nfastbootd = false\n")
                .unwrap()
                .recovery
                .fastbootd
        );
        for path in
            std::fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../devices")).unwrap()
        {
            let path = path.unwrap().path();
            if path.extension().is_some_and(|s| s == "toml") {
                let cfg = DeviceConfig::load(&path).unwrap();
                assert_eq!(
                    cfg.recovery.fastbootd,
                    cfg.device.codename != "polaris",
                    "{}",
                    path.display()
                );
            }
        }
    }

    #[test]
    fn qualcomm_ui_boost_is_opt_in_and_only_wayne_enables_it() {
        assert!(!Display::default().qcom_ui_boost);
        for text in [
            "[device]\ncodename = 'test'\n",
            "[device]\ncodename = 'test'\n[display]\nwidth = 1080\n",
        ] {
            assert!(!DeviceConfig::parse(text).unwrap().display.qcom_ui_boost);
        }
        for entry in
            std::fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../devices")).unwrap()
        {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|s| s == "toml") {
                let cfg = DeviceConfig::load(&path).unwrap();
                assert_eq!(
                    cfg.display.qcom_ui_boost,
                    cfg.device.codename == "wayne",
                    "{}",
                    path.display()
                );
            }
        }
    }

    #[test]
    fn fbdev_startup_power_cycle_is_preserved_unless_explicitly_skipped() {
        assert!(!Display::default().fbdev_skip_initial_power_cycle);
        for text in [
            "[device]\ncodename = 'test'\n",
            "[device]\ncodename = 'test'\nab = false\n",
            "[device]\ncodename = 'test'\n[display]\nwidth = 1080\n",
        ] {
            assert!(
                !DeviceConfig::parse(text)
                    .unwrap()
                    .display
                    .fbdev_skip_initial_power_cycle
            );
        }
        let wayne = DeviceConfig::parse(include_str!("../tests/fixtures/wayne.toml")).unwrap();
        assert!(wayne.display.fbdev_skip_initial_power_cycle);
        let haptics = wayne.haptics.unwrap();
        assert_eq!(haptics.click, None);
        assert_eq!(
            haptics.timed_output.as_deref(),
            Some("/sys/class/timed_output/vibrator")
        );
        let polaris = DeviceConfig::parse(include_str!("../tests/fixtures/polaris.toml")).unwrap();
        assert!(!polaris.display.fbdev_skip_initial_power_cycle);
    }

    #[test]
    fn jason_starts_the_installed_android_13_and_14_key_service_chains() {
        let config = DeviceConfig::parse(include_str!("../tests/fixtures/jason.toml")).unwrap();
        let selected = |sdk: &str| {
            let props = HashMap::from([("ro.build.version.sdk".into(), sdk.into())]);
            config
                .services
                .iter()
                .filter(|s| s.runs_on(&props))
                .collect::<Vec<_>>()
        };
        assert!(config.recovery.legacy_rpmb_compat);
        assert_eq!(config.partitions.mounted, ["persist"]);
        for (sdk, directory) in [
            ("33", "/system_root/system/bin/hwservicemanager"),
            ("34", "/system_root/system/system_ext/bin/hwservicemanager"),
        ] {
            let services = selected(sdk);
            assert_eq!(services.len(), 6, "SDK{sdk}");
            assert_eq!(services[0].path, "/system/bin/sh");
            assert!(services[0].oneshot);
            assert!(services[0].args[1].contains("/dev/mmcblk0rpmb"));
            assert!(services[0].args[1].contains("ln -s /dev/mmcblk0rpmb /dev/block/mmcblk0rpmb"));
            assert_eq!(services[1].path, "/system_root/system/bin/logd");
            assert_eq!(services[2].path, directory);
            assert_eq!(
                services[2].loader.as_deref(),
                Some("/apex/com.android.runtime/bin/linker64")
            );
            assert_eq!(services[3].path, "/system/bin/sh");
            assert!(services[3].args[1].contains("LD_PRELOAD=/skyward/liblegacy-rpmb-compat.so"));
            if sdk == "33" {
                assert!(services[3].args[1].contains("/apex/com.android.vndk.current/lib64"));
            }
            assert_eq!(
                services[3].ready_property.as_deref(),
                Some("vendor.sys.listeners.registered")
            );
            assert_eq!(
                services[4].path,
                "/vendor/bin/hw/android.hardware.keymaster@3.0-service"
            );
            assert_eq!(services[4].user.as_deref(), Some("nobody"));
            assert_eq!(services[4].groups, ["drmrpc"]);
            assert_eq!(
                services[5].path,
                "/vendor/bin/hw/android.hardware.gatekeeper@1.0-service"
            );
        }
        let services = selected("35");
        assert_eq!(services.len(), 5, "SDK35");
        assert_eq!(services[0].path, "/system/bin/sh");
        assert!(services[0].oneshot);
        assert!(services[0].args[1].contains("/dev/mmcblk0rpmb"));
        assert!(services[0].args[1].contains("ln -s /dev/mmcblk0rpmb /dev/block/mmcblk0rpmb"));
        assert_eq!(
            services[1].path,
            "/system_root/system/system_ext/bin/hwservicemanager"
        );
        assert_eq!(services[2].path, "/vendor/bin/qseecomd");
        assert_eq!(services[2].preload, ["/skyward/liblegacy-rpmb-compat.so"]);
        assert_eq!(
            services[3].path,
            "/vendor/bin/hw/android.hardware.keymaster@3.0-service"
        );
        assert_eq!(
            services[4].path,
            "/vendor/bin/hw/android.hardware.gatekeeper@1.0-service"
        );
        assert!(selected("29").is_empty());
    }

    #[test]
    fn legacy_fbe_can_be_selected_without_overriding_the_boot_version() {
        let jason = DeviceConfig::parse(include_str!("../tests/fixtures/jason.toml")).unwrap();
        assert!(jason.recovery.uses_legacy_fbe());
        assert!(
            jason
                .services
                .iter()
                .any(|s| s.path == "/vendor/bin/hw/android.hardware.keymaster@3.0-service")
        );
        let polaris = DeviceConfig::parse(include_str!("../tests/fixtures/polaris.toml")).unwrap();
        assert!(polaris.recovery.uses_legacy_fbe());
        let diting = DeviceConfig::parse(include_str!("../tests/fixtures/diting.toml")).unwrap();
        assert!(!diting.recovery.uses_legacy_fbe());
        let minimal = DeviceConfig::parse("[device]\ncodename = 'test'\n").unwrap();
        assert!(!minimal.recovery.uses_legacy_fbe());
        assert!(
            DeviceConfig::parse("[device]\ncodename = 'test'\n[recovery]\nlegacy_fbe = true\n")
                .is_err()
        );
    }

    #[test]
    fn jason_recreates_legacy_ext4_data_and_cache_on_wipe() {
        let jason = DeviceConfig::parse(include_str!("../tests/fixtures/jason.toml")).unwrap();
        assert!(jason.wipe.format_data_on_reset);
        let data = jason.fstab.iter().find(|e| e.mount_point == DATA).unwrap();
        assert_eq!(data.filesystem, "ext4");
        assert!(data.extras.split(',').any(|o| o == "formattable"));
        assert!(data.extras.split(',').any(|o| o == "length=-16384"));
        assert!(!data.extras.split(',').any(|o| o.starts_with("metadata_encryption")));
        let cache = jason
            .fstab
            .iter()
            .find(|e| e.mount_point == "/cache")
            .unwrap();
        assert_eq!(cache.filesystem, "ext4");
    }

    #[test]
    fn automatic_legacy_mount_selection_is_opt_in_and_requires_legacy_non_ab() {
        assert!(!Recovery::default().legacy_fbe_auto);
        for text in [
            include_str!("../tests/fixtures/diting.toml"),
            include_str!("../tests/fixtures/ishtar.toml"),
            "[device]\ncodename = 'test'\n",
        ] {
            assert!(!DeviceConfig::parse(text).unwrap().recovery.legacy_fbe_auto);
        }
        let polaris = DeviceConfig::parse(include_str!("../tests/fixtures/polaris.toml")).unwrap();
        assert!(polaris.recovery.legacy_fbe_auto);
        let jason = DeviceConfig::parse(include_str!("../tests/fixtures/jason.toml")).unwrap();
        assert!(jason.recovery.legacy_fbe_auto);
        let wayne = DeviceConfig::parse(include_str!("../tests/fixtures/wayne.toml")).unwrap();
        assert!(wayne.recovery.legacy_fbe_auto);
        assert!(wayne.recovery.manual_key_services && wayne.recovery.legacy_rpmb_compat);
        assert!(!Recovery::default().legacy_rpmb_compat);
        assert!(!polaris.recovery.legacy_rpmb_compat);
        for text in [
            "[device]\ncodename='test'\n[recovery]\nlegacy_fbe_auto=true\n",
            "[device]\ncodename='test'\nab=false\n[recovery]\nlegacy_fbe_auto=true\n",
        ] {
            assert!(DeviceConfig::parse(text).is_err());
        }
        let opt_in = DeviceConfig::parse("[device]\ncodename='test'\nab=false\n[recovery]\nlegacy_fbe=true\nlegacy_fbe_auto=true\n").unwrap();
        assert!(opt_in.recovery.legacy_fbe_auto);
    }

    #[test]
    fn cryptfs_fde_is_opt_in_and_api28_listeners_precede_keymaster() {
        assert!(!Recovery::default().legacy_fde);
        assert!(
            DeviceConfig::parse("[device]\ncodename='test'\n[recovery]\nlegacy_fde=true\n")
                .is_err()
        );
        for text in [
            include_str!("../tests/fixtures/polaris.toml"),
            include_str!("../tests/fixtures/wayne.toml"),
            include_str!("../tests/fixtures/diting.toml"),
        ] {
            assert!(!DeviceConfig::parse(text).unwrap().recovery.legacy_fde);
        }
        let jason = DeviceConfig::parse(include_str!("../tests/fixtures/jason.toml")).unwrap();
        assert!(jason.recovery.legacy_fde);
        let props = HashMap::from([("ro.build.version.sdk".into(), "28".into())]);
        let selected: Vec<_> = jason
            .services
            .iter()
            .filter(|s| s.runs_on(&props))
            .collect();
        assert_eq!(selected.len(), 3);
        assert!(selected[0].path.ends_with("/qseecomd"));
        assert_eq!(
            selected[0].ready_property.as_deref(),
            Some("vendor.sys.listeners.registered")
        );
        assert_eq!(selected[0].preload, ["/skyward/liblegacy-rpmb-compat.so"]);
        assert!(selected[2].path.contains("keymaster"));
        assert!(
            selected.iter().all(|s| s.loader.is_none()
                && s.interpreter.as_deref() == Some("/system_root/bin/linker64"))
        );
        assert!(selected.iter().all(|s| s.uses(Path::new("/system_root"))));
    }

    #[test]
    fn polaris_uses_unslotted_partitions_and_keeps_vendor_separate_from_cust() {
        let config = DeviceConfig::parse(include_str!("../tests/fixtures/polaris.toml")).unwrap();
        assert!(config.recovery.ramdisk_libraries_first);
        assert_eq!(config.display.normal_max_brightness, Some(4095));
        assert!(config.display.keep_powered);
        assert!(config.display.blocking_commits);
        assert!(config.display.pipelined_commits);
        assert!(!config.device.ab);
        assert_eq!(config.fstab.len(), 10);
        assert_eq!(config.firmware.as_ref().unwrap().partition, "modem");
        assert_eq!(
            config.recovery.apex_loop_context.as_deref(),
            Some("u:r:su:s0")
        );
        assert_eq!(config.partitions.mounted, ["cust"]);
        assert!(
            config
                .fstab
                .iter()
                .any(|e| e.mount_point == "/cust" && e.filesystem == "erofs")
        );
        let cust_ext4 = config
            .fstab
            .iter()
            .find(|e| e.mount_point == "/cust" && e.filesystem == "ext4")
            .unwrap();
        assert!(cust_ext4.options.split(',').any(|option| option == "ro"));
        assert!(
            !cust_ext4
                .options
                .split(',')
                .any(|option| option.starts_with("data=")),
            "HydrogenOS cust has no journal; a forced journal mode prevents all key services from starting"
        );
        assert!(
            config
                .services
                .iter()
                .any(|service| service.ready_hardware_service.as_deref()
                    == Some("android.hardware.keymaster@3.0::IKeymasterDevice/default"))
        );
        let los_props = HashMap::from([
            (
                "ro.build.fingerprint".into(),
                "Xiaomi/polaris/polaris:8.0.0/OPR1.170623.032/V9.5.19.0.ODGMIFA:user/release-keys"
                    .into(),
            ),
            ("ro.build.version.incremental".into(), "d1e661d4a0".into()),
            ("ro.build.version.release".into(), "11".into()),
            (
                "ro.build.version.security_patch".into(),
                "2022-09-05".into(),
            ),
            ("ro.vendor.build.security_patch".into(), "2020-12-01".into()),
            ("ro.lineage.build.version".into(), "18.1".into()),
        ]);
        let los = config
            .service_profile(&los_props, |_| true)
            .unwrap()
            .unwrap();
        assert_eq!(los.name, "polaris_a11_qsee_runtime_libs");
        let qsee = los
            .services
            .iter()
            .find(|service| service.path.ends_with("/qseecomd"))
            .unwrap();
        assert!(
            qsee.libraries
                .iter()
                .position(|path| path == "/system_root/system/lib64")
                < qsee
                    .libraries
                    .iter()
                    .position(|path| path == "/apex/com.android.vndk.current/lib64")
        );
        let mut non_lineage_props = los_props.clone();
        non_lineage_props.remove("ro.lineage.build.version");
        non_lineage_props.insert("ro.product.name".into(), "lineage_polaris".into());
        let non_lineage = config
            .service_profile(&non_lineage_props, |_| true)
            .unwrap()
            .unwrap();
        assert_eq!(non_lineage.name, "polaris_a11_qsee_runtime_libs");
        let mut other_rom_props = los_props.clone();
        other_rom_props.insert("ro.build.version.release".into(), "16".into());
        assert!(
            config
                .service_profile(&other_rom_props, |_| panic!(
                    "non-A11 build checked profile files"
                ))
                .unwrap()
                .is_none()
        );
        assert_eq!(config.service_profiles.len(), 2);
        assert!(config.recovery.preserve_stock_properties);
        let vendor = config
            .fstab
            .iter()
            .find(|e| e.mount_point == "/vendor")
            .unwrap();
        assert!(vendor.device.ends_with("/vendor"));
        assert!(
            config
                .fstab
                .iter()
                .any(|e| e.mount_point == "/cust" && e.device.ends_with("/cust"))
        );
        assert!(!config.fstab.iter().any(|e| e.mount_point == "/metadata"));
        assert_eq!(config.wipe.formats, ["data", "cache", "system", "vendor"]);
        assert!(config.wipe.format_data_on_reset);
        let data = config.fstab.iter().find(|e| e.mount_point == DATA).unwrap();
        assert_eq!(data.filesystem, "ext4");
        assert!(
            data.extras
                .split(',')
                .any(|option| option == "length=-16384")
        );
        assert!(config.backup.partitions.iter().any(|p| p == "recovery"));
        assert_eq!(config.modules.reload, Vec::<String>::new());
    }

    #[test]
    fn polaris_selects_merged_a11_libraries() {
        let config = DeviceConfig::parse(include_str!("../tests/fixtures/polaris.toml")).unwrap();
        let mut props = HashMap::from([
            ("ro.build.fingerprint".into(), "Xiaomi/polaris/polaris:8.0.0/OPR1.170623.032/V9.5.19.0.ODGMIFA:user/release-keys".into()),
            ("ro.build.version.incremental".into(), "eng.mclan.20211012.202111".into()),
            ("ro.build.version.release".into(), "11".into()),
            ("ro.build.version.security_patch".into(), "2021-10-01".into()),
        ]);
        let exthm = config.service_profile(&props, |_| true).unwrap().unwrap();
        assert_eq!(exthm.name, "polaris_a11_qsee_runtime_libs");
        let qsee = exthm
            .services
            .iter()
            .find(|s| s.path == "/vendor/bin/qseecomd")
            .unwrap();
        assert!(
            qsee.libraries
                .iter()
                .any(|path| path == "/system_root/system/apex/com.android.art.release/lib64")
        );
        assert_eq!(
            qsee.environment["ANDROID_I18N_ROOT"],
            "/apex/com.android.i18n"
        );
        assert_eq!(
            qsee.environment["ANDROID_TZDATA_ROOT"],
            "/apex/com.android.tzdata"
        );
        assert!(qsee.uses(Path::new("/apex/com.android.i18n")));
        assert!(qsee.uses(Path::new("/apex/com.android.tzdata")));
        assert!(
            exthm.services
                .iter()
                .filter(|s| s.path != qsee.path)
                .all(|s| s.environment.is_empty())
        );
        assert!(config.service_profile(&props, |path| !path.ends_with("qseecomd")).is_err());

        props.insert("ro.build.version.incremental".into(), "different-build".into());
        let still = config.service_profile(&props, |_| true).unwrap().unwrap();
        assert_eq!(still.name, "polaris_a11_qsee_runtime_libs");
    }

    #[test]
    fn polaris_selects_exthm10_services_for_the_exact_build() {
        let config = DeviceConfig::parse(include_str!("../tests/fixtures/polaris.toml")).unwrap();
        let props = HashMap::from([
            ("ro.build.fingerprint".into(), "Xiaomi/polaris/polaris:8.0.0/OPR1.170623.032/V9.5.19.0.ODGMIFA:user/release-keys".into()),
            ("ro.build.version.incremental".into(), "eng.yyy233.20200912.204911".into()),
            ("ro.build.version.sdk".into(), "29".into()),
            ("ro.build.version.security_patch".into(), "2020-08-05".into()),
        ]);
        let profile = config.service_profile(&props, |_| true).unwrap().unwrap();
        assert_eq!(profile.name, "exthm10_qsee_runtime_libs");
        assert!(config.recovery.preserve_stock_properties);
        let qsee = profile.services.iter().find(|s| s.path == "/vendor/bin/qseecomd").unwrap();
        assert!(qsee.uses(Path::new("/apex/com.android.runtime")));
        assert!(qsee.uses(Path::new("/apex/com.android.tzdata")));
        assert!(qsee.libraries.iter().any(|p| p == "/system_root/system/lib64/vndk-29"));
        assert_eq!(qsee.environment["ANDROID_RUNTIME_ROOT"], "/apex/com.android.runtime");
        assert!(profile.services.iter().any(|s| s.path == "/system_root/system/bin/hwservicemanager"));

        let mut other = props;
        other.insert("ro.build.version.incremental".into(), "another-build".into());
        assert!(config.service_profile(&other, |_| panic!("unrecognized ROM checked vendor files"))
            .unwrap().is_none());
    }

    #[test]
    fn the_commands_sit_beside_the_recovery_service_binary() {
        let folder = |path: &str| Path::new(path).parent().map(Path::to_path_buf);
        for command in ramdisk::COMMANDS {
            assert_eq!(folder(command), folder(ramdisk::RECOVERY), "{command}");
        }
    }

    #[test]
    fn pipelined_display_keeps_blocking_commits_enabled() {
        let base = "[device]\ncodename = \"polaris\"\n[display]\npipelined_commits = true\n";
        assert!(DeviceConfig::parse(base).is_err());
        assert!(DeviceConfig::parse(&format!("{base}blocking_commits = false\n")).is_err());
        let cfg = DeviceConfig::parse(&format!("{base}blocking_commits = true\n")).unwrap();
        assert!(cfg.display.blocking_commits && cfg.display.pipelined_commits);
    }

    #[test]
    fn parses_minimal() {
        let cfg = DeviceConfig::parse("[device]\ncodename = \"nezha\"\n").unwrap();
        assert_eq!(cfg.device.codename, "nezha");
        assert!(cfg.device.ab);
        assert!(!cfg.wipe.format_data_on_reset);
        assert!(!cfg.recovery.preserve_stock_properties);
        let ab_wipe = "[device]\ncodename = \"nezha\"\n[wipe]\nformat_data_on_reset = true\n";
        assert!(
            DeviceConfig::parse(ab_wipe)
                .unwrap_err()
                .to_string()
                .contains("format_data_on_reset")
        );
        assert!(!cfg.display.keep_powered);
        assert!(!cfg.display.blocking_commits);
        assert!(!cfg.display.pipelined_commits);
        assert_eq!(cfg.device.os_version_prop, "ro.build.display.id");
        assert_eq!(cfg.modules.sources, default_module_sources());
        assert!(cfg.modules.load.is_empty());
        assert_eq!(
            (cfg.firmware, cfg.wlan, cfg.update),
            (None, None, None),
            "a phone may have none of them"
        );
        assert_eq!(
            cfg.logd, None,
            "a recovery's own logd usually has all it needs"
        );
    }

    #[test]
    fn nezha_gives_its_logd_the_libraries_its_recovery_leaves_out() {
        let cfg = DeviceConfig::parse(include_str!("../tests/fixtures/nezha.toml")).unwrap();
        let logd = cfg
            .logd
            .expect("the 17 Ultra's recovery leaves out what its logd loads");
        assert_eq!(
            logd.libraries,
            [
                "/mnt/system/system/lib64/libsysutils.so",
                "/mnt/system/system/lib64/libcap.so"
            ]
        );
        let ishtar = DeviceConfig::parse(include_str!("../tests/fixtures/ishtar.toml")).unwrap();
        assert_eq!(ishtar.logd, None, "the 13 Ultra's recovery carries both");
    }

    #[test]
    fn ishtar_clicks_with_a_waveform_its_driver_keeps() {
        let cfg = DeviceConfig::parse(include_str!("../tests/fixtures/ishtar.toml")).unwrap();
        let haptics = cfg.haptics.expect("the 13 Ultra has a motor");
        assert_eq!(
            (haptics.click, haptics.resonance.as_deref()),
            (Some(0), Some("/sys/class/qcom-haptics/lra_frequency_hz"))
        );
        assert_eq!(
            haptics.strength,
            Strength {
                lightest: 0.5,
                strongest: 1.0
            }
        );
        assert!(
            !haptics.scale_samples,
            "its strength is the magnitude its driver is given"
        );
    }

    #[test]
    fn socrates_clicks_with_samples_made_as_strong_as_the_slider_says() {
        let cfg = DeviceConfig::parse(include_str!("../tests/fixtures/socrates.toml")).unwrap();
        let haptics = cfg.haptics.expect("the K60 Pro has a motor");
        assert_eq!(
            (haptics.click, haptics.resonance.as_deref()),
            (None, Some("/sys/class/qcom-haptics/lra_frequency_hz"))
        );
        assert_eq!(
            haptics.strength,
            Strength {
                lightest: 0.15,
                strongest: 1.0
            }
        );
        assert!(
            haptics.scale_samples,
            "its driver plays samples at two strengths alone"
        );
    }

    #[test]
    fn a_click_is_kept_or_made_and_its_strengths_rise() {
        let with = |body: &str| {
            DeviceConfig::parse(&format!("[device]\ncodename = \"x\"\n[haptics]\n{body}\n"))
        };
        let (strength, resonance) = (
            "strength = { lightest = 0.25, strongest = 1.0 }",
            "resonance = \"/sys/class/qcom-haptics/lra_frequency_hz\"",
        );
        assert!(
            with(&format!("{resonance}\n{strength}")).is_ok(),
            "a click made"
        );
        assert!(
            with(&format!("click = 0\n{resonance}\n{strength}")).is_ok(),
            "a click kept"
        );
        assert!(
            with(&format!("click = 0\n{strength}")).is_ok(),
            "a kept waveform plays for the screen going off too"
        );
        assert!(
            with(&format!("timed = \"/sys/class/leds/vibrator\"\n{strength}")).is_ok(),
            "a click of a timed drive"
        );
        assert!(
            with(&format!(
                "click = 0\ntimed = \"/sys/class/leds/vibrator\"\n{strength}"
            ))
            .is_err(),
            "a motor reached both ways"
        );
        assert!(
            with(&format!(
                "timed = \"/sys/class/leds/vibrator\"\ndrive = 0\n{strength}"
            ))
            .is_err(),
            "a drive of no milliseconds"
        );
        assert!(
            with(&format!("resonance = \"sys/f\"\n{strength}")).is_err(),
            "a file named from nowhere"
        );
        assert!(with(strength).is_err(), "a motor reached neither way");
        assert!(with(resonance).is_err(), "a click without its strengths");
        for (lightest, strongest) in [(0.0, 0.5), (0.5, 0.5), (0.5, 0.25), (0.25, 1.5)] {
            let s = format!(
                "{resonance}\nstrength = {{ lightest = {lightest:?}, strongest = {strongest:?} }}"
            );
            assert!(with(&s).is_err(), "{lightest} to {strongest} is refused");
        }
    }

    #[test]
    fn timed_output_uses_one_backend_and_a_positive_drive() {
        let with = |body: &str| {
            DeviceConfig::parse(&format!(
                "[device]\ncodename = \"x\"\n[haptics]\nstrength = {{ lightest = 0.5, strongest = 1.0 }}\n{body}\n"
            ))
        };
        let driver = "timed_output = \"/sys/class/timed_output/vibrator\"";
        let h = with(driver).unwrap().haptics.unwrap();
        assert_eq!(
            h.timed_output.as_deref(),
            Some("/sys/class/timed_output/vibrator")
        );
        assert_eq!(h.drive, 40);
        for extra in [
            "click = 0",
            "resonance = \"/sys/frequency\"",
            "timed = \"/sys/class/leds/vibrator\"",
            "drive = 0",
        ] {
            assert!(with(&format!("{driver}\n{extra}")).is_err(), "{extra}");
        }
        assert!(with("timed_output = \"sys/vibrator\"").is_err());
        assert!(with("timed_output = \"\"").is_err());
        assert_eq!(
            with(&format!("{driver}\ndrive = 60"))
                .unwrap()
                .haptics
                .unwrap()
                .drive,
            60
        );
    }

    #[test]
    fn a_library_for_logd_is_an_absolute_path_to_a_file() {
        let with = |library: &str| {
            DeviceConfig::parse(&format!(
                "[device]\ncodename = \"x\"\n[logd]\nlibraries = [\"{library}\"]\n"
            ))
        };
        assert!(with("/mnt/system/system/lib64/libcap.so").is_ok());
        for bad in ["lib64/libcap.so", "/", "/mnt/system/../lib64/libcap.so", ""] {
            assert!(with(bad).is_err(), "{bad} is refused");
        }
    }

    #[test]
    fn a_library_for_the_keys_is_an_absolute_path_to_a_file() {
        let with = |library: &str| {
            DeviceConfig::parse(&format!(
                "[device]\ncodename = \"x\"\n[libraries]\npaths = [\"{library}\"]\n"
            ))
        };
        assert!(with("/vendor/lib64/hw/libqtigatekeeper.so").is_ok());
        for bad in [
            "vendor/lib64/hw/libqtigatekeeper.so",
            "/",
            "/vendor/../lib64/x.so",
            "",
        ] {
            assert!(with(bad).is_err(), "{bad} is refused");
        }
    }

    #[test]
    fn haotian_is_given_the_libraries_its_programs_are_linked_against() {
        let cfg = DeviceConfig::parse(include_str!("../tests/fixtures/haotian.toml")).unwrap();
        let libraries = cfg
            .libraries
            .expect("this system version has no vndk, so the keys' programs need some");
        assert_eq!(
            libraries.paths,
            [
                "/mnt/system/system/lib64/libvndksupport.so",
                "/mnt/system/system/lib64/bootstrap/libdl_android.so",
                "/vendor/lib64/hw/libqtigatekeeper.so",
                "/vendor/lib64/hw/libEseUtils.so",
            ]
        );
        for other in [
            include_str!("../tests/fixtures/nezha.toml"),
            include_str!("../tests/fixtures/ishtar.toml"),
        ] {
            assert_eq!(
                DeviceConfig::parse(other).unwrap().libraries,
                None,
                "this one needs none extra"
            );
        }
    }

    #[test]
    fn files_handed_over_name_their_accounts_a_mode_and_absolute_paths() {
        let with = |body: &str| {
            DeviceConfig::parse(&format!("[device]\ncodename = \"x\"\n[[owners]]\n{body}\n"))
        };
        let ok = with(
            "user = \"system\"\ngroup = \"system\"\nmode = 0o664\npaths = [\"/dev/xiaomi-touch\"]",
        )
        .unwrap();
        assert_eq!(
            ok.owners,
            [Owners {
                user: "system".into(),
                group: "system".into(),
                mode: 0o664,
                paths: vec!["/dev/xiaomi-touch".into()]
            }]
        );
        assert!(
            with("user = \"system\"\ngroup = \"system\"\nmode = 0o664\npaths = []").is_err(),
            "no file"
        );
        assert!(
            with("user = \"sys tem\"\ngroup = \"system\"\nmode = 0o664\npaths = [\"/dev/a\"]")
                .is_err()
        );
        assert!(
            with("user = \"system\"\ngroup = \"system\"\nmode = 0o17777\npaths = [\"/dev/a\"]")
                .is_err(),
            "not a file's mode"
        );
        for bad in ["dev/a", "/", "/sys/../dev/a"] {
            assert!(
                with(&format!(
                    "user = \"system\"\ngroup = \"system\"\nmode = 0o664\npaths = [\"{bad}\"]"
                ))
                .is_err(),
                "{bad} is refused"
            );
        }
        assert!(
            DeviceConfig::parse("[device]\ncodename = \"x\"\n")
                .unwrap()
                .owners
                .is_empty(),
            "a phone may need none"
        );
    }

    #[test]
    fn parses_nezha() {
        let cfg = DeviceConfig::parse(include_str!("../tests/fixtures/nezha.toml")).unwrap();
        assert_eq!(cfg.device.codename, "nezha");
        assert_eq!(cfg.device.os_version_prop, "ro.mi.os.version.incremental");
        let soc = cfg.device.soc.expect("nezha names its SoC");
        assert_eq!(soc.hans, "第五代骁龙®8至尊版移动平台");
        assert_eq!(soc.en, "Snapdragon® 8 Elite Gen 5 Mobile Platform");
        assert_eq!(cfg.display.width, 1200);
        assert_eq!(cfg.display.diagonal, Some(6.9));
        assert_eq!(cfg.modules.load, ["synaptics_tcm2"]);
        assert_eq!(
            cfg.touch.writes,
            [Write {
                path: "/sys/class/touch/touch_dev/enable_touch_raw".into(),
                value: "0".into()
            }],
            "its controller reports positions itself"
        );
        assert_eq!(
            cfg.firmware,
            Some(FirmwarePartition {
                partition: "modem".into()
            })
        );
        assert_eq!(
            cfg.partitions.mounted,
            ["persist"],
            "the secure world keeps its own files there"
        );
        let [post_boot] = &cfg.services[..] else {
            panic!(
                "one program: those that use the phone's keys are read from the phone's own partitions"
            )
        };
        assert_eq!(post_boot.path, "/vendor/bin/sh");
        assert!(
            post_boot.oneshot,
            "the system's own settings for after start are made once"
        );
        assert_eq!(post_boot.args, ["/vendor/bin/init.kernel.post_boot.sh"]);
        assert_eq!(
            post_boot.libraries,
            ["/system/lib64", "/vendor/lib64"],
            "it loads the recovery's own libraries first"
        );
        let haptics = cfg.haptics.expect("the 17 Ultra has a motor");
        assert_eq!(
            (haptics.click, haptics.resonance.as_deref()),
            (None, Some("/sys/class/qcom-haptics/lra_frequency_hz")),
            "its click is made"
        );
        assert_eq!(
            haptics.strength,
            Strength {
                lightest: 0.25,
                strongest: 0.75
            },
            "past three quarters the motor rattles"
        );
        assert_eq!(
            cfg.backup.efs,
            ["modemst1", "modemst2", "fsg", "fsc", "persist"]
        );
        assert!(
            cfg.backup
                .data_skipped
                .contains(&"vendor/goodix".to_string())
        );
        assert!(cfg.wipe.logs.contains(&"/data/vendor/bsplog".to_string()));
    }

    #[test]
    fn a_program_runs_only_where_the_property_has_its_value() {
        let base = "[device]\ncodename = \"x\"\n[[service]]\npath = \"/odm/bin/a\"\n";
        let only = DeviceConfig::parse(&format!(
            "{base}when = {{ property = \"ro.sku\", value = \"p\" }}\n"
        ))
        .unwrap();
        let always = DeviceConfig::parse(base).unwrap();
        let props = |v: Option<&str>| -> HashMap<String, String> {
            v.map(|v| ("ro.sku".to_string(), v.to_string()))
                .into_iter()
                .collect()
        };
        for (value, runs) in [(Some("p"), true), (Some("q"), false), (None, false)] {
            assert_eq!(
                only.services[0].runs_on(&props(value)),
                runs,
                "with ro.sku {value:?}"
            );
            assert!(always.services[0].runs_on(&props(value)));
        }
    }

    #[test]
    fn a_program_run_once_waits_for_nothing_and_registers_nothing() {
        let base = "[device]\ncodename = \"x\"\n[[service]]\npath = \"/vendor/bin/sh\"\nargs = [\"/vendor/bin/a.sh\"]\noneshot = true\n";
        let once = DeviceConfig::parse(base).unwrap();
        assert!(once.services[0].oneshot);
        assert_eq!(once.services[0].args, ["/vendor/bin/a.sh"]);
        assert!(DeviceConfig::parse(&format!("{base}ready_property = \"vendor.a\"\n")).is_err());
        assert!(DeviceConfig::parse(&format!("{base}ready_service = \"a.IA/default\"\n")).is_err());
        assert!(DeviceConfig::parse(&format!("{base}registers = [\"a.IB/default\"]\n")).is_err());
        let kept = DeviceConfig::parse(
            "[device]\ncodename = \"x\"\n[[service]]\npath = \"/vendor/bin/a\"\n",
        )
        .unwrap();
        assert!(
            !kept.services[0].oneshot && kept.services[0].args.is_empty(),
            "a program is kept running unless it says otherwise"
        );
    }

    #[test]
    fn a_program_runs_as_its_user_in_its_groups_keeping_named_capabilities() {
        let base = "[device]\ncodename = \"x\"\n[[service]]\npath = \"/odm/bin/a\"\n";
        let root = DeviceConfig::parse(base).unwrap();
        let s = &root.services[0];
        assert_eq!(
            (s.user.as_ref(), s.groups.len(), s.capabilities.len()),
            (None, 0, 0),
            "root, as init runs one that names no user"
        );
        let named = DeviceConfig::parse(&format!("{base}user = \"system\"\ngroups = [\"system\", \"drmrpc\"]\ncapabilities = [\"WAKE_ALARM\"]\n")).unwrap();
        let s = &named.services[0];
        assert_eq!(
            (s.user.as_deref(), &s.groups[..], &s.capabilities[..]),
            (
                Some("system"),
                &["system".to_string(), "drmrpc".to_string()][..],
                &["WAKE_ALARM".to_string()][..]
            )
        );
        assert!(
            DeviceConfig::parse(&format!("{base}user = \"system\"\n")).is_err(),
            "a user without its group"
        );
        assert!(
            DeviceConfig::parse(&format!(
                "{base}user = \"system\"\ngroups = [\"system\"]\ncapabilities = [\"WAKE\"]\n"
            ))
            .is_err(),
            "no such capability"
        );
        assert!(
            DeviceConfig::parse(&format!(
                "{base}user = \"sys tem\"\ngroups = [\"system\"]\n"
            ))
            .is_err()
        );
        assert_eq!(
            [
                capability("CHOWN"),
                capability("SETPCAP"),
                capability("WAKE_ALARM"),
                capability("BLOCK_SUSPEND"),
                capability("CHECKPOINT_RESTORE"),
                capability("CAP_CHOWN")
            ],
            [Some(0), Some(8), Some(35), Some(36), Some(40), None],
            "numbered as the kernel numbers them, named as init names them"
        );
    }

    #[test]
    fn each_phones_programs_run_as_their_init_scripts_run_them() {
        let nezha = DeviceConfig::parse(include_str!("../tests/fixtures/nezha.toml")).unwrap();
        let ishtar = DeviceConfig::parse(include_str!("../tests/fixtures/ishtar.toml")).unwrap();
        for s in nezha.services.iter().chain(&ishtar.services) {
            assert!(
                s.user.is_some(),
                "{} names the user its init script does",
                s.path
            );
        }
        let find = |cfg: &DeviceConfig, path: &str| {
            cfg.services
                .iter()
                .find(|s| s.path == path)
                .cloned()
                .expect("listed")
        };
        let post_boot = find(&nezha, "/vendor/bin/sh");
        assert_eq!(
            (post_boot.user.as_deref(), &post_boot.groups[..]),
            (
                Some("root"),
                &["root", "system", "wakelock", "graphics"].map(str::to_string)[..]
            )
        );
        let touch = find(&ishtar, "/odm/bin/touch_report");
        assert_eq!(
            (touch.user.as_deref(), &touch.capabilities[..]),
            (Some("system"), &["SYS_NICE".to_string()][..])
        );
    }

    #[test]
    fn diting_keeps_explicit_key_services_and_their_runtime_overrides() {
        let cfg = DeviceConfig::parse(include_str!("../tests/fixtures/diting.toml")).unwrap();
        assert!(cfg.recovery.manual_key_services);
        assert!(cfg.recovery.ramdisk_libraries_only && cfg.recovery.capture_stdio);
        let aidl = cfg
            .services
            .iter()
            .find(|s| {
                s.path
                    .ends_with("android.hardware.security.keymint-service-qti")
                    && s.when.as_ref().is_some_and(|w| w.value == "36")
            })
            .unwrap();
        assert_eq!(
            aidl.loader.as_deref(),
            Some("/system/bin/bootstrap/linker64")
        );
        assert_eq!(aidl.libraries[0], "/mnt/system/system/lib64/bootstrap");
        assert_eq!(aidl.libraries[1], "/mnt/system/system/lib64");
        let hw = cfg
            .services
            .iter()
            .find(|s| s.path.ends_with("/hwservicemanager"))
            .unwrap();
        assert_eq!(
            hw.description.as_deref(),
            Some("/vendor/etc/vintf/manifest/android.hardware.wifi.supplicant.xml")
        );
        let automatic = DeviceConfig::parse(
            r#"[device]
codename = "sample"
"#,
        )
        .unwrap();
        assert!(
            !automatic.recovery.manual_key_services,
            "new upstream discovery remains the default"
        );
    }

    #[test]
    fn each_phone_names_the_stock_build_its_recovery_is_made_on() {
        for (text, version) in [
            (
                include_str!("../tests/fixtures/nezha.toml"),
                "OS4.0.4.0.XPACNXM",
            ),
            (
                include_str!("../tests/fixtures/ishtar.toml"),
                "OS3.0.308.0.WMACNXM",
            ),
            (
                include_str!("../tests/fixtures/pudding.toml"),
                "OS4.0.4.0.XPCCNXM",
            ),
            (
                include_str!("../tests/fixtures/pandora.toml"),
                "OS4.0.4.0.XBLCNXM",
            ),
            (
                include_str!("../tests/fixtures/popsicle.toml"),
                "OS4.0.4.0.XPBCNXM",
            ),
            (
                include_str!("../tests/fixtures/myron.toml"),
                "OS4.0.4.0.XPMCNXM",
            ),
            (
                include_str!("../tests/fixtures/songyuan.toml"),
                "OS4.0.4.0.XGNCNXM",
            ),
            (
                include_str!("../tests/fixtures/athens.toml"),
                "OS4.0.4.0.XPICNXM",
            ),
            (
                include_str!("../tests/fixtures/diting.toml"),
                "OS3.0.3.0.VLFCNXM",
            ),
            (
                include_str!("../tests/fixtures/fuxi.toml"),
                "OS3.0.309.0.WMCCNXM",
            ),
            (
                include_str!("../tests/fixtures/nuwa.toml"),
                "OS3.0.312.0.WMBCNXM",
            ),
            (
                include_str!("../tests/fixtures/socrates.toml"),
                "OS3.0.304.0.WMKCNXM",
            ),
            (
                include_str!("../tests/fixtures/houji.toml"),
                "OS4.0.2.0.XNCCNXM",
            ),
            (
                include_str!("../tests/fixtures/shennong.toml"),
                "OS3.0.309.0.WNBCNXM",
            ),
            (
                include_str!("../tests/fixtures/aurora.toml"),
                "OS3.0.308.0.WNACNXM",
            ),
            (
                include_str!("../tests/fixtures/dada.toml"),
                "OS4.0.4.0.XOCCNXM",
            ),
            (
                include_str!("../tests/fixtures/haotian.toml"),
                "OS3.0.309.0.WOBCNXM",
            ),
            (
                include_str!("../tests/fixtures/xuanyuan.toml"),
                "OS3.0.314.0.WOACNXM",
            ),
            (
                include_str!("../tests/fixtures/byron.toml"),
                "OS3.0.310.0.WAFCNXM",
            ),
            (
                include_str!("../tests/fixtures/zorn.toml"),
                "OS3.0.309.0.WOKCNXM",
            ),
            (
                include_str!("../tests/fixtures/miro.toml"),
                "OS3.0.305.0.WOMCNXM",
            ),
            (
                include_str!("../tests/fixtures/annibale.toml"),
                "OS3.0.307.0.WPKCNXM",
            ),
            (
                include_str!("../tests/fixtures/warsaw.toml"),
                "OS3.0.309.0.WHPCNXM",
            ),
        ] {
            let stock = DeviceConfig::parse(text)
                .unwrap()
                .stock
                .expect("a stock build to build on");
            assert_eq!(stock.version, version);
            let package = stock.package.as_deref().expect("a package");
            assert!(
                package.ends_with(".zip") && package.contains(&format!("/{version}/")),
                "{package}"
            );
        }
    }

    #[test]
    fn a_stock_build_is_a_full_package_over_https_and_a_sha_256() {
        let ok = "[device]\ncodename = \"x\"\n[stock]\nversion = \"OS1.0.1.0.XXXCNXM\"\npackage = \"https://d.example/OS1.0.1.0.XXXCNXM/x-ota_full-OS1.0.1.0.XXXCNXM-user-16.0-0123456789.zip\"\n";
        let hash = "faa425b10231a0cfe2d74ff34f344f032ee2d891ea5e9420bf4e67cd86d622a7";
        assert!(DeviceConfig::parse(&format!("{ok}recovery = \"{hash}\"\n")).is_ok());
        assert!(
            DeviceConfig::parse(&format!("{ok}recovery = \"{}\"\n", hash.to_uppercase())).is_err(),
            "in lowercase"
        );
        assert!(
            DeviceConfig::parse(&format!("{ok}recovery = \"{}\"\n", &hash[1..])).is_err(),
            "too short"
        );
        let plain = ok.replace("https://", "http://");
        assert!(
            DeviceConfig::parse(&format!("{plain}recovery = \"{hash}\"\n")).is_err(),
            "over plain HTTP"
        );
        let other = ok.replace("version = \"OS1.0.1.0", "version = \"OS1.0.2.0");
        assert!(
            DeviceConfig::parse(&format!("{other}recovery = \"{hash}\"\n")).is_err(),
            "the package of another build"
        );
        assert_eq!(
            DeviceConfig::parse("[device]\ncodename = \"x\"\n")
                .unwrap()
                .stock,
            None
        );
    }

    #[test]
    fn the_firmware_partition_is_named_plainly() {
        let base = "[device]\ncodename = \"x\"\n[firmware]\n";
        assert!(DeviceConfig::parse(&format!("{base}partition = \"modem\"\n")).is_ok());
        assert!(DeviceConfig::parse(&format!("{base}partition = \"by-name/modem\"\n")).is_err());
        assert!(DeviceConfig::parse(&format!("{base}partition = \"\"\n")).is_err());
    }

    #[test]
    fn a_partition_mounted_as_the_phone_mounts_it_is_named_plainly() {
        let with = |name: &str| {
            DeviceConfig::parse(&format!(
                "[device]\ncodename = \"x\"\n[partitions]\nmounted = [\"{name}\"]\n"
            ))
        };
        assert_eq!(with("persist").unwrap().partitions.mounted, ["persist"]);
        assert!(with("by-name/persist").is_err());
        assert!(with("").is_err());
        assert!(
            DeviceConfig::parse("[device]\ncodename = \"x\"\n")
                .unwrap()
                .partitions
                .mounted
                .is_empty(),
            "a phone may need none"
        );
    }

    #[test]
    fn parses_ishtar() {
        let cfg = DeviceConfig::parse(include_str!("../tests/fixtures/ishtar.toml")).unwrap();
        assert_eq!(cfg.device.codename, "ishtar");
        assert_eq!(
            (cfg.display.width, cfg.display.height, cfg.display.density),
            (1440, 3200, 560)
        );
        assert_eq!(cfg.modules.load, ["fts_touch_spi"]);
        assert!(cfg.touch.writes.is_empty(), "its own touch processing runs");
        let [touch_owners] = &cfg.owners[..] else {
            panic!("one run of the touch layer's files")
        };
        assert_eq!(
            (
                touch_owners.user.as_str(),
                touch_owners.group.as_str(),
                touch_owners.mode
            ),
            ("system", "system", 0o664)
        );
        assert!(
            touch_owners.paths.iter().any(|p| p == "/dev/xiaomi-touch"),
            "the touch processing, run as system, opens the touch layer's node"
        );
        assert!(
            cfg.firmware.is_none(),
            "its recovery mounts the modem partition itself"
        );
        let paths: Vec<&str> = cfg.services.iter().map(|s| s.path.as_str()).collect();
        assert_eq!(
            paths,
            ["/odm/bin/touch_report", "/odm/bin/touchsensor"],
            "the touch processing: the programs that use the phone's keys are read from the phone's own partitions"
        );
        assert_eq!(cfg.services[1].libraries, ["/odm/lib64", "/system/lib64"]);
        for s in &cfg.services {
            assert_eq!(
                (
                    s.ready_property.as_ref(),
                    s.ready_service.as_ref(),
                    s.ready_hardware_service.as_ref()
                ),
                (None, None, None),
                "the touch programs are ready as soon as they run"
            );
        }
        assert_eq!(
            cfg.backup.efs,
            ["modemst1", "modemst2", "fsg", "fsc", "persist"]
        );
        assert!(
            cfg.backup
                .data_skipped
                .contains(&"vendor/tzstorage".to_string())
        );
    }

    #[test]
    fn the_phone_is_read_from_a_configuration_this_build_cannot_read_whole() {
        assert_eq!(
            codename(include_str!("../tests/fixtures/ishtar.toml")).unwrap(),
            "ishtar"
        );
        let later = "[device]\ncodename = \"x\"\nab = \"no longer a switch\"\n[display]\nwidth = \"wide\"\n[aurora]\nnew = 1\n";
        assert!(DeviceConfig::parse(later).is_err());
        assert_eq!(codename(later).unwrap(), "x");
        assert!(
            codename("[display]\nwidth = 1440\n").is_err(),
            "a configuration that names no phone"
        );
    }

    #[test]
    fn what_a_backup_takes_in_is_named_plainly() {
        let base = "[device]\ncodename = \"x\"\n";
        assert!(
            DeviceConfig::parse(&format!("{base}[backup]\nefs = [\"by-name/fsg\"]\n")).is_err()
        );
        assert!(
            DeviceConfig::parse(&format!(
                "{base}[backup]\ndata_skipped = [\"/data/vendor\"]\n"
            ))
            .is_err()
        );
        assert!(
            DeviceConfig::parse(&format!(
                "{base}[backup]\ndata_skipped = [\"vendor/../system\"]\n"
            ))
            .is_err()
        );
        assert!(
            DeviceConfig::parse(&format!(
                "{base}[backup]\ndata_skipped = [\"vendor_de/*/fpdata\"]\n"
            ))
            .is_ok()
        );
    }

    #[test]
    fn the_phones_own_logs_are_folders_inside_the_data_partition() {
        let cfg = DeviceConfig::parse(include_str!("../tests/fixtures/ishtar.toml")).unwrap();
        assert!(cfg.wipe.logs.contains(&"/data/vendor/diag".to_string()));
        assert!(
            DeviceConfig::parse("[device]\ncodename = \"x\"\n")
                .unwrap()
                .wipe
                .logs
                .is_empty(),
            "a phone may have none"
        );
        for bad in [
            "/data",
            "/data/",
            "/metadata/logs",
            "data/log",
            "/data/../system",
        ] {
            let text = format!("[device]\ncodename = \"x\"\n[wipe]\nlogs = [\"{bad}\"]\n");
            assert!(DeviceConfig::parse(&text).is_err(), "{bad} is refused");
        }
    }

    #[test]
    fn ishtar_brings_its_wlan_up_from_its_own_partitions() {
        let cfg = DeviceConfig::parse(include_str!("../tests/fixtures/ishtar.toml")).unwrap();
        let wlan = cfg.wlan.expect("the 13 Ultra's WLAN is described");
        assert_eq!(wlan.modules, ["qca_cld3_kiwi_v2"]);
        assert_eq!(
            wlan.writes,
            [Write {
                path: "/sys/kernel/cnss/fs_ready".into(),
                value: "1".into()
            }]
        );
        assert_eq!(wlan.firmware[0].partition, None);
        assert_eq!(wlan.firmware[1].partition.as_deref(), Some("persist"));
        assert_eq!(wlan.firmware[1].path, "kiwi_v2/wlan_mac.bin");
        assert_eq!(wlan.interface, "wlan0");
        assert_eq!(
            wlan.service,
            "android.hardware.wifi.supplicant.ISupplicant/default"
        );
        assert!(!wlan.qcom_remote_storage);
        assert_eq!(wlan.probe, "http://connect.rom.miui.com/generate_204");
        assert_eq!(
            cfg.update.expect("its update server is known").server,
            "https://update.miui.com/updates/miotaV3.php"
        );
    }

    #[test]
    fn nezha_brings_its_wlan_up_from_its_own_partitions() {
        let cfg = DeviceConfig::parse(include_str!("../tests/fixtures/nezha.toml")).unwrap();
        assert!(
            cfg.modules.sources.iter().any(|s| s == "system_dlkm"),
            "the kernel's own modules are a source"
        );
        let wlan = cfg.wlan.expect("the 17 Ultra's WLAN is described");
        assert_eq!(wlan.modules, ["rfkill", "qca_cld3_peach_v2"]);
        assert_eq!(
            wlan.writes,
            [Write {
                path: "/sys/kernel/cnss/fs_ready".into(),
                value: "1".into()
            }]
        );
        assert!(
            wlan.firmware.is_empty(),
            "the vendor's own links reach its settings and persist's MAC address"
        );
        assert_eq!(
            wlan.libraries,
            ["/system/lib64", "/vendor/lib64"],
            "the recovery's own libraries come first"
        );
        assert_eq!(
            wlan.probe, "http://connect.rom.miui.com/generate_204",
            "as the stock system asks it"
        );
        assert_eq!(
            cfg.update.expect("its update server is known").server,
            "https://update.miui.com/updates/miotaV3.php"
        );
    }

    #[test]
    fn a_wlan_is_probed_over_plain_http() {
        let base = "[device]\ncodename = \"x\"\n[wlan]\nmodules = []\ninterface = \"wlan0\"\nsupplicant = \"/s\"\nservice = \"a/b\"\n";
        assert!(
            DeviceConfig::parse(&format!(
                "{base}probe = \"http://connect.rom.miui.com/generate_204\"\n"
            ))
            .is_ok()
        );
        assert!(
            DeviceConfig::parse(&format!(
                "{base}probe = \"https://connect.rom.miui.com/generate_204\"\n"
            ))
            .is_err(),
            "a login cannot answer in its stead"
        );
        assert!(
            DeviceConfig::parse(base).is_err(),
            "a WLAN says how it is probed"
        );
    }

    #[test]
    fn polaris_starts_its_builtin_wlan_with_its_installed_runtime() {
        let cfg = DeviceConfig::parse(include_str!("../tests/fixtures/polaris.toml")).unwrap();
        let wlan = cfg.wlan.expect("MIX 2S has a WLAN profile");
        assert!(
            wlan.modules.is_empty(),
            "the patched 4.19 kernel has the driver built in"
        );
        assert_eq!(
            wlan.writes,
            [
                Write {
                    path: "/sys/kernel/boot_adsp/boot".into(),
                    value: "1".into()
                },
                Write {
                    path: "/dev/wlan".into(),
                    value: "ON\0".into()
                },
            ]
        );
        assert_eq!(
            wlan.writes[1].value.as_bytes(),
            b"ON\0",
            "the kernel copies exactly three bytes"
        );
        assert_eq!(wlan.interface, "wlan0");
        assert_eq!(
            wlan.loader.as_deref(),
            Some("/apex/com.android.runtime/bin/linker64")
        );
        assert_eq!(wlan.supplicant, "/vendor/bin/hw/wpa_supplicant");
        assert_eq!(wlan.service, "auto");
        assert!(wlan.qcom_remote_storage);
        assert_eq!(wlan.firmware[0].path, "/vendor/etc/wifi/WCNSS_qcom_cfg.ini");
        assert_eq!(wlan.firmware[0].name, "wlan/qca_cld/WCNSS_qcom_cfg.ini");
        assert_eq!(wlan.firmware[1].partition.as_deref(), Some("persist"));
        assert_eq!(wlan.firmware[1].path, "wlan_mac.bin");
        assert!(wlan.firmware[1].optional);
        let daemon = wlan
            .services
            .iter()
            .find(|s| s.path == "/vendor/bin/cnss-daemon")
            .unwrap();
        assert_eq!(daemon.args, ["-n", "-l"]);
        assert!(daemon.runs_on(&HashMap::from([(
            "ro.build.version.sdk".into(),
            "36".into()
        )])));
        assert!(daemon.runs_on(&HashMap::from([(
            "ro.build.version.sdk".into(),
            "30".into()
        )])));
        assert!(
            daemon.ready_property.is_none()
                && daemon.ready_service.is_none()
                && daemon.ready_hardware_service.is_none()
        );
    }

    #[test]
    fn remote_storage_requires_the_complete_ordered_stack_and_is_opt_in() {
        let base = include_str!("../tests/fixtures/polaris.toml");
        assert!(
            DeviceConfig::parse(base)
                .unwrap()
                .wlan
                .unwrap()
                .qcom_remote_storage
        );
        assert!(
            !DeviceConfig::parse(
                &base.replace("qcom_remote_storage = true", "qcom_remote_storage = false")
            )
            .unwrap()
            .wlan
            .unwrap()
            .qcom_remote_storage
        );
        for bad in [
            base.replace("path = \"/vendor/bin/rmt_storage\"", "path = \"/vendor/bin/not-rmt_storage\""),
            base.replace("path = \"/vendor/bin/pm-service\"", "when = { property = \"ro.build.version.sdk\", value = \"36\" }\npath = \"/vendor/bin/pm-service\""),
            base.replace("path = \"/vendor/bin/qrtr-ns\"", "oneshot = true\npath = \"/vendor/bin/qrtr-ns\""),
        ] {
            assert!(DeviceConfig::parse(&bad).is_err());
        }
        for text in [
            include_str!("../tests/fixtures/diting.toml"),
        ] {
            assert!(
                !DeviceConfig::parse(text)
                    .unwrap()
                    .wlan
                    .is_some_and(|w| w.qcom_remote_storage)
            );
        }
        // The Note 3 and Mi 6X Wi-Fi configurations opt in, and parsing them
        // holds the complete ordered SDM660 remote storage stack in place.
        for (text, codename) in [
            (include_str!("../tests/fixtures/jason.toml"), "jason"),
            (include_str!("../tests/fixtures/wayne.toml"), "wayne"),
        ] {
            let cfg = DeviceConfig::parse(text).unwrap();
            assert_eq!(cfg.device.codename, codename);
            let wlan = cfg.wlan.unwrap();
            assert!(wlan.qcom_remote_storage && wlan.qcom_remote_storage_zram);
            assert_eq!(wlan.supplicant, "/skyward/jason-wpa-supplicant");
            assert!(wlan.service.is_empty());
            assert_eq!(wlan.services[0].path, "/skyward/qrtr-ns");
            assert_eq!(
                wlan.services.iter().map(|s| s.path.as_str()).collect::<Vec<_>>(),
                [
                    "/skyward/qrtr-ns",
                    "/vendor/bin/vndservicemanager",
                    "/vendor/bin/pd-mapper",
                    "/vendor/bin/tftp_server",
                    "/vendor/bin/rmt_storage",
                    "/vendor/bin/pm-service",
                    "/vendor/bin/pm-proxy",
                    "/vendor/bin/cnss-daemon",
                ]
            );
        }
    }

    #[test]
    fn firmware_is_named_from_the_loaders_folders_and_found_plainly() {
        let base = "[device]\ncodename = \"x\"\n[wlan]\nmodules = []\ninterface = \"wlan0\"\nsupplicant = \"/s\"\nservice = \"a/b\"\nprobe = \"http://p/\"\n";
        let with = |file: &str| DeviceConfig::parse(&format!("{base}firmware = [{file}]\n"));
        assert!(with("{ name = \"wlan/a.ini\", path = \"/vendor/etc/a.ini\" }").is_ok());
        assert!(
            with("{ name = \"wlan/mac.bin\", partition = \"persist\", path = \"kiwi/mac.bin\" }")
                .is_ok()
        );
        assert!(with("{ name = \"/etc/firmware/a.ini\", path = \"/vendor/etc/a.ini\" }").is_err());
        assert!(with("{ name = \"../a.ini\", path = \"/vendor/etc/a.ini\" }").is_err());
        assert!(with("{ name = \"a.ini\", path = \"vendor/etc/a.ini\" }").is_err());
        assert!(
            with("{ name = \"mac.bin\", partition = \"persist\", path = \"/kiwi/mac.bin\" }")
                .is_err()
        );
        assert!(
            with("{ name = \"mac.bin\", partition = \"by-name/persist\", path = \"mac.bin\" }")
                .is_err()
        );
        let file = |file: &str| with(file).unwrap().wlan.unwrap().firmware.remove(0);
        assert!(
            !file("{ name = \"wlan/a.ini\", path = \"/vendor/etc/a.ini\" }").optional,
            "a phone has each file unless it is said it may not"
        );
        assert!(file("{ name = \"wlan/mac.bin\", partition = \"persist\", path = \"kiwi/mac.bin\", optional = true }").optional);
    }

    #[test]
    fn socrates_brings_its_wlan_up_without_a_mac_address_in_persist() {
        let cfg = DeviceConfig::parse(include_str!("../tests/fixtures/socrates.toml")).unwrap();
        let ishtar = DeviceConfig::parse(include_str!("../tests/fixtures/ishtar.toml"))
            .unwrap()
            .wlan
            .unwrap();
        let wlan = cfg.wlan.expect("the K60 Pro's WLAN is described");
        let [settings, address] = &wlan.firmware[..] else {
            panic!("its settings and its MAC address")
        };
        assert!(
            !settings.optional,
            "the driver does not start without its settings"
        );
        assert_eq!(
            (
                address.partition.as_deref(),
                address.path.as_str(),
                address.optional
            ),
            (Some("persist"), "kiwi_v2/wlan_mac.bin", true)
        );
        let required = Wlan {
            firmware: vec![
                settings.clone(),
                Firmware {
                    optional: false,
                    ..address.clone()
                },
            ],
            ..wlan.clone()
        };
        assert_eq!(required, ishtar, "the 13 Ultra's chip, driven the same");
        assert_eq!(
            cfg.update.expect("its update server is known").server,
            "https://update.miui.com/updates/miotaV3.php"
        );
    }

    #[test]
    fn module_preparation_requires_explicit_names_and_valid_firmware_paths() {
        let with = |body: &str| {
            DeviceConfig::parse(&format!("[device]\ncodename = \"x\"\n[modules]\n{body}"))
        };
        assert!(with("load = [\"goodix_core\"]\nreload = [\"goodix_core\"]").is_ok());
        assert!(with("load = []\nreload = [\"goodix_core\"]").is_err());
        assert!(with("load = [\"../driver\"]\nreload = [\"../driver\"]").is_err());
        assert!(with("load = [\"\"]\nreload = [\"\"]").is_err());
        assert!(with("firmware = [{ name = \"panel.bin\", partition = \"vendor\", path = \"firmware/panel.bin\" }]").is_ok());
        assert!(
            with("firmware = [{ name = \"../panel.bin\", path = \"/vendor/panel.bin\" }]").is_err()
        );
        assert!(with("firmware = [{ name = \"panel.bin\", partition = \"vendor\", path = \"../panel.bin\" }]").is_err());
    }

    #[test]
    fn wlan_runtime_overrides_are_optional_and_absolute() {
        let base = "[device]\ncodename = \"x\"\n[wlan]\nmodules = []\ninterface = \"wlan0\"\nsupplicant = \"/s\"\nservice = \"a/b\"\nprobe = \"http://p/\"\n";
        let cfg = DeviceConfig::parse(base).unwrap();
        let wlan = cfg.wlan.unwrap();
        assert!(wlan.loader.is_none() && wlan.preload.is_empty());
        assert!(
            DeviceConfig::parse(&format!(
                "{base}loader = \"/system/bin/bootstrap/linker64\"\npreload = [\"/apex/ssl.so\"]"
            ))
            .is_ok()
        );
        assert!(DeviceConfig::parse(&format!("{base}loader = \"linker64\"")).is_err());
        assert!(DeviceConfig::parse(&format!("{base}preload = [\"ssl.so\"]")).is_err());
    }

    #[test]
    fn services_use_the_partitions_they_run_from() {
        let cfg = DeviceConfig::parse(include_str!("../tests/fixtures/ishtar.toml")).unwrap();
        let [report, sensor] = &cfg.services[..] else {
            panic!("ishtar keeps its two touch programs running")
        };
        assert!(report.uses(Path::new("/odm")));
        assert!(sensor.uses(Path::new("/odm")));
        assert!(
            !report.uses(Path::new("/odm_dlkm")),
            "a longer name is another partition"
        );
        assert!(
            !sensor.uses(Path::new("/mnt/system")),
            "its /system/lib64 is the recovery's own"
        );
        assert!(!report.uses(Path::new("/vendor")));
        let nezha = DeviceConfig::parse(include_str!("../tests/fixtures/nezha.toml")).unwrap();
        assert!(
            nezha.services[0].uses(Path::new("/vendor")),
            "its shell and its libraries are the vendor partition's"
        );
    }
}
