// SPDX-License-Identifier: MIT OR Apache-2.0
// From CrabMesh.

//! Just enough of ZIP to read the files that 3MF is made of.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Error as IoError, Read};

use flate2::{Crc, bufread::DeflateDecoder};

use crate::{Result, error};

pub(crate) struct Archive<'a> {
    bytes: &'a [u8],

    /// By name in lower case, since 3MF doesn't tell names apart by case.
    entries: HashMap<String, Entry>,
}

#[derive(Clone, Copy)]
struct Entry {
    method: u16,
    encrypted: bool,
    crc: u32,
    packed: u64,
    offset: u64,
}

impl<'a> Archive<'a> {
    pub fn new(bytes: &'a [u8]) -> Result<Self> {
        Self::open(bytes).map_or_else(|| error("not a 3MF file, or it is incomplete"), Ok)
    }

    fn open(bytes: &'a [u8]) -> Option<Self> {
        // The directory is at the end, before a comment of at most 64 kB.
        const END: usize = 22;

        let last = bytes.len().checked_sub(END)?;
        let end = (last.saturating_sub(0xFFFF)..=last).rev().find(|&at| bytes[at..].starts_with(b"PK\x05\x06"))?;
        let (mut count, mut at) = (number(bytes, end + 10, 2)?, number(bytes, end + 16, 4)?);

        if count == 0xFFFF || at == 0xFFFF_FFFF {
            // ZIP64, which some writers use for small files too: a locator leads to a larger record.
            let locator = end.checked_sub(20).filter(|&l| bytes[l..].starts_with(b"PK\x06\x07"))?;
            let end = usize::try_from(number(bytes, locator + 8, 8)?).ok()?;
            bytes.get(end..)?.strip_prefix(b"PK\x06\x06")?;
            (count, at) = (number(bytes, end.checked_add(32)?, 8)?, number(bytes, end.checked_add(48)?, 8)?);
        }

        let mut entries = HashMap::new();
        let mut at = usize::try_from(at).ok()?;

        for _ in 0..count {
            bytes.get(at..)?.strip_prefix(b"PK\x01\x02")?;

            let field = |offset, size| number(bytes, at + offset, size);
            let [name, extra, comment] = [field(28, 2)? as usize, field(30, 2)? as usize, field(32, 2)? as usize];

            let mut entry = Entry {
                encrypted: field(8, 2)? & 1 != 0,
                method: field(10, 2)? as u16,
                crc: field(16, 4)? as u32,
                packed: field(20, 4)?,
                offset: field(42, 4)?,
            };

            let name_at = at + 46;
            let extra_at = name_at + name;
            let mut wide =
                wide_numbers(bytes.get(extra_at..extra_at + extra)?).as_chunks::<8>().0.iter().map(|part| little(part));

            // Only the numbers that didn't fit are there, in this order.
            for (value, wanted) in [(&mut field(24, 4)?, false), (&mut entry.packed, true), (&mut entry.offset, true)] {
                if *value == 0xFFFF_FFFF {
                    let next = wide.next();
                    *value = if wanted { next? } else { 0 };
                }
            }

            entries.insert(key(&String::from_utf8_lossy(&bytes[name_at..extra_at])), entry);
            at = extra_at + extra + comment;
        }

        Some(Self { bytes, entries })
    }

    pub fn contains(&self, name: &str) -> bool {
        self.entries.contains_key(&key(name))
    }

    /// Unpacks while it is read, and checks the sum at the end.
    pub fn read(&self, name: &str) -> Result<impl BufRead + 'a> {
        let Some(entry) = self.entries.get(&key(name)) else {
            return error(format!("the 3MF lacks the file '{name}'"));
        };

        if entry.encrypted {
            return error("the 3MF is encrypted");
        }

        let Some(packed) = self.packed(entry) else {
            return error("not a 3MF file, or it is incomplete");
        };

        let content: Box<dyn Read + 'a> = match entry.method {
            0 => Box::new(packed),
            8 => Box::new(DeflateDecoder::new(packed)),
            other => return error(format!("the 3MF uses compression method {other}, which isn't supported")),
        };

        // A few kilobytes can unpack to gigabytes. Honest models stay below 20 times.
        let limit = (packed.len() as u64).saturating_mul(100) + (1 << 20);

        Ok(BufReader::with_capacity(1 << 16, Checked { content, crc: Crc::new(), expected: entry.crc, left: limit }))
    }

    fn packed(&self, entry: &Entry) -> Option<&'a [u8]> {
        let header = self.bytes.get(usize::try_from(entry.offset).ok()?..)?;
        header.strip_prefix(b"PK\x03\x04")?;

        let start = 30 + number(header, 26, 2)? as usize + number(header, 28, 2)? as usize;

        header.get(start..)?.get(..usize::try_from(entry.packed).ok()?)
    }
}

fn key(name: &str) -> String {
    name.trim_start_matches('/').replace('\\', "/").to_lowercase()
}

fn little(bytes: &[u8]) -> u64 {
    bytes.iter().rev().fold(0, |value, &b| value << 8 | b as u64)
}

fn number(bytes: &[u8], at: usize, size: usize) -> Option<u64> {
    bytes.get(at..at.checked_add(size)?).map(little)
}

/// The ZIP64 field among the extra fields of an entry.
fn wide_numbers(mut extra: &[u8]) -> &[u8] {
    while let (Some(id), Some(size)) = (number(extra, 0, 2), number(extra, 2, 2)) {
        let Some(field) = extra.get(4..4 + size as usize) else { break };

        if id == 1 {
            return field;
        }

        extra = &extra[4 + field.len()..];
    }

    &[]
}

struct Checked<R> {
    content: R,
    crc: Crc,
    expected: u32,
    left: u64,
}

impl<R: Read> Read for Checked<R> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let n = self.content.read(buffer)?;
        self.crc.update(&buffer[..n]);

        if n == 0 && !buffer.is_empty() && self.crc.sum() != self.expected {
            return Err(IoError::other("its content is damaged"));
        }

        self.left = self.left.checked_sub(n as u64).ok_or_else(|| IoError::other("it unpacks to far too much"))?;

        Ok(n)
    }
}
