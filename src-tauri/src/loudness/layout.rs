//! The written file's top-level MP4 layout, checked before it may replace anything (N1).
//!
//! A normalised file is written with its index (`moov`) in room reserved at the front. When
//! that room is too small, FFmpeg has already written the index over the start of the media
//! (`mdat`) before it reports the failure, and some FFmpeg versions still exit with success.
//! Such a file has an intact index, so probing it and measuring its middle find nothing wrong.
//! This check reads the file's own boxes instead:
//!
//! - the top level is exactly `ftyp`, `moov`, any `free`/`wide` padding, then one `mdat` that
//!   ends exactly at the end of the file, every box size consistent (32- or 64-bit sizes; a
//!   box without a size is refused);
//! - every chunk the index points at (each track's `stco`/`co64`) lies inside that `mdat`'s
//!   data.
//!
//! An index that ran over the media cannot pass: the boxes are walked in order, so the media
//! box found after `moov` starts where `moov` ends, past the first chunk the index points at
//! (or the bytes found there are no valid box at all).

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// The largest index read into memory (a 30-minute clip's is a few MB).
const MAX_INDEX_BYTES: u64 = 256 * 1024 * 1024;

/// One top-level box: its type, where it starts, its whole size and its header's size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Box4 {
    kind: [u8; 4],
    pos: u64,
    size: u64,
    header: u64,
}

impl Box4 {
    fn name(&self) -> String {
        String::from_utf8_lossy(&self.kind).into_owned()
    }
}

/// Whether `file` is laid out as a finished MP4 with its index at the front (see the module
/// notes); why not if it is not.
pub fn check(file: &Path) -> Result<(), String> {
    let mut f = std::fs::File::open(file).map_err(|e| format!("it cannot be read ({e})"))?;
    let len = f.metadata().map_err(|e| format!("it cannot be read ({e})"))?.len();
    let boxes = top_level(&mut f, len)?;
    let names: Vec<String> = boxes.iter().map(Box4::name).collect();
    let layout = || format!("its layout is [{}]", names.join(", "));
    let (first, rest) = boxes.split_first().ok_or_else(|| "it is empty".to_string())?;
    let (index, rest) = rest.split_first().ok_or_else(layout)?;
    let (media, padding) = rest.split_last().ok_or_else(layout)?;
    if &first.kind != b"ftyp"
        || &index.kind != b"moov"
        || &media.kind != b"mdat"
        || !padding.iter().all(|b| &b.kind == b"free" || &b.kind == b"wide")
    {
        return Err(layout());
    }
    let payload = index.size - index.header;
    if payload > MAX_INDEX_BYTES {
        return Err(format!("its index is {payload} bytes"));
    }
    let mut moov = vec![0u8; payload as usize];
    f.seek(SeekFrom::Start(index.pos + index.header)).map_err(|e| e.to_string())?;
    f.read_exact(&mut moov).map_err(|e| format!("its index cannot be read ({e})"))?;
    let offsets = chunk_offsets(&moov)?;
    let data_start = media.pos + media.header;
    let data_end = media.pos + media.size;
    if offsets.is_empty() {
        return Err("its index points at no media".into());
    }
    if let Some(bad) = offsets.iter().find(|&&o| o < data_start || o >= data_end) {
        return Err(format!(
            "its index points at byte {bad}, outside the media (bytes {data_start} to {data_end})"
        ));
    }
    Ok(())
}

/// The top-level boxes of a file of `len` bytes, in order; an error unless they fill it exactly.
fn top_level(f: &mut std::fs::File, len: u64) -> Result<Vec<Box4>, String> {
    let mut boxes = Vec::new();
    let mut pos = 0u64;
    while pos < len {
        if len - pos < 8 {
            return Err(format!("{} stray bytes at its end", len - pos));
        }
        f.seek(SeekFrom::Start(pos)).map_err(|e| e.to_string())?;
        let mut head = [0u8; 16];
        let header_len = if len - pos >= 16 { 16 } else { 8 };
        f.read_exact(&mut head[..header_len]).map_err(|e| e.to_string())?;
        let b = parse_header(&head[..header_len], pos, len - pos)?;
        boxes.push(b);
        pos += b.size;
    }
    Ok(boxes)
}

/// The box whose header starts `bytes` (at least 8, 16 for a 64-bit size), at `pos`, with
/// `room` bytes left in its parent.
fn parse_header(bytes: &[u8], pos: u64, room: u64) -> Result<Box4, String> {
    let kind: [u8; 4] = bytes[4..8].try_into().map_err(|_| "a short box header".to_string())?;
    let name = String::from_utf8_lossy(&kind).into_owned();
    let size32 = u32::from_be_bytes(bytes[0..4].try_into().map_err(|_| "a short box header".to_string())?);
    let (size, header) = match size32 {
        0 => return Err(format!("the box {name:?} at byte {pos} has no size")),
        1 => {
            let wide = bytes.get(8..16).ok_or_else(|| format!("the box {name:?} at byte {pos} is cut off"))?;
            (u64::from_be_bytes(wide.try_into().map_err(|_| "a short box header".to_string())?), 16)
        }
        n => (u64::from(n), 8),
    };
    if size < header {
        return Err(format!("the box {name:?} at byte {pos} has the impossible size {size}"));
    }
    if size > room {
        return Err(format!("the box {name:?} at byte {pos} runs {} bytes past its end", size - room));
    }
    Ok(Box4 { kind, pos, size, header })
}

/// A child box: its type and its contents.
type Child<'a> = ([u8; 4], &'a [u8]);

/// The child boxes of a box whose contents are `data`.
fn children(data: &[u8]) -> Result<Vec<Child<'_>>, String> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos < data.len() {
        let rest = &data[pos..];
        if rest.len() < 8 {
            return Err("its index has stray bytes".into());
        }
        let b = parse_header(&rest[..rest.len().min(16)], pos as u64, rest.len() as u64)
            .map_err(|e| format!("its index is damaged: {e}"))?;
        out.push((b.kind, &rest[b.header as usize..b.size as usize]));
        pos += b.size as usize;
    }
    Ok(out)
}

/// Every chunk offset of every track in the index (`moov`'s contents). Each track must have
/// its chunk offset table.
fn chunk_offsets(moov: &[u8]) -> Result<Vec<u64>, String> {
    let mut offsets = Vec::new();
    let mut tracks = 0;
    for (kind, trak) in children(moov)? {
        if &kind != b"trak" {
            continue;
        }
        tracks += 1;
        let stbl = descend(trak, &[b"mdia", b"minf", b"stbl"])
            .ok_or_else(|| format!("track {tracks} of its index has no sample table"))?;
        let mut found = false;
        for (kind, table) in children(stbl)? {
            let wide = match &kind {
                b"stco" => false,
                b"co64" => true,
                _ => continue,
            };
            found = true;
            read_offsets(table, wide, &mut offsets).map_err(|e| format!("track {tracks} of its index: {e}"))?;
        }
        if !found {
            return Err(format!("track {tracks} of its index has no chunk offsets"));
        }
    }
    if tracks == 0 {
        return Err("its index has no tracks".into());
    }
    Ok(offsets)
}

/// The contents of the box reached through `path` (each the first child of that type).
fn descend<'a>(mut data: &'a [u8], path: &[&[u8; 4]]) -> Option<&'a [u8]> {
    for want in path {
        data = children(data).ok()?.into_iter().find(|(kind, _)| kind == *want)?.1;
    }
    Some(data)
}

/// Appends the entries of an `stco` (32-bit) or `co64` (64-bit) table.
fn read_offsets(table: &[u8], wide: bool, out: &mut Vec<u64>) -> Result<(), String> {
    let count = table.get(4..8).ok_or("its chunk offset table is cut off")?;
    let count = u32::from_be_bytes(count.try_into().map_err(|_| "its chunk offset table is cut off")?) as usize;
    let width = if wide { 8 } else { 4 };
    let entries = table.get(8..).ok_or("its chunk offset table is cut off")?;
    if entries.len() != count * width {
        return Err(format!("its chunk offset table holds {} bytes for {count} entries", entries.len()));
    }
    for e in entries.chunks_exact(width) {
        out.push(if wide {
            u64::from_be_bytes(e.try_into().map_err(|_| "a cut-off entry")?)
        } else {
            u64::from(u32::from_be_bytes(e.try_into().map_err(|_| "a cut-off entry")?))
        });
    }
    Ok(())
}

/// Builders of small MP4-like files for the tests.
#[cfg(test)]
pub(crate) mod sample {
    /// A box of `kind` holding `body`, with a 32-bit size.
    pub fn bx(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut b = ((body.len() + 8) as u32).to_be_bytes().to_vec();
        b.extend(kind);
        b.extend(body);
        b
    }

    /// The same with a 64-bit size.
    pub fn bx64(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut b = 1u32.to_be_bytes().to_vec();
        b.extend(kind);
        b.extend(((body.len() + 16) as u64).to_be_bytes());
        b.extend(body);
        b
    }

    /// An `moov` with one track per entry of `tracks`, each with these chunk offsets (`co64`
    /// when `wide`).
    pub fn moov(tracks: &[Vec<u64>], wide: bool) -> Vec<u8> {
        let mut body = bx(b"mvhd", &[0u8; 100]);
        for offsets in tracks {
            let mut table = vec![0u8; 4];
            table.extend((offsets.len() as u32).to_be_bytes());
            for o in offsets {
                if wide {
                    table.extend(o.to_be_bytes());
                } else {
                    table.extend((*o as u32).to_be_bytes());
                }
            }
            let table = bx(if wide { b"co64" } else { b"stco" }, &table);
            let stbl = bx(b"stbl", &[bx(b"stsd", &[0u8; 16]), table].concat());
            let minf = bx(b"minf", &stbl);
            let mdia = bx(b"mdia", &[bx(b"mdhd", &[0u8; 24]), minf].concat());
            body.extend(bx(b"trak", &[bx(b"tkhd", &[0u8; 84]), mdia].concat()));
        }
        bx(b"moov", &body)
    }

    /// [`moov`] (32-bit offsets) grown to exactly `total` bytes by a `udta` box.
    pub fn grown_moov(tracks: &[Vec<u64>], total: usize) -> Vec<u8> {
        let base = moov(tracks, false);
        let extra = total - base.len();
        assert!(extra >= 8, "room for the udta box");
        let body = [&base[8..], &bx(b"udta", &vec![0x5Au8; extra - 8])[..]].concat();
        bx(b"moov", &body)
    }

    /// A finished file as FFmpeg writes it with its index in reserved room: `ftyp`, `moov`,
    /// `padding` bytes of `free`, an 8-byte `free`, then `mdat` with `media` bytes; two tracks
    /// whose chunks are at the start and in the middle of the media.
    pub fn file(padding: usize, media: usize) -> Vec<u8> {
        let ftyp = bx(b"ftyp", b"isom\0\0\x02\0isomiso2avc1mp41");
        // The index's size does not depend on its offsets.
        let index_len = moov(&[vec![0], vec![0]], false).len();
        let pad = if padding > 0 { bx(b"free", &vec![0u8; padding - 8]) } else { Vec::new() };
        let data = (ftyp.len() + index_len + pad.len() + 8 + 8) as u64;
        let index = moov(&[vec![data], vec![data + media as u64 / 2]], false);
        [ftyp, index, pad, bx(b"free", &[]), bx(b"mdat", &vec![7u8; media])].concat()
    }
}

#[cfg(test)]
mod tests {
    use super::sample::*;
    use super::*;

    fn checked(bytes: &[u8]) -> Result<(), String> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.mp4");
        std::fs::write(&path, bytes).unwrap();
        check(&path)
    }

    #[test]
    fn a_finished_file_with_its_index_in_front_passes() {
        assert_eq!(checked(&file(2000, 5000)), Ok(()));
        assert_eq!(checked(&file(0, 5000)), Ok(()), "+faststart: no padding but the 8-byte free");
        // A 64-bit media box and 64-bit chunk offsets.
        let ftyp = bx(b"ftyp", b"isom\0\0\x02\0");
        let index_len = moov(&[vec![0]], true).len();
        let data = (ftyp.len() + index_len + 16) as u64;
        let bytes = [ftyp, moov(&[vec![data]], true), bx64(b"mdat", &[1u8; 300])].concat();
        assert_eq!(checked(&bytes), Ok(()));
    }

    #[test]
    fn an_index_that_ran_over_the_start_of_the_media_is_refused() {
        // As FFmpeg leaves it when the reserved room was too small: the index was written
        // from the room's start and ran past it, over the media box's header and its first
        // bytes. The index itself is intact.
        let good = file(200, 5000);
        let ftyp_len = 32;
        let index_len = u32::from_be_bytes(good[ftyp_len..ftyp_len + 4].try_into().unwrap()) as usize;
        let data = u32::from_be_bytes(good[good.len() - 5000 - 8..][..4].try_into().unwrap());
        assert_eq!(data, 5008, "the media box");
        let first_chunk = (good.len() - 5000) as u64;
        // The rewrite's index is bigger than the room (200 bytes of padding and the 8-byte
        // free) by `over` bytes: it covers the media box's header and `over - 8` media bytes.
        for over in [1usize, 4, 8, 9, 16, 300] {
            let grown = grown_moov(&[vec![first_chunk], vec![first_chunk + 2500]], index_len + 208 + over);
            let mut bytes = good.clone();
            bytes[ftyp_len..ftyp_len + grown.len()].copy_from_slice(&grown);
            let e = checked(&bytes).unwrap_err();
            assert!(e.contains("past its end") || e.contains("layout") || e.contains("outside"), "{over}: {e}");
        }
        // It fit, but left less than a box header after it (FFmpeg fails such a write too):
        // the gap is no box.
        for left in [1usize, 4, 7] {
            let grown = grown_moov(&[vec![first_chunk], vec![first_chunk + 2500]], index_len + 208 - left);
            let mut bytes = good.clone();
            bytes[ftyp_len..ftyp_len + grown.len()].copy_from_slice(&grown);
            // The room was never written before the index (FFmpeg skips it): zeros.
            bytes[ftyp_len + grown.len()..ftyp_len + index_len + 208].fill(0);
            assert!(checked(&bytes).is_err(), "{left}");
        }
    }

    #[test]
    fn an_index_pointing_before_or_past_the_media_is_refused() {
        let ftyp = bx(b"ftyp", b"isom\0\0\x02\0");
        let index_len = moov(&[vec![0]], false).len();
        let data = (ftyp.len() + index_len + 8) as u64;
        for offset in [data - 1, data + 100] {
            let bytes = [ftyp.clone(), moov(&[vec![offset]], false), bx(b"mdat", &[1u8; 100])].concat();
            assert!(checked(&bytes).unwrap_err().contains("outside the media"), "{offset}");
        }
        let empty = [ftyp.clone(), moov(&[vec![]], false), bx(b"mdat", &[1u8; 100])].concat();
        assert!(checked(&empty).unwrap_err().contains("no media"));
    }

    #[test]
    fn any_other_layout_is_refused() {
        let ftyp = bx(b"ftyp", b"isom\0\0\x02\0");
        let index = moov(&[vec![0]], false);
        let media = bx(b"mdat", &[1u8; 100]);
        // Index at the end (written without reserved room or +faststart).
        assert!(checked(&[ftyp.clone(), media.clone(), index.clone()].concat()).unwrap_err().contains("layout"));
        // No media; an unknown box; two media boxes.
        assert!(checked(&[ftyp.clone(), index.clone()].concat()).is_err());
        assert!(checked(&[ftyp.clone(), index.clone(), bx(b"uuid", &[0; 8]), media.clone()].concat()).unwrap_err().contains("layout"));
        assert!(checked(&[ftyp.clone(), index.clone(), media.clone(), media.clone()].concat()).unwrap_err().contains("layout"));
        // Cut off, or bytes after the media.
        let whole = file(0, 500);
        assert!(checked(&whole[..whole.len() - 1]).unwrap_err().contains("past its end"));
        assert!(checked(&[whole.clone(), vec![0; 3]].concat()).unwrap_err().contains("stray"));
        assert!(checked(&[whole.clone(), vec![0; 12]].concat()).is_err());
        // Empty, not an MP4 at all, a missing file.
        assert!(checked(b"").is_err());
        assert!(checked(b"normalised").is_err());
        assert!(check(Path::new(r"C:\no\such\file.mp4")).is_err());
        // A damaged index: a track without its chunk offsets.
        let no_table = bx(b"moov", &bx(b"trak", &bx(b"mdia", &bx(b"minf", &bx(b"stbl", &bx(b"stsd", &[0; 8]))))));
        assert!(checked(&[ftyp.clone(), no_table, media.clone()].concat()).unwrap_err().contains("no chunk offsets"));
    }
}
