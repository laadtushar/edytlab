//! Which codec an M4A/MP4 file's audio track holds, read from its boxes.
//!
//! ALAC is decoded in the app (symphonia's `isomp4` + `alac`); AAC is not (it
//! goes to the operating system, `os_aac`). Both live in the same container,
//! so the choice is made here from the first audio track's sample entry
//! (`moov/trak/mdia/minf/stbl/stsd`), before any decoder is picked. Only box
//! headers are read, by seeking; the file is not read through.

use std::io::{Read, Seek, SeekFrom};

/// Boxes looked at per level, so a corrupt file cannot loop for long.
const MAX_BOXES: usize = 4096;

type FourCc = [u8; 4];

/// A box's four-character type and the byte range of its payload.
struct BoxInfo {
    kind: FourCc,
    start: u64,
    end: u64,
}

fn children<R: Read + Seek>(r: &mut R, start: u64, end: u64) -> Vec<BoxInfo> {
    let mut out = Vec::new();
    let mut pos = start;
    while pos + 8 <= end && out.len() < MAX_BOXES {
        let mut h = [0u8; 8];
        if r.seek(SeekFrom::Start(pos)).is_err() || r.read_exact(&mut h).is_err() {
            break;
        }
        let size32 = u32::from_be_bytes([h[0], h[1], h[2], h[3]]) as u64;
        let kind = [h[4], h[5], h[6], h[7]];
        let (header, size) = match size32 {
            0 => (8, end - pos),
            1 => {
                let mut big = [0u8; 8];
                if r.read_exact(&mut big).is_err() {
                    break;
                }
                (16, u64::from_be_bytes(big))
            }
            n => (8, n),
        };
        if size < header || pos.saturating_add(size) > end {
            break;
        }
        out.push(BoxInfo {
            kind,
            start: pos + header,
            end: pos + size,
        });
        pos += size;
    }
    out
}

fn child<R: Read + Seek>(r: &mut R, parent: &BoxInfo, kind: &[u8; 4]) -> Option<BoxInfo> {
    children(r, parent.start, parent.end)
        .into_iter()
        .find(|b| &b.kind == kind)
}

fn read_at<R: Read + Seek, const N: usize>(r: &mut R, at: u64) -> Option<[u8; N]> {
    let mut buf = [0u8; N];
    r.seek(SeekFrom::Start(at)).ok()?;
    r.read_exact(&mut buf).ok()?;
    Some(buf)
}

/// The first audio track's `trak` and `mdia` boxes, or `None` when the boxes
/// cannot be read or there is no audio track.
fn first_audio_track<R: Read + Seek>(r: &mut R) -> Option<(BoxInfo, BoxInfo)> {
    let len = r.seek(SeekFrom::End(0)).ok()?;
    let top = children(r, 0, len);
    let moov = top.iter().find(|b| &b.kind == b"moov")?;
    for trak in children(r, moov.start, moov.end)
        .into_iter()
        .filter(|b| &b.kind == b"trak")
    {
        let Some(mdia) = child(r, &trak, b"mdia") else {
            continue;
        };
        let Some(hdlr) = child(r, &mdia, b"hdlr") else {
            continue;
        };
        // version/flags (4), pre_defined (4), then the handler type.
        if read_at::<_, 4>(r, hdlr.start + 8) == Some(*b"soun") {
            return Some((trak, mdia));
        }
    }
    None
}

/// The sample-entry type (`alac`, `mp4a`, ...) of the first audio track, or
/// `None` when the boxes cannot be read or there is no audio track.
fn first_audio_codec<R: Read + Seek>(r: &mut R) -> Option<FourCc> {
    let (_, mdia) = first_audio_track(r)?;
    child(r, &mdia, b"minf")
        .and_then(|minf| child(r, &minf, b"stbl"))
        .and_then(|stbl| child(r, &stbl, b"stsd"))
        // version/flags (4), entry count (4), entry size (4), entry type.
        .and_then(|stsd| read_at::<_, 4>(r, stsd.start + 12))
}

/// Where the first audio track's edit list starts the audio, in the track's
/// own time units: the media time of the first edit that is not empty, and
/// the track's timescale (`mdhd`). The encoder's priming is the usual start;
/// an edit list made by trimming starts later. `None` when the track has no
/// edit list or its boxes cannot be read.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn audio_edit_start<R: Read + Seek>(r: &mut R) -> Option<(u64, u32)> {
    let (trak, mdia) = first_audio_track(r)?;
    let mdhd = child(r, &mdia, b"mdhd")?;
    // version/flags (4), then creation and modification times (4 or 8 each),
    // then the timescale.
    let version = read_at::<_, 1>(r, mdhd.start)?[0];
    let timescale =
        u32::from_be_bytes(read_at(r, mdhd.start + if version == 1 { 20 } else { 12 })?);
    let elst = child(r, &trak, b"edts").and_then(|edts| child(r, &edts, b"elst"))?;
    let version = read_at::<_, 1>(r, elst.start)?[0];
    let count = u32::from_be_bytes(read_at(r, elst.start + 4)?);
    // Each entry: segment duration and media time (4 bytes each in version
    // 0, 8 in version 1), then the rate (4). A media time of -1 is an empty
    // edit (a delay before the audio), not a start.
    let entry = if version == 1 { 20 } else { 12 };
    (0..u64::from(count.min(16)))
        .map(|i| elst.start + 8 + i * entry)
        .take_while(|&at| at + entry <= elst.end)
        .find_map(|at| {
            let media_time = if version == 1 {
                i64::from_be_bytes(read_at(r, at + 8)?)
            } else {
                i64::from(i32::from_be_bytes(read_at(r, at + 4)?))
            };
            u64::try_from(media_time).ok()
        })
        .filter(|_| timescale > 0)
        .map(|media_time| (media_time, timescale))
}

/// Whether the M4A/MP4 data in `r` has ALAC as its first audio track.
pub(crate) fn is_alac<R: Read + Seek>(r: &mut R) -> bool {
    first_audio_codec(r) == Some(*b"alac")
}

/// Whether the M4A/MP4 data in `r` has AAC (an `mp4a` sample entry) as its
/// first audio track, which only the operating system's decoder opens.
#[cfg_attr(any(target_os = "macos", target_os = "windows"), allow(dead_code))]
pub(crate) fn is_aac<R: Read + Seek>(r: &mut R) -> bool {
    first_audio_codec(r) == Some(*b"mp4a")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn boxed(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut v = ((payload.len() + 8) as u32).to_be_bytes().to_vec();
        v.extend_from_slice(kind);
        v.extend_from_slice(payload);
        v
    }

    fn file(entry: &[u8; 4]) -> Vec<u8> {
        let mut hdlr = vec![0u8; 8];
        hdlr.extend_from_slice(b"soun");
        let mut stsd = vec![0u8, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 16];
        stsd.extend_from_slice(entry);
        let stbl = boxed(b"stbl", &boxed(b"stsd", &stsd));
        let minf = boxed(b"minf", &stbl);
        let mut mdia = boxed(b"hdlr", &hdlr);
        mdia.extend(minf);
        let trak = boxed(b"trak", &boxed(b"mdia", &mdia));
        let mut f = boxed(b"ftyp", b"M4A \0\0\0\0M4A ");
        f.extend(boxed(b"moov", &trak));
        f
    }

    #[test]
    fn reads_the_sample_entry_of_the_audio_track() {
        assert!(is_alac(&mut Cursor::new(file(b"alac"))));
        assert!(!is_alac(&mut Cursor::new(file(b"mp4a"))));
        assert!(is_aac(&mut Cursor::new(file(b"mp4a"))));
        assert!(!is_aac(&mut Cursor::new(file(b"alac"))));
    }

    /// The fixture whose edit list starts 0.25 s in, and the plain one.
    #[test]
    fn reads_where_the_edit_list_starts_the_audio() {
        let fixture = |name: &str| {
            std::fs::File::open(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("tests/fixtures")
                    .join(name),
            )
            .unwrap()
        };
        assert_eq!(
            audio_edit_start(&mut fixture("tones_440_880_stereo_48000.m4a")),
            Some((1_024, 48_000))
        );
        assert_eq!(
            audio_edit_start(&mut fixture("tones_440_880_stereo_48000_long_edit.m4a")),
            Some((13_024, 48_000))
        );
        // A track with no edit list.
        assert_eq!(audio_edit_start(&mut Cursor::new(file(b"mp4a"))), None);
    }

    #[test]
    fn garbage_and_truncation_are_not_alac() {
        assert!(!is_alac(&mut Cursor::new(vec![0xff; 100])));
        let f = file(b"alac");
        for cut in 0..f.len() {
            let _ = is_alac(&mut Cursor::new(f[..cut].to_vec()));
            let _ = audio_edit_start(&mut Cursor::new(f[..cut].to_vec()));
        }
        assert!(!is_alac(&mut Cursor::new(Vec::new())));
    }
}
