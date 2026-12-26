//! Reading zip archives (GDTF files and the OFL bundle): the central
//! directory, stored and deflated entries. No ZIP64, encryption or other
//! compression, which neither uses.

use miniz_oxide::inflate::decompress_to_vec_with_limit;

/// The largest entry inflated, against archives that claim to be small
/// and are not.
const MAX_ENTRY: usize = 64 * 1024 * 1024;

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// The most inflated from one archive, across all its entries: an archive
/// may list 65,535 of them. The Open Fixture Library, the largest archive
/// read whole, is a few tens of megabytes.
const MAX_TOTAL: usize = 256 * 1024 * 1024;

/// A file an archive lists, not yet inflated.
struct Entry<'a> {
    name: String,
    method: u16,
    /// The size the archive says it inflates to.
    size: usize,
    data: &'a [u8],
}

fn bad() -> String {
    "not a zip archive, or a damaged one".to_string()
}

/// The files `zip` lists (folders left out), in its order. Nothing is
/// inflated.
fn entries(zip: &[u8]) -> Result<Vec<Entry<'_>>, String> {
    // The end of central directory record: 22 bytes and a comment of up to
    // 64 KiB, at the very end.
    let min = zip.len().saturating_sub(22 + 65_535);
    let eocd = (min..=zip.len().saturating_sub(22)).rev().find(|&i| zip[i..].starts_with(b"PK\x05\x06")).ok_or_else(bad)?;
    let count = u16_at(zip, eocd + 10).ok_or_else(bad)? as usize;
    let mut at = u32_at(zip, eocd + 16).ok_or_else(bad)? as usize;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        if u32_at(zip, at) != Some(0x0201_4b50) {
            return Err(bad());
        }
        let method = u16_at(zip, at + 10).ok_or_else(bad)?;
        let packed = u32_at(zip, at + 20).ok_or_else(bad)? as usize;
        let size = u32_at(zip, at + 24).ok_or_else(bad)? as usize;
        let name_len = u16_at(zip, at + 28).ok_or_else(bad)? as usize;
        let extra_len = u16_at(zip, at + 30).ok_or_else(bad)? as usize;
        let comment_len = u16_at(zip, at + 32).ok_or_else(bad)? as usize;
        let local = u32_at(zip, at + 42).ok_or_else(bad)? as usize;
        let name = String::from_utf8_lossy(zip.get(at + 46..at + 46 + name_len).ok_or_else(bad)?).into_owned();
        at += 46 + name_len + extra_len + comment_len;
        if name.ends_with('/') {
            continue;
        }
        if u32_at(zip, local) != Some(0x0403_4b50) {
            return Err(bad());
        }
        let start = local + 30 + u16_at(zip, local + 26).ok_or_else(bad)? as usize + u16_at(zip, local + 28).ok_or_else(bad)? as usize;
        let data = zip.get(start..).and_then(|rest| rest.get(..packed)).ok_or_else(bad)?;
        out.push(Entry { name, method, size, data });
    }
    Ok(out)
}

/// `entry`'s bytes, at most `allowed` of them.
fn inflate(entry: &Entry, allowed: usize) -> Result<Vec<u8>, String> {
    let too_large = || format!("{}: too large to open", entry.name);
    match entry.method {
        0 if entry.data.len() > allowed => Err(too_large()),
        0 => Ok(entry.data.to_vec()),
        // What the archive says is no promise: up to twice that is read,
        // and never more than is allowed.
        8 if entry.size > allowed => Err(too_large()),
        8 => decompress_to_vec_with_limit(entry.data, allowed.min(entry.size.max(1) * 2)).map_err(|_| format!("{}: damaged", entry.name)),
        m => Err(format!("{}: compressed in a way this does not read ({m})", entry.name)),
    }
}

/// Every file in `zip`, by name, in the order the archive lists them.
pub fn read(zip: &[u8]) -> Result<Vec<(String, Vec<u8>)>, String> {
    read_within(zip, MAX_TOTAL)
}

/// [`read`], inflating at most `max_total` bytes in all.
fn read_within(zip: &[u8], max_total: usize) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut left = max_total;
    let mut out = Vec::new();
    for entry in entries(zip)? {
        let bytes = inflate(&entry, left.min(MAX_ENTRY)).map_err(|e| if entry.size > left || entry.data.len() > left { "the archive is too large to open".to_string() } else { e })?;
        left -= bytes.len();
        out.push((entry.name, bytes));
    }
    Ok(out)
}

/// The one file called `name` in `zip` (whatever its case), or none. No
/// other entry is inflated, so what else the archive holds costs nothing
/// and cannot fail the read.
pub fn read_one(zip: &[u8], name: &str) -> Result<Option<Vec<u8>>, String> {
    match entries(zip)?.iter().find(|e| e.name.eq_ignore_ascii_case(name)) {
        Some(entry) => inflate(entry, MAX_ENTRY).map(Some),
        None => Ok(None),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A zip of `files`, deflated, as tests need them.
    pub(crate) fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
        let files: Vec<(&str, &[u8], u16, Option<u32>)> = files.iter().map(|(name, data)| (*name, *data, 8, None)).collect();
        zip_of(&files)
    }

    /// A zip of `files`: each a name, its bytes, the method the archive
    /// names for it (8 deflates the bytes; anything else stores them as
    /// they are) and, for an archive that lies, the size it claims.
    pub(crate) fn zip_of(files: &[(&str, &[u8], u16, Option<u32>)]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for (name, data, method, claimed) in files {
            let packed = if *method == 8 { miniz_oxide::deflate::compress_to_vec(data, 6) } else { data.to_vec() };
            let local = out.len() as u32;
            let header = |sig: u32, central: bool| {
                let mut h = sig.to_le_bytes().to_vec();
                if central {
                    h.extend_from_slice(&20u16.to_le_bytes());
                }
                h.extend_from_slice(&20u16.to_le_bytes());
                h.extend_from_slice(&0u16.to_le_bytes());
                h.extend_from_slice(&method.to_le_bytes());
                h.extend_from_slice(&[0; 8]);
                h.extend_from_slice(&(packed.len() as u32).to_le_bytes());
                h.extend_from_slice(&claimed.unwrap_or(data.len() as u32).to_le_bytes());
                h.extend_from_slice(&(name.len() as u16).to_le_bytes());
                h.extend_from_slice(&0u16.to_le_bytes());
                h
            };
            out.extend(header(0x0403_4b50, false));
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(&packed);
            let mut c = header(0x0201_4b50, true);
            // Comment length, disk, internal and external attributes.
            c.extend_from_slice(&[0; 10]);
            c.extend_from_slice(&local.to_le_bytes());
            c.extend_from_slice(name.as_bytes());
            central.extend(c);
        }
        let at = out.len() as u32;
        out.extend_from_slice(&central);
        out.extend_from_slice(b"PK\x05\x06");
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&(files.len() as u16).to_le_bytes());
        out.extend_from_slice(&(files.len() as u16).to_le_bytes());
        out.extend_from_slice(&(central.len() as u32).to_le_bytes());
        out.extend_from_slice(&at.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    #[test]
    fn files_come_back_as_written() {
        let z = zip(&[("a.txt", b"hello hello hello"), ("dir/b.xml", b"<x/>")]);
        let files = read(&z).unwrap();
        assert_eq!(files, vec![("a.txt".to_string(), b"hello hello hello".to_vec()), ("dir/b.xml".to_string(), b"<x/>".to_vec())]);
        assert!(read(b"not a zip").is_err());
        assert!(read(&z[..z.len() / 2]).is_err(), "cut short");
    }

    #[test]
    fn an_archive_of_many_entries_is_bounded_as_a_whole() {
        // Forty entries of a megabyte of zeros: a few kilobytes packed.
        let zeros = vec![0u8; 1024 * 1024];
        let names: Vec<String> = (0..40).map(|i| format!("{i}.bin")).collect();
        let files: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), &zeros[..])).collect();
        let z = zip(&files);
        assert!(z.len() < 100 * 1024);
        // Each is well inside the cap on one entry; together they are not
        // inside a cap of ten megabytes on the archive.
        assert_eq!(read_within(&z, 10 * 1024 * 1024), Err("the archive is too large to open".to_string()));
        // With room for all of it, it reads.
        assert_eq!(read_within(&z, 40 * 1024 * 1024).unwrap().len(), 40);
        // Stored entries count too.
        let stored = zip_of(&[("a", &zeros[..], 0, None), ("b", &zeros[..], 0, None)]);
        assert!(read_within(&stored, 1024 * 1024 + 1).is_err());
        assert_eq!(read_within(&stored, 2 * 1024 * 1024).unwrap().len(), 2);
    }

    #[test]
    fn an_entry_that_inflates_to_more_than_it_says_is_refused() {
        let zeros = vec![0u8; 1024 * 1024];
        let z = zip_of(&[("bomb.bin", &zeros[..], 8, Some(100))]);
        assert_eq!(read(&z), Err("bomb.bin: damaged".to_string()));
        assert_eq!(read_one(&z, "bomb.bin"), Err("bomb.bin: damaged".to_string()));
        // One that says it is larger than any entry may be is not started.
        let z = zip_of(&[("huge.bin", &zeros[..], 8, Some(u32::MAX))]);
        assert_eq!(read_one(&z, "huge.bin"), Err("huge.bin: too large to open".to_string()));
    }

    #[test]
    fn one_entry_is_read_without_the_others() {
        let zeros = vec![0u8; 1024 * 1024];
        // Beside the file wanted: one that lies about its size, one packed
        // in a way this does not read, and one that is not deflate at all.
        let z = zip_of(&[("bomb.bin", &zeros[..], 8, Some(100)), ("model.3ds", b"mesh", 99, None), ("Description.XML", b"<GDTF/>", 8, None), ("junk", b"\xff\xff\xff\xff", 8, Some(4))]);
        assert_eq!(read_one(&z, "description.xml"), Ok(Some(b"<GDTF/>".to_vec())));
        assert_eq!(read_one(&z, "absent.xml"), Ok(None));
        // Read whole, the same archive is refused.
        assert!(read(&z).is_err());
        assert!(read_one(b"not a zip", "description.xml").is_err());
    }
}
