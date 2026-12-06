//! WLAN file transfer with skyward-pudding's browser interface.
//! Adapted from mariusarva/skyward-pudding, commit
//! 84ecafe5d1cb12b6eb27c729d0c9c509cfbb74ef, v0.5.13 fileserve.rs (GPL-3.0).
//! Uploads stream into a sibling temporary file and are published only when
//! complete. Every path component is opened relative to the shared root.
//! Only the explicitly enabled shared-storage root is served. Connections
//! are bounded and closed before the recovery withdraws or formats storage.

use anyhow::{Context, Result};
use std::ffi::CString;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddrV4, TcpListener, TcpStream};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_millis(100);
const CLIENTS: usize = 8;
const HEAD_LIMIT: usize = 32 << 10;
const IDLE: Duration = Duration::from_secs(30);
const TEMP_PREFIX: &str = ".skyward-upload-";
static NEXT_UPLOAD: AtomicU64 = AtomicU64::new(0);

pub struct Server {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    address: SocketAddrV4,
    served: Arc<AtomicU64>,
}

impl Server {
    /// Bind only to the address assigned to the connected WLAN.
    pub fn start(root: PathBuf, address: Ipv4Addr, port: u16) -> Result<Self> {
        let root = Arc::new(
            File::open(root.canonicalize().context("find shared storage")?)
                .context("open shared storage")?,
        );
        anyhow::ensure!(root.metadata()?.is_dir(), "shared storage is not a folder");
        let listener =
            TcpListener::bind((address, port)).context("listen for wireless transfer")?;
        listener.set_nonblocking(true)?;
        let std::net::SocketAddr::V4(address) = listener.local_addr()? else {
            unreachable!()
        };
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let served = Arc::new(AtomicU64::new(0));
        let count = served.clone();
        let thread = thread::Builder::new()
            .name("fileserve".into())
            .spawn(move || {
                let mut clients: Vec<(JoinHandle<()>, TcpStream)> = Vec::new();
                while !stopping.load(Ordering::Relaxed) {
                    let mut i = 0;
                    while i < clients.len() {
                        if clients[i].0.is_finished() {
                            let (worker, _) = clients.swap_remove(i);
                            let _ = worker.join();
                        } else {
                            i += 1;
                        }
                    }
                    match listener.accept() {
                        Ok((stream, _)) => {
                            if clients.len() >= CLIENTS {
                                continue;
                            }
                            let Ok(control) = stream.try_clone() else {
                                continue;
                            };
                            let root = root.clone();
                            let stop = stopping.clone();
                            let count = count.clone();
                            if let Ok(worker) = thread::Builder::new()
                                .name("fileserve-client".into())
                                .spawn(move || {
                                    let _ = answer(stream, &root, &stop);
                                    count.fetch_add(1, Ordering::Relaxed);
                                })
                            {
                                clients.push((worker, control));
                            }
                        }
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => thread::sleep(TICK),
                        Err(_) => thread::sleep(TICK),
                    }
                }
                // Interrupt reads and writes, including clients with a stalled download.
                for (_, stream) in &clients {
                    let _ = stream.shutdown(Shutdown::Both);
                }
                for (worker, _) in clients {
                    let _ = worker.join();
                }
            })
            .context("start wireless transfer")?;
        Ok(Self {
            stop,
            thread: Some(thread),
            address,
            served,
        })
    }

    pub fn served(&self) -> u64 {
        self.served.load(Ordering::Relaxed)
    }

    pub fn address(&self) -> SocketAddrV4 {
        self.address
    }
    pub fn url(&self) -> String {
        format!("http://{}/", self.address)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn answer(mut stream: TcpStream, root: &File, stop: &AtomicBool) -> Result<()> {
    stream.set_read_timeout(Some(TICK))?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut head = Vec::new();
    let mut byte = [0; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        if head.len() >= HEAD_LIMIT || Instant::now() >= deadline {
            return response(&mut stream, 400, "text/plain", b"request too long\n", false);
        }
        match stream.read(&mut byte) {
            Ok(0) => return Ok(()),
            Ok(_) => head.push(byte[0]),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::Interrupted
                        | io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                ) => {}
            Err(e) => return Err(e.into()),
        }
    }
    let Ok(head) = std::str::from_utf8(&head) else {
        return response(&mut stream, 400, "text/plain", b"bad request\n", false);
    };
    let words: Vec<_> = head
        .lines()
        .next()
        .unwrap_or("")
        .split_whitespace()
        .collect();
    if words.len() != 3 || !matches!(words[2], "HTTP/1.0" | "HTTP/1.1") {
        return response(&mut stream, 400, "text/plain", b"bad request\n", false);
    }
    let head_only = words[0] == "HEAD";
    if !matches!(words[0], "GET" | "HEAD" | "PUT" | "DELETE") {
        return response(
            &mut stream,
            405,
            "text/plain",
            b"method not allowed\n",
            head_only,
        );
    }
    let Some(relative) = requested(words[1]) else {
        return response(&mut stream, 404, "text/plain", b"not found\n", head_only);
    };
    // A browser on an unrelated site must not write into the phone. No CORS
    // headers are emitted; same-origin requests still work without a token.
    let field = |name: &str| {
        head.lines()
            .skip(1)
            .filter_map(|l| l.split_once(':'))
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.trim())
    };
    // The UI gives a numeric address. Reject other Host names so DNS
    // rebinding cannot turn a public page into a client of this service.
    if field("host").is_some_and(|host| {
        host != stream
            .local_addr()
            .map(|a| a.to_string())
            .unwrap_or_default()
    }) {
        return response(
            &mut stream,
            403,
            "text/plain",
            b"use the address shown on the phone\n",
            head_only,
        );
    }
    if field("sec-fetch-site") == Some("cross-site")
        || field("origin").is_some_and(|o| field("host").is_none_or(|h| o != format!("http://{h}")))
    {
        return response(
            &mut stream,
            403,
            "text/plain",
            b"different origin\n",
            head_only,
        );
    }
    if matches!(words[0], "PUT" | "DELETE") {
        let length = head
            .lines()
            .skip(1)
            .filter_map(|l| l.split_once(':'))
            .filter(|(k, _)| k.eq_ignore_ascii_case("content-length"))
            .collect::<Vec<_>>();
        if field("transfer-encoding").is_some() || length.len() > 1 {
            return response(
                &mut stream,
                400,
                "text/plain",
                b"ambiguous request length\n",
                false,
            );
        }
        if words[0] == "DELETE" {
            return delete(&mut stream, root, &relative);
        }
        let Some(length) = length
            .first()
            .and_then(|(_, v)| v.trim().parse::<u64>().ok())
        else {
            return response(
                &mut stream,
                411,
                "text/plain",
                b"Content-Length required\n",
                false,
            );
        };
        // Browsers send a known Content-Length for File bodies; curl can
        // request a continue before sending a multi-gigabyte ROM as well.
        let overwrite = field("x-skyward-overwrite") == Some("1");
        let expect = field("expect");
        if expect.is_some_and(|v| !v.eq_ignore_ascii_case("100-continue")) {
            return response(
                &mut stream,
                417,
                "text/plain",
                b"unsupported expectation\n",
                false,
            );
        }
        return upload(
            &mut stream,
            root,
            &relative,
            length,
            overwrite,
            expect.is_some(),
            stop,
        );
    }
    let mut file = match open_under(root, &relative) {
        Ok(file) => file,
        Err(_) => {
            return response(&mut stream, 404, "text/plain", b"not found\n", head_only);
        }
    };
    let meta = file.metadata()?;
    if meta.is_dir() {
        let page = listing(&file, &relative)?;
        return response(
            &mut stream,
            200,
            "text/html; charset=utf-8",
            page.as_bytes(),
            head_only,
        );
    }
    if !meta.is_file() {
        return response(&mut stream, 404, "text/plain", b"not found\n", head_only);
    }
    headers_with_name(&mut stream, meta.len(), &relative)?;
    if !head_only {
        let mut remaining = meta.len();
        let mut buf = [0; 64 << 10];
        while remaining > 0 && !stop.load(Ordering::Relaxed) {
            let n = file.read(&mut buf[..remaining.min(64 << 10) as usize])?;
            if n == 0 {
                break;
            }
            stream.write_all(&buf[..n])?;
            remaining -= n as u64;
        }
    }
    Ok(())
}

/// Open a mutation's parent without following symlinks at any level.
fn parent_under(root: &File, relative: &Path) -> io::Result<(File, CString)> {
    let name = relative
        .file_name()
        .ok_or_else(|| io::Error::other("a file is required"))?;
    let parent = open_under(root, relative.parent().unwrap_or(Path::new("")))?;
    if !parent.metadata()?.is_dir() {
        return Err(io::Error::other("the parent is not a folder"));
    }
    Ok((parent, CString::new(name.as_bytes())?))
}

fn target_kind(parent: &File, name: &CString) -> io::Result<Option<libc::mode_t>> {
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    let result = unsafe {
        libc::fstatat(
            parent.as_raw_fd(),
            name.as_ptr(),
            stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if result == 0 {
        Ok(Some(unsafe { stat.assume_init() }.st_mode & libc::S_IFMT))
    } else {
        let error = io::Error::last_os_error();
        if error.kind() == io::ErrorKind::NotFound {
            Ok(None)
        } else {
            Err(error)
        }
    }
}

/// Removing an unfinished upload also covers disconnects and recovery shutdown.
struct Pending {
    parent: File,
    name: CString,
}

impl Drop for Pending {
    fn drop(&mut self) {
        unsafe {
            libc::unlinkat(self.parent.as_raw_fd(), self.name.as_ptr(), 0);
        }
    }
}

fn upload(
    stream: &mut TcpStream,
    root: &File,
    relative: &Path,
    length: u64,
    overwrite: bool,
    expect: bool,
    stop: &AtomicBool,
) -> Result<()> {
    let (parent, name) = match parent_under(root, relative) {
        Ok(parent) => parent,
        Err(_) => return response(stream, 404, "text/plain", b"folder not found\n", false),
    };
    match target_kind(&parent, &name)? {
        Some(libc::S_IFREG) if overwrite => {}
        Some(libc::S_IFREG) => return response(stream, 409, "text/plain", b"file exists\n", false),
        Some(_) => return response(stream, 403, "text/plain", b"not a regular file\n", false),
        None => {}
    }
    let temp = CString::new(format!(
        "{TEMP_PREFIX}{}-{}",
        std::process::id(),
        NEXT_UPLOAD.fetch_add(1, Ordering::Relaxed)
    ))?;
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            temp.as_ptr(),
            libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_CLOEXEC | libc::O_NOFOLLOW,
            0o644,
        )
    };
    if fd < 0 {
        return response(stream, 507, "text/plain", b"cannot create upload\n", false);
    }
    let mut file = unsafe { File::from_raw_fd(fd) };
    let pending = Pending { parent, name: temp };
    if inherit_storage_metadata(&file, &pending.parent).is_err() {
        return response(
            stream,
            507,
            "text/plain",
            b"cannot set storage permissions\n",
            false,
        );
    }
    if expect {
        stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n")?;
    }
    let mut left = length;
    let mut last = Instant::now();
    let mut buf = [0u8; 64 << 10];
    while left > 0 {
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        let capacity = left.min(buf.len() as u64) as usize;
        match stream.read(&mut buf[..capacity]) {
            Ok(0) => return Ok(()),
            Ok(n) => {
                if file.write_all(&buf[..n]).is_err() {
                    return response(
                        stream,
                        507,
                        "text/plain",
                        b"cannot write upload; check free space\n",
                        false,
                    );
                }
                left -= n as u64;
                last = Instant::now();
            }
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::Interrupted
                        | io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                ) =>
            {
                if last.elapsed() >= IDLE {
                    return Ok(());
                }
            }
            Err(e) => return Err(e.into()),
        }
    }
    if stop.load(Ordering::Relaxed) {
        return Ok(());
    }
    if file.sync_all().is_err() {
        return response(stream, 507, "text/plain", b"cannot save upload\n", false);
    }
    if stop.load(Ordering::Relaxed) {
        return Ok(());
    }
    let parent = pending.parent.as_raw_fd();
    let mut result = if overwrite {
        // rename replaces a final symlink itself, never its target.
        unsafe { libc::renameat(parent, pending.name.as_ptr(), parent, name.as_ptr()) }
    } else {
        // No-replace is atomic, including two clients uploading the same name.
        unsafe {
            libc::syscall(
                libc::SYS_renameat2,
                parent,
                pending.name.as_ptr(),
                parent,
                name.as_ptr(),
                1u32,
            ) as i32
        }
    };
    if !overwrite
        && result != 0
        && matches!(
            io::Error::last_os_error().raw_os_error(),
            Some(libc::ENOSYS | libc::EINVAL | libc::EOPNOTSUPP)
        )
    {
        // Older filesystem drivers may lack rename-with-no-replace. Linking
        // the complete file is also atomic and refuses an existing name.
        result = unsafe { libc::linkat(parent, pending.name.as_ptr(), parent, name.as_ptr(), 0) };
    }
    if result != 0 {
        let error = io::Error::last_os_error();
        let (code, why) = if error.kind() == io::ErrorKind::AlreadyExists {
            (409, "file exists\n")
        } else {
            (507, "cannot publish upload\n")
        };
        return response(stream, code, "text/plain", why.as_bytes(), false);
    }
    pending.parent.sync_all()?;
    response(stream, 201, "text/plain", b"written\n", false)
}

fn delete(stream: &mut TcpStream, root: &File, relative: &Path) -> Result<()> {
    let (parent, name) = match parent_under(root, relative) {
        Ok(parent) => parent,
        Err(_) => return response(stream, 404, "text/plain", b"not found\n", false),
    };
    match target_kind(&parent, &name)? {
        Some(libc::S_IFREG) => {}
        None => return response(stream, 404, "text/plain", b"not found\n", false),
        _ => {
            return response(
                stream,
                403,
                "text/plain",
                b"only regular files can be deleted\n",
                false,
            );
        }
    }
    if unsafe { libc::unlinkat(parent.as_raw_fd(), name.as_ptr(), 0) } != 0 {
        return response(stream, 403, "text/plain", b"cannot delete file\n", false);
    }
    response(stream, 200, "text/plain", b"removed\n", false)
}

/// Match shared storage's owner, permissions and label so Android can use
/// uploads after recovery exits. FUSE/sdcardfs assign these themselves.
#[cfg(target_os = "android")]
fn inherit_storage_metadata(file: &File, parent: &File) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let mut stat = std::mem::MaybeUninit::<libc::statfs>::uninit();
    if unsafe { libc::fstatfs(parent.as_raw_fd(), stat.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let kind: u64 = unsafe { stat.assume_init() }.f_type.into();
    if [0x4d44, 0x2011_bab0, 0x6573_5546, 0x5dca_2df5].contains(&kind) {
        return Ok(());
    }
    let meta = parent.metadata()?;
    if unsafe { libc::fchown(file.as_raw_fd(), meta.uid(), meta.gid()) } != 0
        || unsafe { libc::fchmod(file.as_raw_fd(), meta.mode() & 0o666) } != 0
    {
        return Err(io::Error::last_os_error());
    }
    let mut label = [0u8; 256];
    let length = unsafe {
        libc::fgetxattr(
            parent.as_raw_fd(),
            c"security.selinux".as_ptr(),
            label.as_mut_ptr().cast(),
            label.len(),
        )
    };
    if length < 0 {
        let error = io::Error::last_os_error();
        return if matches!(error.raw_os_error(), Some(libc::ENODATA | libc::EOPNOTSUPP)) {
            Ok(())
        } else {
            Err(error)
        };
    }
    if unsafe {
        libc::fsetxattr(
            file.as_raw_fd(),
            c"security.selinux".as_ptr(),
            label.as_ptr().cast(),
            length as usize,
            0,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(target_os = "android"))]
fn inherit_storage_metadata(_file: &File, _parent: &File) -> io::Result<()> {
    Ok(())
}

fn headers_with_name(stream: &mut TcpStream, len: u64, relative: &Path) -> Result<()> {
    let name = encoded(Path::new(relative.file_name().unwrap_or_default()));
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {len}\r\nContent-Disposition: attachment; filename=\"download\"; filename*=UTF-8''{name}\r\nConnection: close\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\n\r\n"
    )?;
    Ok(())
}

fn headers(
    stream: &mut TcpStream,
    code: u16,
    kind: &str,
    len: u64,
    attachment: bool,
) -> Result<()> {
    let why = match code {
        200 => "OK",
        201 => "Created",
        400 => "Bad Request",
        403 => "Forbidden",
        409 => "Conflict",
        411 => "Length Required",
        417 => "Expectation Failed",
        507 => "Insufficient Storage",
        404 => "Not Found",
        405 => "Method Not Allowed",
        _ => "Error",
    };
    write!(
        stream,
        "HTTP/1.1 {code} {why}\r\nContent-Type: {kind}\r\nContent-Length: {len}\r\nConnection: close\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nContent-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'\r\n"
    )?;
    if attachment {
        write!(stream, "Content-Disposition: attachment\r\n")?;
    }
    if code == 405 {
        write!(stream, "Allow: GET, HEAD, PUT, DELETE\r\n")?;
    }
    stream.write_all(b"\r\n")?;
    Ok(())
}

fn response(stream: &mut TcpStream, code: u16, kind: &str, body: &[u8], head: bool) -> Result<()> {
    headers(stream, code, kind, body.len() as u64, false)?;
    if !head {
        stream.write_all(body)?;
    }
    Ok(())
}

/// Reject parent traversal, malformed encodings and absolute-form targets.
fn requested(target: &str) -> Option<PathBuf> {
    if !target.starts_with('/') {
        return None;
    }
    let raw = target.split(['?', '#']).next()?.as_bytes();
    let mut decoded = Vec::new();
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'%' {
            let hi = (*raw.get(i + 1)? as char).to_digit(16)?;
            let lo = (*raw.get(i + 2)? as char).to_digit(16)?;
            decoded.push((hi * 16 + lo) as u8);
            i += 3;
        } else {
            decoded.push(raw[i]);
            i += 1;
        }
    }
    if decoded.contains(&0) || decoded.contains(&b'\\') {
        return None;
    }
    let mut out = PathBuf::new();
    for part in std::str::from_utf8(&decoded).ok()?.split('/') {
        match part {
            "" | "." => {}
            ".." => return None,
            part if part.starts_with(TEMP_PREFIX) => return None,
            part => out.push(part),
        }
    }
    Some(out)
}

/// Walk from an open directory with O_NOFOLLOW at every level. Unlike a
/// canonicalize-then-open check, renaming a symlink cannot escape the root.
fn open_under(root: &File, relative: &Path) -> io::Result<File> {
    let mut file = root.try_clone()?;
    let parts: Vec<_> = relative.components().collect();
    for (i, part) in parts.iter().enumerate() {
        let std::path::Component::Normal(name) = part else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid relative path",
            ));
        };
        let name = CString::new(name.as_bytes())?;
        let flags = libc::O_RDONLY
            | libc::O_CLOEXEC
            | libc::O_NOFOLLOW
            | libc::O_NONBLOCK
            | if i + 1 < parts.len() {
                libc::O_DIRECTORY
            } else {
                0
            };
        let fd = unsafe { libc::openat(file.as_raw_fd(), name.as_ptr(), flags) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        file = unsafe { File::from_raw_fd(fd) };
    }
    Ok(file)
}

fn encoded(path: &Path) -> String {
    let mut out = String::new();
    for b in path.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~/".contains(b) {
            out.push(*b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn listing(dir: &File, relative: &Path) -> Result<String> {
    let shown = relative.to_string_lossy();
    // The address of what is in this folder, made whole from the top.
    let prefix = if shown.is_empty() {
        "/".to_string()
    } else {
        format!("/{}/", url_encode(&shown))
    };
    let mut cards = String::new();
    if !shown.is_empty() {
        let parent = encoded(relative.parent().unwrap_or(Path::new("")));
        cards.push_str(&format!("<a class=card href=\"/{parent}\"><div class=icon>&#8593;</div><div class=name>..</div><div class=meta>上级</div></a>\n"));
    }
    let mut entries: Vec<_> = match fs::read_dir(format!("/proc/self/fd/{}", dir.as_raw_fd())) {
        Ok(entries) => entries.filter_map(|e| e.ok()).collect(),
        Err(_) => Vec::new(),
    };
    entries.sort_by_key(|e| {
        let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
        (!is_dir, e.file_name().to_string_lossy().to_lowercase())
    });
    let mut count = 0usize;
    for entry in entries {
        let kind = entry.file_type()?;
        if !(kind.is_file() || kind.is_dir())
            || entry
                .file_name()
                .as_bytes()
                .starts_with(TEMP_PREFIX.as_bytes())
        {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        count += 1;
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
        let href = format!(
            "{}{}{}",
            prefix,
            url_encode(&name),
            if is_dir { "/" } else { "" }
        );
        let (icon, meta) = if is_dir {
            ("&#128193;".to_string(), "文件夹".to_string())
        } else {
            (icon_for(&name), size_of(size))
        };
        cards.push_str(&format!(
            "<div class=card><a href=\"{href}\"><div class=icon>{icon}</div><div class=name title=\"{esc}\">{esc}</div><div class=meta>{meta}</div></a>{remove}</div>\n",
            esc = html_escape(&name),
            remove = if is_dir { String::new() } else { format!("<button class=ghost data-remove=\"{href}\">删除</button>") },
        ));
    }
    if cards.is_empty() {
        cards.push_str("<div class=empty>这个文件夹是空的</div>\n");
    }

    // The way up the tree, as breadcrumbs.
    let mut crumbs = "<a href=\"/\">根目录</a>".to_string();
    if !shown.is_empty() {
        let mut walked = String::new();
        for part in shown.split('/').filter(|p| !p.is_empty()) {
            if !walked.is_empty() {
                walked.push('/');
            }
            walked.push_str(part);
            let href = format!("/{}", url_encode(&walked));
            crumbs.push_str(&format!(
                " <span>/</span> <a href=\"{href}\">{}</a>",
                html_escape(part)
            ));
        }
    }

    Ok(format!(
        r#"<!doctype html><html lang=zh><head><meta charset=utf-8>
<meta name=viewport content="width=device-width,initial-scale=1">
<title>Skyward 无线传输</title>
<style>
:root{{--bg:#0f1115;--card:#181b22;--card-hover:#1f2430;--line:#262b36;--text:#e6e9ef;--dim:#8b93a3;--accent:#4d8dff}}
*{{box-sizing:border-box}}
body{{margin:0;padding:0;background:var(--bg);color:var(--text);font:15px/1.6 -apple-system,BlinkMacSystemFont,"Segoe UI",system-ui,sans-serif}}
header{{position:sticky;top:0;z-index:10;background:rgba(15,17,21,.92);backdrop-filter:blur(12px);border-bottom:1px solid var(--line)}}
.bar{{max-width:1080px;margin:0 auto;padding:16px 20px;display:flex;align-items:center;gap:16px;flex-wrap:wrap}}
.logo{{display:flex;align-items:center;gap:10px;font-weight:700;font-size:16px;white-space:nowrap}}
.logo span.dot{{width:9px;height:9px;border-radius:50%;background:#3ddc84;box-shadow:0 0 8px #3ddc84}}
.crumbs{{flex:1;min-width:200px;font-size:14px;color:var(--dim);overflow:hidden;text-overflow:ellipsis;white-space:nowrap}}
.crumbs a{{color:var(--dim);text-decoration:none}}
.crumbs a:hover{{color:var(--accent)}}
.crumbs span{{opacity:.4;margin:0 4px}}
.actions{{display:flex;gap:8px}}
button{{padding:9px 18px;border:0;border-radius:9px;background:var(--accent);color:#fff;font-size:14px;font-weight:600;cursor:pointer;transition:.15s}}
button:hover{{filter:brightness(1.12)}}
button.ghost{{background:transparent;border:1px solid var(--line);color:var(--text)}}
button.ghost:hover{{border-color:var(--accent);color:var(--accent)}}
main{{max-width:1080px;margin:0 auto;padding:20px}}
.grid{{display:grid;grid-template-columns:repeat(auto-fill,minmax(158px,1fr));gap:12px}}
.card{{display:flex;flex-direction:column;align-items:center;gap:8px;padding:18px 12px;background:var(--card);border:1px solid transparent;border-radius:14px;text-decoration:none;color:inherit;transition:.15s;overflow:hidden}}
.card>a{{color:inherit;text-decoration:none;width:100%;text-align:center}}
.card button{{font-size:12px;padding:4px 12px}}
.card:hover{{background:var(--card-hover);border-color:var(--line);transform:translateY(-2px)}}
.card .icon{{font-size:32px;line-height:1;filter:saturate(1.1)}}
.card .name{{width:100%;font-size:13px;text-align:center;word-break:break-all;display:-webkit-box;-webkit-line-clamp:2;-webkit-box-orient:vertical;overflow:hidden}}
.card .meta{{font-size:11px;color:var(--dim)}}
.empty{{grid-column:1/-1;padding:60px 0;text-align:center;color:var(--dim)}}
#drop{{margin-top:20px;padding:36px;border:2px dashed var(--line);border-radius:16px;text-align:center;color:var(--dim);transition:.15s;cursor:pointer}}
#drop.over{{border-color:var(--accent);color:var(--accent);background:rgba(77,141,255,.06)}}
#drop strong{{display:block;font-size:15px;color:var(--text);margin-bottom:6px}}
#bar{{margin-top:14px;height:6px;border-radius:3px;background:var(--line);overflow:hidden;display:none}}
#bar>i{{display:block;height:100%;width:0;background:var(--accent);transition:width .2s}}
footer{{max-width:1080px;margin:0 auto;padding:24px 20px 40px;color:var(--dim);font-size:12px;text-align:center}}
</style></head><body>
<header><div class=bar>
<div class=logo><span class=dot></span>Skyward</div>
<div class=crumbs>{crumbs}</div>
<div class=actions>
<button class=ghost onclick="pick()">上传文件</button>
</div>
</div></header>
<main>
<div class=grid>
{cards}
</div>
<div id=drop onclick="pick()">
<strong>拖放文件到这里，或点击选择</strong>
上传到当前文件夹
</div>
<div id=bar><i></i></div>
<p id=status role=status aria-live=polite></p>
</main>
<footer>共 {count} 项 · 由 Skyward 恢复模式提供</footer>
<input id=file type=file multiple hidden>
<script>
const input=document.getElementById('file'),drop=document.getElementById('drop'),bar=document.getElementById('bar'),fill=bar.querySelector('i');
function pick(){{input.click()}}
input.onchange=()=>{{if(input.files.length)up([...input.files]);input.value=''}};
['dragenter','dragover'].forEach(e=>drop.addEventListener(e,ev=>{{ev.preventDefault();drop.classList.add('over')}}));
['dragleave','drop'].forEach(e=>drop.addEventListener(e,ev=>{{ev.preventDefault();drop.classList.remove('over')}}));
drop.addEventListener('drop',ev=>{{if(ev.dataTransfer.files.length)up([...ev.dataTransfer.files])}});
const status=document.getElementById('status');
let busy=false;
document.querySelectorAll('[data-remove]').forEach(b=>b.onclick=async()=>{{
  if(busy||!confirm('确定删除这个文件？'))return;
  try{{const r=await fetch(b.dataset.remove,{{method:'DELETE'}});if(!r.ok)throw new Error('HTTP '+r.status);location.reload()}}
  catch(e){{status.textContent='删除失败：'+e.message}}
}});
async function up(files){{
  if(busy)return;
  busy=true;bar.style.display='block';
  document.querySelectorAll('button').forEach(b=>b.disabled=true);
  try{{
    for(let i=0;i<files.length;i++){{
      const f=files[i],url='{prefix}'+encodeURIComponent(f.name);
      const old=await fetch(url,{{method:'HEAD'}});
      let overwrite=false;
      if(old.ok){{if(!confirm(f.name+' 已存在，是否替换？'))continue;overwrite=true}}
      else if(old.status!==404)throw new Error('HTTP '+old.status);
      status.textContent='正在上传 '+(i+1)+'/'+files.length+'：'+f.name;
      await new Promise((done,no)=>{{
        const x=new XMLHttpRequest();
        x.open('PUT',url);
        if(overwrite)x.setRequestHeader('X-Skyward-Overwrite','1');
        x.upload.onprogress=e=>{{if(e.lengthComputable){{
          const pct=((i+e.loaded/e.total)/files.length*100).toFixed(0);
          fill.style.width=pct+'%';
        }}}};
        x.onload=()=>x.status>=200&&x.status<300?done():no(new Error('HTTP '+x.status+' '+x.responseText));
        x.onerror=()=>no(new Error('网络连接中断'));x.onabort=()=>no(new Error('上传已取消'));
        x.send(f);
      }});
    }}
    fill.style.width='100%';location.reload();
  }}catch(e){{status.textContent='上传失败：'+e.message+'。已完成的文件保留，可重新选择文件重试。'}}
  finally{{busy=false;document.querySelectorAll('button').forEach(b=>b.disabled=false)}}
}}
</script>
</body></html>"#,
        crumbs = crumbs,
        cards = cards,
        count = count,
        prefix = prefix,
    ))
}

/// A picture for a name, by what it ends with.
fn icon_for(name: &str) -> String {
    let ext = name
        .rsplit('.')
        .next()
        .filter(|e| *e != name)
        .unwrap_or("")
        .to_lowercase();
    let face = match ext.as_str() {
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" | "heic" | "svg" => "&#128444;",
        "mp4" | "mkv" | "mov" | "avi" | "webm" | "3gp" => "&#127909;",
        "mp3" | "flac" | "wav" | "m4a" | "ogg" | "aac" => "&#127925;",
        "zip" | "7z" | "tar" | "gz" | "xz" | "zst" | "rar" | "bz2" => "&#128230;",
        "apk" | "apks" => "&#128241;",
        "img" | "bin" | "lz4" => "&#128190;",
        "txt" | "md" | "log" => "&#128196;",
        "pdf" => "&#128209;",
        "json" | "xml" | "csv" => "&#128202;",
        _ => "&#128196;",
    };
    face.to_string()
}

fn size_of(bytes: u64) -> String {
    const K: f64 = 1024.0;
    let b = bytes as f64;
    if b >= K * K * K {
        format!("{:.1} GB", b / (K * K * K))
    } else if b >= K * K {
        format!("{:.1} MB", b / (K * K))
    } else if b >= K {
        format!("{:.0} KB", b / K)
    } else {
        format!("{bytes} B")
    }
}

fn html_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn url_encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char)
            }
            b'/' => out.push('/'),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fetch(server: &Server, request: &str) -> Vec<u8> {
        let mut stream = TcpStream::connect(server.address()).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        let mut response = Vec::new();
        let result = stream.read_to_end(&mut response);
        // A refused PUT can close while its body is still queued. HTTP uses
        // Content-Length to finish the response before the connection closes.
        if let Err(error) = result {
            assert_eq!(error.kind(), io::ErrorKind::ConnectionReset);
            let split = response.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
            let header = std::str::from_utf8(&response[..split]).unwrap();
            let length: usize = header
                .lines()
                .find_map(|l| l.strip_prefix("Content-Length: "))
                .unwrap()
                .parse()
                .unwrap();
            assert_eq!(response.len() - split - 4, length);
        }
        response
    }

    #[test]
    fn browsing_and_download_links_are_percent_encoded() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("测试 #?&.zip"), b"package").unwrap();
        let server = Server::start(dir.path().to_path_buf(), Ipv4Addr::LOCALHOST, 0).unwrap();
        let page = String::from_utf8(fetch(&server, "GET / HTTP/1.1\r\n\r\n")).unwrap();
        assert!(page.contains("href=\"/%E6%B5%8B%E8%AF%95%20%23%3F%26.zip\""));
        assert!(!page.contains("href=\"//"));
        let result = fetch(
            &server,
            "GET /%E6%B5%8B%E8%AF%95%20%23%3F%26.zip HTTP/1.1\r\n\r\n",
        );
        assert!(result.ends_with(b"\r\n\r\npackage"));
        assert!(String::from_utf8_lossy(&result).contains("Content-Disposition: attachment"));
        let head = fetch(
            &server,
            "HEAD /%E6%B5%8B%E8%AF%95%20%23%3F%26.zip HTTP/1.1\r\n\r\n",
        );
        assert!(head.ends_with(b"\r\n\r\n"));
        assert!(String::from_utf8_lossy(&head).contains("Content-Length: 7\r\n"));
        assert!(fetch(&server, "POST /new HTTP/1.1\r\n\r\n").starts_with(b"HTTP/1.1 405"));
        assert!(!dir.path().join("new").exists());
    }

    #[test]
    fn uploads_overwrite_only_when_confirmed_and_delete_only_files() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("子目录")).unwrap();
        let server = Server::start(dir.path().to_path_buf(), Ipv4Addr::LOCALHOST, 0).unwrap();
        let path = "/%E5%AD%90%E7%9B%AE%E5%BD%95/a%2Bb.zip";
        let put = |extra: &str, content: &str| {
            fetch(
                &server,
                &format!(
                    "PUT {path} HTTP/1.1\r\nContent-Length: {}\r\n{extra}\r\n{content}",
                    content.len()
                ),
            )
        };
        assert!(put("", "original").starts_with(b"HTTP/1.1 201"));
        let file = dir.path().join("子目录/a+b.zip");
        assert_eq!(fs::read(&file).unwrap(), b"original");
        assert!(put("", "unconfirmed").starts_with(b"HTTP/1.1 409"));
        assert_eq!(fs::read(&file).unwrap(), b"original");
        assert!(put("X-Skyward-Overwrite: 1\r\n", "replaced").starts_with(b"HTTP/1.1 201"));
        assert!(fetch(&server, &format!("GET {path} HTTP/1.1\r\n\r\n")).ends_with(b"replaced"));
        let listing = String::from_utf8(fetch(
            &server,
            "GET /%E5%AD%90%E7%9B%AE%E5%BD%95/ HTTP/1.1\r\n\r\n",
        ))
        .unwrap();
        assert!(listing.contains("XMLHttpRequest"));
        assert!(listing.contains("href=\"/%E5%AD%90%E7%9B%AE%E5%BD%95/a%2Bb.zip\""));
        assert!(
            fetch(
                &server,
                "DELETE /%E5%AD%90%E7%9B%AE%E5%BD%95 HTTP/1.1\r\n\r\n"
            )
            .starts_with(b"HTTP/1.1 403")
        );
        assert!(
            fetch(&server, &format!("DELETE {path} HTTP/1.1\r\n\r\n")).starts_with(b"HTTP/1.1 200")
        );
        assert!(!file.exists());
        assert!(server.served() >= 6);
    }

    #[test]
    fn incomplete_large_upload_is_not_published_and_stop_removes_temporary_file() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("rom.zip"), b"keep me").unwrap();
        let server = Server::start(dir.path().to_path_buf(), Ipv4Addr::LOCALHOST, 0).unwrap();
        let mut client = TcpStream::connect(server.address()).unwrap();
        client.write_all(b"PUT /rom.zip HTTP/1.1\r\nContent-Length: 17179869184\r\nX-Skyward-Overwrite: 1\r\nExpect: 100-continue\r\n\r\n").unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut interim = [0; 25];
        client.read_exact(&mut interim).unwrap();
        assert_eq!(&interim, b"HTTP/1.1 100 Continue\r\n\r\n");
        client.write_all(&vec![0x6e; 256 << 10]).unwrap();
        assert_eq!(fs::read(dir.path().join("rom.zip")).unwrap(), b"keep me");
        // The 16 GiB declaration must not allocate a 16 GiB request body.
        let start = Instant::now();
        drop(server);
        assert!(start.elapsed() < Duration::from_secs(2));
        assert_eq!(fs::read(dir.path().join("rom.zip")).unwrap(), b"keep me");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn streaming_upload_matches_download_and_partial_disconnect_is_cleaned() {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path().to_path_buf(), Ipv4Addr::LOCALHOST, 0).unwrap();
        let payload: Vec<u8> = (0..(1 << 20)).map(|i| (i % 251) as u8).collect();
        let mut client = TcpStream::connect(server.address()).unwrap();
        write!(
            client,
            "PUT /rom.zip HTTP/1.1\r\nContent-Length: {}\r\n\r\n",
            payload.len()
        )
        .unwrap();
        for part in payload.chunks(8192) {
            client.write_all(part).unwrap();
        }
        let mut result = String::new();
        client.read_to_string(&mut result).unwrap();
        assert!(result.starts_with("HTTP/1.1 201"));
        let download = fetch(&server, "GET /rom.zip HTTP/1.1\r\n\r\n");
        assert!(download.ends_with(&payload));
        let mut partial = TcpStream::connect(server.address()).unwrap();
        partial
            .write_all(b"PUT /unfinished HTTP/1.1\r\nContent-Length: 1000000\r\n\r\npartial")
            .unwrap();
        partial.shutdown(Shutdown::Write).unwrap();
        partial.read_to_end(&mut Vec::new()).unwrap();
        assert!(!dir.path().join("unfinished").exists());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn unsafe_writes_and_html_names_are_rejected_or_escaped() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("secret"), b"private").unwrap();
        symlink(outside.path(), dir.path().join("escape")).unwrap();
        symlink(outside.path().join("secret"), dir.path().join("link")).unwrap();
        fs::write(
            dir.path().join("<img src=x onerror=alert(1)>+&.zip"),
            b"safe",
        )
        .unwrap();
        let server = Server::start(dir.path().to_path_buf(), Ipv4Addr::LOCALHOST, 0).unwrap();
        for path in [
            "/../secret",
            "/escape/secret",
            "/link",
            "/.skyward-upload-fake",
        ] {
            for method in ["PUT", "DELETE"] {
                let result = fetch(
                    &server,
                    &format!(
                        "{method} {path} HTTP/1.1\r\nContent-Length: 0\r\nX-Skyward-Overwrite: 1\r\n\r\n"
                    ),
                );
                assert!(!result.starts_with(b"HTTP/1.1 20"));
            }
        }
        assert_eq!(fs::read(outside.path().join("secret")).unwrap(), b"private");
        for headers in [
            "Origin: http://other.example\r\n",
            "Host: other.example\r\n",
            "Sec-Fetch-Site: cross-site\r\n",
            "Content-Length: 5\r\n",
            "Transfer-Encoding: chunked\r\n",
        ] {
            let result = fetch(
                &server,
                &format!("PUT /x HTTP/1.1\r\nContent-Length: 0\r\n{headers}\r\n"),
            );
            assert!(!result.starts_with(b"HTTP/1.1 20"));
        }
        assert!(fetch(&server, "PUT /x HTTP/1.1\r\n\r\n").starts_with(b"HTTP/1.1 411"));
        let page = String::from_utf8(fetch(&server, "GET / HTTP/1.1\r\n\r\n")).unwrap();
        assert!(!page.contains("<img src=x"));
        assert!(page.contains("&lt;img src=x onerror=alert(1)&gt;+&amp;.zip"));
        assert!(!dir.path().join("x").exists());
        let origin = format!("http://{}", server.address());
        let result = fetch(
            &server,
            &format!(
                "PUT /same-origin HTTP/1.1\r\nHost: {}\r\nOrigin: {origin}\r\nContent-Length: 0\r\n\r\n",
                server.address()
            ),
        );
        assert!(result.starts_with(b"HTTP/1.1 201"));
    }

    #[test]
    fn traversal_and_symlinks_cannot_reach_outside_storage() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("secret"), b"private").unwrap();
        symlink(outside.path(), dir.path().join("escape")).unwrap();
        let server = Server::start(dir.path().to_path_buf(), Ipv4Addr::LOCALHOST, 0).unwrap();
        for path in [
            "/../secret",
            "/%2e%2e/secret",
            "/escape/secret",
            "/bad%00path",
            "/bad%ZZ",
            "/%5csecret",
        ] {
            let result = fetch(&server, &format!("GET {path} HTTP/1.1\r\n\r\n"));
            assert!(result.starts_with(b"HTTP/1.1 404"), "{path}");
            assert!(!result.ends_with(b"private"));
        }
    }

    #[test]
    fn stopping_closes_listener_and_an_incomplete_request() {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(dir.path().to_path_buf(), Ipv4Addr::LOCALHOST, 0).unwrap();
        let address = server.address();
        assert_eq!(server.url(), format!("http://{address}/"));
        let mut client = TcpStream::connect(address).unwrap();
        client.write_all(b"GET / HTTP/1.1\r\n").unwrap();
        // A complete request proves the listener accepted this batch first.
        assert!(fetch(&server, "GET / HTTP/1.1\r\n\r\n").starts_with(b"HTTP/1.1 200"));
        let start = Instant::now();
        drop(server);
        assert!(start.elapsed() < Duration::from_secs(2));
        client
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        let mut byte = [0];
        assert!(matches!(client.read(&mut byte), Ok(0) | Err(_)));
        assert!(TcpStream::connect(address).is_err());
    }
}
