//! Expand an Android sparse image as it is written to a block device.
//!
//! Some recovery ZIPs decompress `super.img.zst` directly onto the super
//! block device. Writing the sparse container itself leaves its header and
//! chunk records in the partition, so expand chunks while the decompressor
//! streams them. Non-sparse data and output to regular files pass unchanged.

use android_sparse_image::{
    CHUNK_HEADER_BYTES_LEN, ChunkHeader, ChunkType, FILE_HEADER_BYTES_LEN, FileHeader, HEADER_MAGIC,
};
use flate2::Crc;
use std::io::{self, Write};

const FILL_BUFFER: usize = 1 << 20;
static ZEROES: [u8; FILL_BUFFER] = [0; FILL_BUFFER];

#[derive(Debug)]
enum Mode {
    Probe,
    Raw,
    Sparse(FileHeader),
}

struct Chunk {
    kind: ChunkType,
    data_left: u64,
    output_size: u64,
    pattern: [u8; 4],
    pattern_len: usize,
}

/// A stream of decompressed bytes going to a partition of `capacity` bytes.
pub(super) struct Output<'a> {
    output: &'a mut dyn Write,
    capacity: u64,
    mode: Mode,
    pending: Vec<u8>,
    chunks_left: u32,
    output_at: u64,
    chunk: Option<Chunk>,
    checksum: Crc,
}

impl<'a> Output<'a> {
    pub(super) fn new(output: &'a mut dyn Write, capacity: u64) -> Self {
        Self {
            output,
            capacity,
            mode: Mode::Probe,
            pending: Vec::with_capacity(FILE_HEADER_BYTES_LEN),
            chunks_left: 0,
            output_at: 0,
            chunk: None,
            checksum: Crc::new(),
        }
    }

    /// Require a sparse stream to end exactly after all chunks it declared.
    pub(super) fn finish(&mut self) -> io::Result<()> {
        if matches!(self.mode, Mode::Probe) {
            if self.pending.len() >= 4
                && u32::from_le_bytes(self.pending[..4].try_into().expect("four bytes"))
                    == HEADER_MAGIC
            {
                return Err(invalid("sparse image ended inside its file header"));
            }
            let pending = std::mem::take(&mut self.pending);
            self.write_raw(&pending)?;
            self.mode = Mode::Raw;
        }
        if let Mode::Sparse(header) = &self.mode {
            if self.chunks_left != 0 || self.chunk.is_some() || !self.pending.is_empty() {
                return Err(invalid("sparse image ended before all chunks were read"));
            }
            if self.output_at != header.total_size() {
                return Err(invalid(format!(
                    "sparse chunks expand to {} bytes, header says {}",
                    self.output_at,
                    header.total_size()
                )));
            }
            if header.checksum != 0 && header.checksum != self.checksum.sum() {
                return Err(invalid("sparse image checksum mismatch"));
            }
        }
        self.output.flush()
    }

    fn write_raw(&mut self, bytes: &[u8]) -> io::Result<()> {
        let end = self
            .output_at
            .checked_add(bytes.len() as u64)
            .ok_or_else(|| invalid("raw output size overflows"))?;
        if end > self.capacity {
            return Err(invalid(format!(
                "raw image exceeds the {} byte partition",
                self.capacity
            )));
        }
        self.output.write_all(bytes)?;
        self.output_at = end;
        Ok(())
    }

    fn process(&mut self) -> io::Result<()> {
        loop {
            if matches!(self.mode, Mode::Probe) {
                if self.pending.len() < 4 {
                    return Ok(());
                }
                let magic = u32::from_le_bytes(self.pending[..4].try_into().expect("four bytes"));
                if magic != HEADER_MAGIC {
                    let pending = std::mem::take(&mut self.pending);
                    self.write_raw(&pending)?;
                    self.mode = Mode::Raw;
                    return Ok(());
                }
                if self.pending.len() < FILE_HEADER_BYTES_LEN {
                    return Ok(());
                }
                let bytes: [u8; FILE_HEADER_BYTES_LEN] = self.pending[..FILE_HEADER_BYTES_LEN]
                    .try_into()
                    .expect("file header length checked");
                let header = FileHeader::from_bytes(&bytes)
                    .map_err(|error| invalid(format!("sparse header: {error}")))?;
                if header.block_size.get() % 4 != 0 {
                    return Err(invalid("sparse image block size is not a multiple of four"));
                }
                let expanded = header.total_size();
                if expanded > self.capacity {
                    return Err(invalid(format!(
                        "sparse image expands to {expanded} bytes, past the {} byte partition",
                        self.capacity
                    )));
                }
                self.pending.drain(..FILE_HEADER_BYTES_LEN);
                self.chunks_left = header.chunks;
                self.mode = Mode::Sparse(header);
                continue;
            }

            if matches!(self.mode, Mode::Raw) {
                if !self.pending.is_empty() {
                    let pending = std::mem::take(&mut self.pending);
                    self.write_raw(&pending)?;
                }
                return Ok(());
            }

            let (image_size, block_size) = match &self.mode {
                Mode::Sparse(header) => (header.total_size(), u64::from(header.block_size.get())),
                _ => unreachable!(),
            };
            if self.chunk.is_none() {
                if self.chunks_left == 0 {
                    if self.pending.is_empty() {
                        return Ok(());
                    }
                    return Err(invalid("sparse image has bytes after its last chunk"));
                }
                if self.pending.len() < CHUNK_HEADER_BYTES_LEN {
                    return Ok(());
                }
                let bytes: [u8; CHUNK_HEADER_BYTES_LEN] = self.pending[..CHUNK_HEADER_BYTES_LEN]
                    .try_into()
                    .expect("chunk header length checked");
                let chunk = ChunkHeader::from_bytes(&bytes)
                    .map_err(|error| invalid(format!("sparse chunk header: {error}")))?;
                self.pending.drain(..CHUNK_HEADER_BYTES_LEN);
                let data = u64::from(chunk.total_size)
                    .checked_sub(CHUNK_HEADER_BYTES_LEN as u64)
                    .ok_or_else(|| invalid("sparse chunk is shorter than its header"))?;
                let output_size = u64::from(chunk.chunk_size) * block_size;
                let end = self
                    .output_at
                    .checked_add(output_size)
                    .ok_or_else(|| invalid("sparse chunks overflow the image size"))?;
                if end > image_size || end > self.capacity {
                    return Err(invalid(format!(
                        "sparse chunk ends at {end}, past the image or partition"
                    )));
                }
                match chunk.chunk_type {
                    ChunkType::Raw if data != output_size => {
                        return Err(invalid(format!(
                            "raw sparse chunk carries {data} bytes for {output_size}"
                        )));
                    }
                    ChunkType::Fill if data != 4 => {
                        return Err(invalid(format!(
                            "fill sparse chunk carries {data} bytes instead of four"
                        )));
                    }
                    ChunkType::DontCare if data != 0 => {
                        return Err(invalid(format!(
                            "don't-care sparse chunk carries {data} bytes"
                        )));
                    }
                    ChunkType::Crc32 if data != 4 || output_size != 0 => {
                        return Err(invalid(
                            "CRC sparse chunk must carry four bytes and no output blocks",
                        ));
                    }
                    _ => {}
                }
                self.chunks_left -= 1;
                self.chunk = Some(Chunk {
                    kind: chunk.chunk_type,
                    data_left: data,
                    output_size,
                    pattern: [0; 4],
                    pattern_len: 0,
                });
            }

            let chunk = self.chunk.as_mut().expect("a chunk was just read");
            match chunk.kind {
                ChunkType::Raw => {
                    if self.pending.is_empty() && chunk.data_left != 0 {
                        return Ok(());
                    }
                    let count = self.pending.len().min(chunk.data_left as usize);
                    self.output.write_all(&self.pending[..count])?;
                    self.checksum.update(&self.pending[..count]);
                    self.pending.drain(..count);
                    chunk.data_left -= count as u64;
                    if chunk.data_left == 0 {
                        self.output_at += chunk.output_size;
                        self.chunk = None;
                    }
                }
                ChunkType::Fill | ChunkType::Crc32 => {
                    // Both payloads contain exactly four bytes, which may
                    // span multiple writes from the decompressor.
                    let count = (chunk.pattern.len() - chunk.pattern_len).min(self.pending.len());
                    chunk.pattern[chunk.pattern_len..chunk.pattern_len + count]
                        .copy_from_slice(&self.pending[..count]);
                    chunk.pattern_len += count;
                    self.pending.drain(..count);
                    if chunk.pattern_len < chunk.pattern.len() {
                        return Ok(());
                    }
                    if chunk.kind == ChunkType::Crc32 {
                        if u32::from_le_bytes(chunk.pattern) != self.checksum.sum() {
                            return Err(invalid("sparse chunk checksum mismatch"));
                        }
                    } else {
                        let count = chunk.output_size.min(FILL_BUFFER as u64) as usize;
                        let mut fill = vec![0; count];
                        for four in fill.as_chunks_mut::<4>().0 {
                            four.copy_from_slice(&chunk.pattern);
                        }
                        write_repeated(self.output, &mut self.checksum, &fill, chunk.output_size)?;
                        self.output_at += chunk.output_size;
                    }
                    self.chunk = None;
                }
                ChunkType::DontCare => {
                    // Zero-fill omitted blocks on sequential output, as
                    // the sparse checksum treats them as zero bytes.
                    write_repeated(self.output, &mut self.checksum, &ZEROES, chunk.output_size)?;
                    self.output_at += chunk.output_size;
                    self.chunk = None;
                }
            }
        }
    }
}

impl Write for Output<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        self.pending.extend_from_slice(bytes);
        self.process()?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.output.flush()
    }
}

fn write_repeated(
    output: &mut dyn Write,
    checksum: &mut Crc,
    buffer: &[u8],
    mut remaining: u64,
) -> io::Result<()> {
    while remaining > 0 {
        let count = remaining.min(buffer.len() as u64) as usize;
        let bytes = &buffer[..count];
        output.write_all(bytes)?;
        checksum.update(bytes);
        remaining -= count as u64;
    }
    Ok(())
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use android_sparse_image::{ChunkHeader, DEFAULT_BLOCKSIZE, FileHeader};
    use std::io::Cursor;

    fn sparse() -> Vec<u8> {
        let header = FileHeader {
            block_size: DEFAULT_BLOCKSIZE,
            blocks: 5,
            chunks: 4,
            checksum: 0,
        };
        let mut image = header.to_bytes().to_vec();
        let raw_header = ChunkHeader::new_raw(1, DEFAULT_BLOCKSIZE)
            .unwrap()
            .to_bytes();
        image.extend_from_slice(&raw_header);
        image.extend_from_slice(&[0x11; 4096]);
        image.extend_from_slice(&ChunkHeader::new_dontcare(1).to_bytes());
        image.extend_from_slice(&ChunkHeader::new_fill(3).to_bytes());
        image.extend_from_slice(&[1, 2, 3, 4]);
        let crc = ChunkHeader {
            chunk_type: ChunkType::Crc32,
            chunk_size: 0,
            total_size: (CHUNK_HEADER_BYTES_LEN + 4) as u32,
        };
        image.extend_from_slice(&crc.to_bytes());
        // CRC32 of 4 KiB of 0x11, 4 KiB of zeros, and 12 KiB of the fill pattern.
        image.extend_from_slice(&0x9a42_948du32.to_le_bytes());
        image
    }

    fn expand(image: &[u8], capacity: u64) -> io::Result<Vec<u8>> {
        let mut output = vec![0xaa; capacity as usize];
        let mut cursor = Cursor::new(&mut output);
        let mut writer = Output::new(&mut cursor, capacity);
        writer.write_all(image)?;
        writer.finish()?;
        Ok(output)
    }

    #[test]
    fn sparse_chunks_expand_to_partition_bytes_including_fill_and_dontcare() {
        let output = expand(&sparse(), 5 * 4096).unwrap();
        assert!(output[..4096].iter().all(|byte| *byte == 0x11));
        assert!(
            output[4096..8192].iter().all(|byte| *byte == 0),
            "don't-care blocks are zeroed on sequential output"
        );
        assert!(output[8192..].chunks(4).all(|four| four == [1, 2, 3, 4]));
    }

    #[test]
    fn sparse_checksum_is_checked_even_when_its_payload_crosses_writes() {
        let mut image = sparse();
        let checksum_offset = image.len() - 4;
        let capacity = 5 * 4096;
        let mut output = Vec::new();
        let mut writer = Output::new(&mut output, capacity);
        writer.write_all(&image[..checksum_offset + 1]).unwrap();
        writer.write_all(&image[checksum_offset + 1..]).unwrap();
        writer.finish().unwrap();
        assert_eq!(output.len() as u64, capacity);

        image[checksum_offset] ^= 1;
        let err = expand(&image, capacity).unwrap_err();
        assert!(err.to_string().contains("chunk checksum mismatch"));
    }

    #[test]
    fn the_optional_image_checksum_is_checked_at_the_end() {
        let mut image = sparse();
        let checksum = image[image.len() - 4..].to_vec();
        image[24..28].copy_from_slice(&checksum);
        assert!(expand(&image, 5 * 4096).is_ok());
        image[24] ^= 1;
        let err = expand(&image, 5 * 4096).unwrap_err();
        assert!(err.to_string().contains("image checksum mismatch"));
    }

    #[test]
    fn a_sparse_image_larger_than_the_target_is_refused_before_writing() {
        let image = sparse();
        let mut output = vec![0xaa; 4 * 4096];
        let mut cursor = Cursor::new(&mut output);
        let mut writer = Output::new(&mut cursor, 4 * 4096);
        assert!(writer.write_all(&image).is_err());
        assert!(output.iter().all(|byte| *byte == 0xaa));
    }

    #[test]
    fn raw_output_cannot_exceed_the_target_capacity() {
        let mut output = vec![0xaa; 4];
        let mut cursor = Cursor::new(&mut output);
        let mut writer = Output::new(&mut cursor, 4);
        assert!(writer.write_all(b"12345").is_err());
        assert_eq!(
            &output, &[0xaa; 4],
            "the over-capacity write is rejected before touching the target"
        );
    }

    #[test]
    fn raw_output_passes_unchanged_and_truncated_sparse_output_fails() {
        let raw = b"raw compressed partition image";
        assert_eq!(expand(raw, 100).unwrap()[..raw.len()], raw[..]);
        let image = sparse();
        assert!(expand(&image[..image.len() - 1], 5 * 4096).is_err());
    }
}
