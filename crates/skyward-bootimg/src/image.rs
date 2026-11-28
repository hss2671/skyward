use abootimg_oxide::{binrw::io::Cursor, Header, HeaderV3};
use anyhow::{anyhow, bail, ensure, Context, Result};
use std::fs;
use std::path::Path;

const PAGE: usize = 4096;
const MAGIC: &[u8; 8] = b"ANDROID!";

/// The header of a boot image in the classic layout, versions 0 to 2: the
/// kernel a page in, the ramdisk after it, at addresses the bootloader
/// loads them to.
#[derive(Clone, Debug)]
pub struct V2Header {
    pub kernel_addr: u32,
    pub ramdisk_addr: u32,
    pub second_addr: u32,
    pub tags_addr: u32,
    /// The unit the header, the kernel and the ramdisk are laid out in,
    /// 2048 or 4096 bytes.
    pub page_size: u32,
    pub header_version: u32,
    pub os_version: u32,
}

/// The header of a boot image, in either layout Android has used.
#[derive(Clone)]
pub enum Head {
    V2(V2Header),
    V3(HeaderV3),
}

impl std::fmt::Debug for Head {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Head(v{}, {})", self.version(), self.os_version())
    }
}

impl Head {
    pub fn version(&self) -> u32 {
        match self {
            Head::V2(h) => h.header_version,
            Head::V3(h) => h.header_version(),
        }
    }

    /// What the header says of the system it was built for, as text for
    /// whoever reads the image.
    pub fn os_version(&self) -> String {
        match self {
            Head::V2(h) => format!("0x{:08x}", h.os_version),
            Head::V3(h) => format!("{:?}", h.osversionpatch),
        }
    }
}

/// A boot image split into its header, kernel and ramdisk.
pub struct BootImage {
    pub header: Head,
    pub kernel: Vec<u8>,
    pub ramdisk: Vec<u8>,
}

fn section(bytes: &[u8], at: usize, len: u32, what: &str) -> Result<Vec<u8>> {
    let end = at + len as usize;
    bytes.get(at..end).map(<[u8]>::to_vec).ok_or_else(|| anyhow!("{what} runs past the end of the image"))
}

fn word(bytes: &[u8], at: usize) -> Result<u32> {
    let w = bytes.get(at..at + 4).ok_or_else(|| anyhow!("the image is too short for its header"))?;
    Ok(u32::from_le_bytes([w[0], w[1], w[2], w[3]]))
}

fn aligned(at: usize, page: usize) -> usize {
    at.div_ceil(page) * page
}

impl BootImage {
    pub fn read(path: &Path) -> Result<Self> {
        let bytes = fs::read(path).with_context(|| format!("read {}", path.display()))?;
        BootImage::parse(&bytes).with_context(|| format!("read {}", path.display()))
    }

    /// The image `bytes` hold, as a partition holds it: the image, then
    /// whatever fills the partition after it.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        ensure!(bytes.len() >= 48 && bytes.starts_with(MAGIC), "not an Android boot image");
        let version = word(bytes, 40)?;
        if version >= 3 {
            let header = match Header::parse(&mut Cursor::new(bytes)).context("header")? {
                Header::V3(h) => h,
                Header::V0(h) => bail!("header version {} predates the ramdisk-only layout", h.header_version()),
            };
            let kernel = section(bytes, HeaderV3::kernel_position(), header.kernel_size, "kernel")?;
            let ramdisk = section(bytes, header.ramdisk_position(), header.ramdisk_size, "ramdisk")?;
            return Ok(BootImage { header: Head::V3(header), kernel, ramdisk });
        }
        let page = word(bytes, 36)? as usize;
        ensure!(page.is_power_of_two() && (2048..=65536).contains(&page), "a page of {page} bytes is no boot image's");
        let kernel_size = word(bytes, 8)?;
        let ramdisk_size = word(bytes, 16)?;
        let kernel = section(bytes, page, kernel_size, "kernel")?;
        let ramdisk = section(bytes, aligned(page + kernel_size as usize, page), ramdisk_size, "ramdisk")?;
        let header = V2Header {
            kernel_addr: word(bytes, 12)?,
            ramdisk_addr: word(bytes, 20)?,
            second_addr: word(bytes, 28)?,
            tags_addr: word(bytes, 32)?,
            page_size: page as u32,
            header_version: version,
            os_version: word(bytes, 44)?,
        };
        Ok(BootImage { header: Head::V2(header), kernel, ramdisk })
    }

    /// The image with sizes taken from its parts, in the layout its header
    /// names. A version 4 header keeps its version but carries no boot
    /// signature; unlocked bootloaders do not ask for one.
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        match &self.header {
            Head::V3(header) => {
                let mut header = header.clone();
                header.kernel_size = u32::try_from(self.kernel.len()).context("kernel size")?;
                header.ramdisk_size = u32::try_from(self.ramdisk.len()).context("ramdisk size")?;
                header.v4_signature_size = header.v4_signature_size.map(|_| 0);
                Header::V3(header).write(&mut out).context("write header")?;
                out.resize(aligned(out.len(), PAGE), 0);
                out.extend_from_slice(&self.kernel);
                out.resize(aligned(out.len(), PAGE), 0);
                out.extend_from_slice(&self.ramdisk);
                out.resize(aligned(out.len(), PAGE), 0);
            }
            Head::V2(h) => {
                let page = h.page_size as usize;
                out.extend_from_slice(MAGIC);
                for w in [
                    u32::try_from(self.kernel.len()).context("kernel size")?,
                    h.kernel_addr,
                    u32::try_from(self.ramdisk.len()).context("ramdisk size")?,
                    h.ramdisk_addr,
                    0,
                    h.second_addr,
                    h.tags_addr,
                    h.page_size,
                    h.header_version,
                    h.os_version,
                ] {
                    out.extend_from_slice(&w.to_le_bytes());
                }
                out.resize(page, 0);
                out.extend_from_slice(&self.kernel);
                out.resize(aligned(out.len(), page), 0);
                out.extend_from_slice(&self.ramdisk);
                out.resize(aligned(out.len(), page), 0);
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A classic layout image: a page's header, four bytes of kernel, a
    /// page's gap, four bytes of ramdisk.
    fn v2_image() -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(MAGIC);
        for w in [4u32, 0x8000, 8, 0x1000000, 0, 0x1000000, 0x100, 4096, 2, 0x1a00011a] {
            out.extend_from_slice(&w.to_le_bytes());
        }
        out.resize(4096, 0);
        out.extend_from_slice(b"KERN");
        out.resize(8192, 0);
        out.extend_from_slice(b"RDST");
        out.resize(12288, 0);
        out
    }

    #[test]
    fn a_classic_layout_image_is_read_and_written_as_it_was() {
        let img = BootImage::parse(&v2_image()).unwrap();
        assert_eq!((img.kernel.as_slice(), img.ramdisk.as_slice()), (&b"KERN"[..], &b"RDST"[..]));
        assert_eq!((img.header.version(), img.header.os_version().as_str()), (2, "0x1a00011a"));
        let again = BootImage::parse(&img.to_bytes().unwrap()).unwrap();
        assert_eq!((again.kernel, again.ramdisk), (b"KERN".to_vec(), b"RDST".to_vec()));
    }
}
