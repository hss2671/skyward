//! Isolated cryptfs derivation probe. Userdata is never opened for writing.
#[cfg(target_os = "android")]
fn main() -> anyhow::Result<()> {
    use anyhow::{Context, ensure};
    use skyward_crypto::{
        fde::{FOOTER_BYTES, FOOTER_RESERVED, Footer},
        keymaster3::Keymaster3,
    };
    use std::{
        fs::OpenOptions,
        os::{
            fd::AsRawFd,
            unix::fs::{FileExt, OpenOptionsExt},
        },
    };
    let path = "/dev/block/bootdevice/by-name/userdata";
    let disk = OpenOptions::new().read(true).open(path)?;
    let mut size = 0u64;
    ensure!(
        unsafe { libc::ioctl(disk.as_raw_fd(), 0x80081272u32 as libc::c_int, &mut size) } == 0,
        "BLKGETSIZE64: {}",
        std::io::Error::last_os_error()
    );
    let mut raw = vec![0; FOOTER_BYTES];
    disk.read_exact_at(
        &mut raw,
        size.checked_sub(FOOTER_RESERVED)
            .context("small userdata")?,
    )?;
    let footer = Footer::parse(&raw, size)?.context("no cryptfs footer")?;
    raw.fill(0);
    println!(
        "FDE v1.3, sectors={}, default={}, verifier={}",
        footer.sectors,
        footer.default_password,
        footer.verifier_present()
    );
    let binder = skyward_binder::driver::Binder::hardware()?;
    let km = if std::env::var_os("FDE_NATIVE").is_some() {
        None
    } else {
        Some(Keymaster3::open(&binder)?)
    };
    let derived = footer.derive_default(|blob, input| {
        if std::env::var_os("FDE_NATIVE").is_some() {
            use std::{
                io::{Read, Write},
                process::{Command, Stdio},
            };
            let mut command = Command::new("/tmp/fde-native-sign");
            if std::env::var_os("FDE_OLD").is_some() {
                command.arg("old");
            }
            let mut child = command
                .env(
                    "LD_LIBRARY_PATH",
                    "/system_root/vendor/lib64:/system_root/lib64/vndk-sp-28:/system_root/lib64",
                )
                .env("LD_PRELOAD", "/tmp/fde-log-stderr.so")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()?;
            let mut stdin = child.stdin.take().unwrap();
            stdin.write_all(&(blob.len() as u32).to_le_bytes())?;
            stdin.write_all(blob)?;
            stdin.write_all(input)?;
            drop(stdin);
            let mut result = Vec::new();
            child.stdout.take().unwrap().read_to_end(&mut result)?;
            child.wait()?;
            ensure!(result.len() >= 4, "native signer returned no status");
            let code = i32::from_le_bytes(result[..4].try_into()?);
            ensure!(code == 0, "native signer error {code}");
            ensure!(
                result.len() == 264 && u32::from_le_bytes(result[4..8].try_into()?) == 256,
                "invalid native signature length"
            );
            return Ok(result[8..].to_vec());
        }
        use skyward_binder::hidl::{self, Answer, Message};
        let dev = hidl::find(&binder, skyward_crypto::keymaster3::INTERFACE, "default")?.unwrap();
        let mut call = Message::call(skyward_crypto::keymaster3::INTERFACE);
        call.bytes(blob);
        call.bytes(&[]);
        call.bytes(&[]);
        let reply = dev.transact(5, &call)?;
        let mut read = Answer::new(reply.bytes());
        read.status()?;
        let code = read.i32()?;
        println!("key characteristics={code}");
        if code == 0 {
            let frames = read.pointed()?;
            for (label, frame) in ["software", "hardware"].iter().zip(frames.as_chunks::<16>().0) {
                let count = u32::from_le_bytes(frame[8..12].try_into()?) as usize;
                let raw = read.pointed()?;
                ensure!(raw.len() == count * 32, "bad characteristics");
                for p in raw.as_chunks::<32>().0 {
                    let tag = u32::from_le_bytes(p[..4].try_into()?);
                    let val = u64::from_le_bytes(p[8..16].try_into()?);
                    let _ = read.pointed()?;
                    if tag >> 28 != 9 {
                        println!("{label} tag={tag:#x} value={val}");
                    }
                }
            }
        }
        km.as_ref().unwrap().cryptfs_sign(blob, input)
    })?;
    println!("KDF5 derived (secret remains in memory)");
    ensure!(
        footer.verifier_present(),
        "no intermediate verifier; refusing hardware password activation"
    );
    let verified = footer.verify(&derived)?;
    println!("intermediate verifier match={verified}");
    ensure!(
        verified,
        "cryptfs intermediate-key verification failed; hardware password was not submitted"
    );
    let action = std::env::args().nth(1);
    if action.as_deref() != Some("read") && action.as_deref() != Some("mount-ro") {
        return Ok(());
    }
    ensure!(
        !std::fs::read_to_string("/proc/mounts")?
            .lines()
            .any(|line| line.split_whitespace().nth(1) == Some("/data")),
        "data is mounted; refusing to change ICE state"
    );
    // Match cryptfs_hw's normal unlock request once, never update/wipe keys.
    #[repr(C)]
    struct CreateKey {
        hash: [u8; 32],
        usage: u32,
    }
    let qsee = OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/qseecom")?;
    let mut request = CreateKey {
        hash: derived.hardware_password(),
        usage: 4,
    };
    let ret = unsafe { libc::ioctl(qsee.as_raw_fd(), 0xc0249711u32 as libc::c_int, &mut request) };
    request.hash.fill(0);
    ensure!(
        ret == 0,
        "load existing SDCC FDE key: result={ret}, {}",
        std::io::Error::last_os_error()
    );
    println!("existing SDCC FDE key loaded");
    struct Flag<'a>(&'a std::fs::File);
    impl Drop for Flag<'_> {
        fn drop(&mut self) {
            let mut zero = 0i32;
            unsafe {
                libc::ioctl(self.0.as_raw_fd(), 0xc004972bu32 as libc::c_int, &mut zero);
            }
        }
    }
    let reset = Flag(&qsee);
    let mut mode = 2i32; // DECRYPT only. Writes remain untouched; none are issued.
    ensure!(
        unsafe { libc::ioctl(qsee.as_raw_fd(), 0xc004972bu32 as libc::c_int, &mut mode) } == 0,
        "enable FDE read: {}",
        std::io::Error::last_os_error()
    );
    let disk = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECT)
        .open(path)?;
    let mut ptr = std::ptr::null_mut();
    ensure!(
        unsafe { libc::posix_memalign(&mut ptr, 4096, 4096) } == 0,
        "allocate aligned read buffer"
    );
    let len = unsafe { libc::pread(disk.as_raw_fd(), ptr, 4096, 0) };
    let valid = if len == 4096 {
        let bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, 4096) };
        bytes[1080..1082] == [0x53, 0xef]
    } else {
        false
    };
    unsafe {
        libc::memset(ptr, 0, 4096);
        libc::free(ptr);
    }
    println!("read bytes={len}, ext4_superblock={valid}");
    ensure!(valid, "hardware FDE did not produce an ext4 superblock");
    if action.as_deref() == Some("mount-ro") {
        use std::ffi::CString;
        let mountpoint = "/tmp/fde-readonly";
        std::fs::create_dir_all(mountpoint)?;
        let source = CString::new(path)?;
        let target = CString::new(mountpoint)?;
        let fstype = CString::new("ext4")?;
        let options = CString::new("noload")?;
        ensure!(
            unsafe {
                libc::mount(
                    source.as_ptr(),
                    target.as_ptr(),
                    fstype.as_ptr(),
                    libc::MS_RDONLY,
                    options.as_ptr().cast(),
                )
            } == 0,
            "read-only ext4 mount: {}",
            std::io::Error::last_os_error()
        );
        let mounted = std::fs::read_dir(mountpoint).map(|entries| entries.count());
        let mut unmount = unsafe { libc::umount2(target.as_ptr(), 0) };
        if unmount != 0 {
            unmount = unsafe { libc::umount2(target.as_ptr(), libc::MNT_DETACH) };
        }
        if unmount != 0 {
            std::mem::forget(reset);
            anyhow::bail!(
                "could not unmount read-only data; ICE left active: {}",
                std::io::Error::last_os_error()
            );
        }
        let mounted = mounted?;
        std::fs::remove_dir(mountpoint)?;
        println!("read-only noload mount succeeded; root entries={mounted}; unmounted");
    }
    drop(reset);
    println!("ICE flag reset");
    Ok(())
}
#[cfg(not(target_os = "android"))]
fn main() {
    eprintln!("Run on the Android recovery only.");
}
