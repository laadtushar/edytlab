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

/// Whether the first audio track is AAC whose own configuration says mono:
/// the `AudioSpecificConfig` in its `mp4a` entry's `esds` has channel
/// configuration 1 and signals no parametric stereo (no audio object type 29,
/// no PS sync extension). ISO/IEC 14496-3, 1.6.2.1 (`AudioSpecificConfig`),
/// 4.4.1 (`GASpecificConfig`) and 1.6.6 (the backward-compatible SBR and PS
/// signalling). The sample entry's own channel count is not used: `afconvert`
/// writes 2 there for a mono HE-AAC file. `false` whenever the boxes or the
/// config cannot be read, or the config is one this does not follow, so the
/// caller keeps what the decoder gave (#1477).
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn aac_declares_mono<R: Read + Seek>(r: &mut R) -> bool {
    audio_specific_config(r).is_some_and(|asc| declares_mono(&asc))
}

/// The `AudioSpecificConfig` bytes of the first audio track's `mp4a` entry.
fn audio_specific_config<R: Read + Seek>(r: &mut R) -> Option<Vec<u8>> {
    let (_, mdia) = first_audio_track(r)?;
    let stsd = child(r, &mdia, b"minf")
        .and_then(|minf| child(r, &minf, b"stbl"))
        .and_then(|stbl| child(r, &stbl, b"stsd"))?;
    // version/flags (4) and entry count (4), then the first entry as a box.
    let entry = children(r, stsd.start + 8, stsd.end).into_iter().next()?;
    if &entry.kind != b"mp4a" {
        return None;
    }
    // AudioSampleEntry: reserved (6), data reference index (2), then the
    // QuickTime sound version (2) and fields to 28 bytes; version 1 adds 16
    // bytes and version 2 adds 36 before the child boxes.
    let version = u16::from_be_bytes(read_at(r, entry.start + 8)?);
    let boxes_at = entry.start
        + match version {
            0 => 28,
            1 => 44,
            2 => 64,
            _ => return None,
        };
    let esds = children(r, boxes_at, entry.end)
        .into_iter()
        .find(|b| &b.kind == b"esds")?;
    let len = usize::try_from(esds.end - esds.start).ok()?;
    if len > 1 << 16 {
        return None;
    }
    let mut body = vec![0u8; len];
    r.seek(SeekFrom::Start(esds.start)).ok()?;
    r.read_exact(&mut body).ok()?;
    // version/flags (4), then the ES_Descriptor.
    decoder_specific_info(body.get(4..)?)
}

/// One descriptor at the start of `d`: its tag, and its payload and what
/// follows it (ISO/IEC 14496-1, 8.3.3, the size in up to four 7-bit bytes).
fn descriptor(d: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (&tag, mut rest) = d.split_first()?;
    let mut size = 0usize;
    for _ in 0..4 {
        let (&b, tail) = rest.split_first()?;
        rest = tail;
        size = size << 7 | usize::from(b & 0x7f);
        if b & 0x80 == 0 {
            break;
        }
    }
    (size <= rest.len()).then(|| (tag, &rest[..size], &rest[size..]))
}

/// The DecoderSpecificInfo (the AudioSpecificConfig) inside an ES_Descriptor.
fn decoder_specific_info(es: &[u8]) -> Option<Vec<u8>> {
    let (tag, es, _) = descriptor(es)?;
    if tag != 0x03 {
        return None;
    }
    // ES_ID (2), flags (1), then what the flags add.
    let flags = *es.get(2)?;
    let mut at = 3;
    if flags & 0x80 != 0 {
        at += 2; // dependsOn_ES_ID
    }
    if flags & 0x40 != 0 {
        at += 1 + usize::from(*es.get(at)?); // URL
    }
    if flags & 0x20 != 0 {
        at += 2; // OCR_ES_Id
    }
    let (tag, dc, _) = descriptor(es.get(at..)?)?;
    if tag != 0x04 {
        return None;
    }
    // objectTypeIndication (1), stream type (1), buffer size (3), max and
    // average bit rate (4 each), then DecoderSpecificInfo. 0x40 is MPEG-4
    // audio; the MPEG-2 AAC types carry no AudioSpecificConfig to follow.
    if *dc.first()? != 0x40 {
        return None;
    }
    let (tag, asc, _) = descriptor(dc.get(13..)?)?;
    (tag == 0x05).then(|| asc.to_vec())
}

/// Reads an AudioSpecificConfig bit by bit, most significant first.
struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
}

impl Bits<'_> {
    fn read(&mut self, n: usize) -> Option<u32> {
        let mut v = 0u32;
        for _ in 0..n {
            let byte = *self.data.get(self.pos / 8)?;
            v = v << 1 | u32::from(byte >> (7 - self.pos % 8) & 1);
            self.pos += 1;
        }
        Some(v)
    }

    fn left(&self) -> usize {
        (self.data.len() * 8).saturating_sub(self.pos)
    }

    fn object_type(&mut self) -> Option<u32> {
        match self.read(5)? {
            31 => Some(32 + self.read(6)?),
            t => Some(t),
        }
    }

    fn frequency(&mut self) -> Option<()> {
        if self.read(4)? == 15 {
            self.read(24)?;
        }
        Some(())
    }
}

/// [`aac_declares_mono`] on the AudioSpecificConfig bytes.
fn declares_mono(asc: &[u8]) -> bool {
    parse_declares_mono(asc).unwrap_or(false)
}

fn parse_declares_mono(asc: &[u8]) -> Option<bool> {
    let mut b = Bits { data: asc, pos: 0 };
    let mut object = b.object_type()?;
    b.frequency()?;
    if b.read(4)? != 1 {
        return Some(false); // channel configuration other than mono
    }
    // Explicit hierarchical signalling: SBR (5) or SBR with PS (29) first,
    // then the core's type. PS makes it stereo, whatever the core says.
    let explicit_sbr = object == 5;
    if object == 29 {
        return Some(false);
    }
    if explicit_sbr {
        b.frequency()?;
        object = b.object_type()?;
    }
    skip_ga_specific_config(&mut b, object)?;
    // Backward-compatible signalling after the core's config.
    Some(explicit_sbr || !signals_ps(&mut b)?)
}

/// Reads past a GASpecificConfig (ISO/IEC 14496-3 4.4.1) for the plain AAC
/// types; `None` for any other core type, including the ER types, whose
/// epConfig and extensions are not followed.
fn skip_ga_specific_config(b: &mut Bits, object: u32) -> Option<()> {
    if !matches!(object, 1 | 2 | 3 | 4 | 6 | 7) {
        return None;
    }
    b.read(1)?; // frameLengthFlag
    if b.read(1)? == 1 {
        b.read(14)?; // coreCoderDelay
    }
    let extension_flag = b.read(1)?;
    if object == 6 {
        b.read(3)?; // layerNr
    }
    if extension_flag == 1 {
        b.read(1)?; // extensionFlag3
    }
    Some(())
}

/// Whether the sync extensions after the core's config (1.6.6) announce SBR
/// and then parametric stereo (`0x2b7`, SBR, `0x548` with the PS flag set).
fn signals_ps(b: &mut Bits) -> Option<bool> {
    if b.left() < 16 || b.read(11)? != 0x2b7 || b.object_type()? != 5 || b.read(1)? != 1 {
        return Some(false);
    }
    b.frequency()?;
    Some(b.left() >= 12 && b.read(11)? == 0x548 && b.read(1)? == 1)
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

    fn fixture(name: &str) -> std::fs::File {
        std::fs::File::open(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures")
                .join(name),
        )
        .unwrap()
    }

    /// The afconvert fixtures: mono HE-AAC v1 says mono; stereo v1 and v2
    /// (mono core plus parametric stereo) do not, though all three entries
    /// carry a channel count of 2. LC stereo does not either.
    #[test]
    fn reads_whether_the_aac_config_declares_mono() {
        assert!(aac_declares_mono(&mut fixture("he_aac_v1_mono_48000.m4a")));
        assert!(!aac_declares_mono(&mut fixture(
            "he_aac_v1_stereo_44100.m4a"
        )));
        assert!(!aac_declares_mono(&mut fixture(
            "he_aac_v2_stereo_44100.m4a"
        )));
        assert!(!aac_declares_mono(&mut fixture(
            "tones_440_880_stereo_48000.m4a"
        )));
        assert!(!aac_declares_mono(&mut Cursor::new(file(b"mp4a"))));
    }

    /// AudioSpecificConfigs written out by hand (ISO/IEC 14496-3 1.6.2.1).
    #[test]
    fn audio_specific_configs() {
        // AAC-LC, 44.1 kHz, mono / stereo.
        assert!(declares_mono(&[0x12, 0x08]));
        assert!(!declares_mono(&[0x12, 0x10]));
        // Explicit hierarchical SBR (5), 22.05 kHz mono core, 44.1 kHz out,
        // then AAC-LC and its GASpecificConfig.
        assert!(declares_mono(&[0x2b, 0x8a, 0x08, 0x00]));
        // Explicit hierarchical PS (29): stereo, whatever the core says.
        assert!(!declares_mono(&[0xeb, 0x8a, 0x08, 0x00]));
        // The v1 mono fixture's config, then the same with the PS flag added
        // as in the v2 fixture's.
        assert!(declares_mono(&[0x13, 0x08, 0x56, 0xe5, 0x98]));
        assert!(!declares_mono(&[0x13, 0x88, 0x56, 0xe5, 0xa5, 0x48, 0x80]));
        // Channel configuration 0 (a program config element) is not followed.
        assert!(!declares_mono(&[0x12, 0x00]));
        // Nothing, and every truncation, is not mono.
        assert!(!declares_mono(&[]));
        let v2 = [0x13, 0x88, 0x56, 0xe5, 0xa5, 0x48, 0x80];
        for cut in 0..v2.len() {
            let _ = declares_mono(&v2[..cut]);
        }
    }

    /// An M4A whose one audio track is an `mp4a` entry of QuickTime sound
    /// `version`, carrying `es` (an ES_Descriptor) in its `esds`.
    fn aac_file(version: u16, es: &[u8]) -> Vec<u8> {
        let mut esds = vec![0u8; 4];
        esds.extend_from_slice(es);
        let mut entry = vec![0u8; 8];
        entry.extend_from_slice(&version.to_be_bytes());
        entry.resize(28 + [0, 16, 36][usize::from(version)], 0);
        entry.extend(boxed(b"esds", &esds));
        let mut stsd = vec![0u8, 0, 0, 0, 0, 0, 0, 1];
        stsd.extend(boxed(b"mp4a", &entry));
        let mut hdlr = vec![0u8; 8];
        hdlr.extend_from_slice(b"soun");
        let minf = boxed(b"minf", &boxed(b"stbl", &boxed(b"stsd", &stsd)));
        let mut mdia = boxed(b"hdlr", &hdlr);
        mdia.extend(minf);
        let mut f = boxed(b"ftyp", b"M4A \0\0\0\0M4A ");
        f.extend(boxed(b"moov", &boxed(b"trak", &boxed(b"mdia", &mdia))));
        f
    }

    /// An ES_Descriptor with `flags`, the fields they add, and a
    /// DecoderConfigDescriptor of object type `oti` holding `asc`.
    fn es_descriptor(flags: u8, oti: u8, asc: &[u8]) -> Vec<u8> {
        let mut dc = vec![oti];
        dc.extend_from_slice(&[0u8; 12]);
        dc.push(0x05);
        dc.push(asc.len() as u8);
        dc.extend_from_slice(asc);
        let mut es = vec![0, 1, flags];
        if flags & 0x80 != 0 {
            es.extend_from_slice(&[0, 2]);
        }
        if flags & 0x40 != 0 {
            es.extend_from_slice(&[2, b'a', b'b']);
        }
        if flags & 0x20 != 0 {
            es.extend_from_slice(&[0, 3]);
        }
        es.push(0x04);
        es.push(dc.len() as u8);
        es.extend(dc);
        let mut out = vec![0x03, es.len() as u8];
        out.extend(es);
        out
    }

    /// Every sound-entry version and ES_Descriptor flag is read past; a
    /// wrong descriptor tag or an MPEG-2 AAC object type is not mono.
    #[test]
    fn reads_the_config_through_the_entry_and_descriptors() {
        let mono = [0x12, 0x08];
        for version in 0..3 {
            let f = aac_file(version, &es_descriptor(0xe0, 0x40, &mono));
            assert!(aac_declares_mono(&mut Cursor::new(f)), "version {version}");
        }
        let es = es_descriptor(0, 0x40, &mono);
        assert!(aac_declares_mono(&mut Cursor::new(aac_file(0, &es))));
        // MPEG-2 AAC LC (0x67) carries no AudioSpecificConfig.
        let es = es_descriptor(0, 0x67, &mono);
        assert!(!aac_declares_mono(&mut Cursor::new(aac_file(0, &es))));
        // Not an ES_Descriptor, then not a DecoderConfigDescriptor.
        let mut es = es_descriptor(0, 0x40, &mono);
        es[0] = 0x04;
        assert!(!aac_declares_mono(&mut Cursor::new(aac_file(0, &es))));
        let mut es = es_descriptor(0, 0x40, &mono);
        es[5] = 0x06;
        assert!(!aac_declares_mono(&mut Cursor::new(aac_file(0, &es))));
        // A sound-entry version this does not know, and an ALAC entry.
        let mut f = aac_file(0, &es_descriptor(0, 0x40, &mono));
        let at = f.windows(4).position(|w| w == b"mp4a").unwrap() + 4 + 8;
        f[at + 1] = 3;
        assert!(!aac_declares_mono(&mut Cursor::new(f)));
        assert!(!aac_declares_mono(&mut Cursor::new(file(b"alac"))));
    }

    /// The rarer parts of an AudioSpecificConfig: an escaped object type, an
    /// explicit frequency, and AAC scalable's core delay, layer and flags.
    #[test]
    fn audio_specific_config_escapes_and_scalable() {
        // AAC scalable (6), mono, with coreCoderDelay, extensionFlag, layerNr.
        assert!(declares_mono(&[0x32, 0x0a, 0x00, 0x04, 0x00]));
        // AAC-LC at an explicit 44,100 Hz (index 15), mono.
        assert!(declares_mono(&[0x17, 0x80, 0x56, 0x22, 0x08]));
        // Escaped object type 32 (layer 1): not a core this follows.
        assert!(!declares_mono(&[0xf8, 0x08, 0x20]));
    }

    #[test]
    fn garbage_and_truncation_are_not_alac() {
        assert!(!is_alac(&mut Cursor::new(vec![0xff; 100])));
        let f = file(b"alac");
        for cut in 0..f.len() {
            let _ = is_alac(&mut Cursor::new(f[..cut].to_vec()));
            let _ = audio_edit_start(&mut Cursor::new(f[..cut].to_vec()));
            let _ = aac_declares_mono(&mut Cursor::new(f[..cut].to_vec()));
        }
        assert!(!is_alac(&mut Cursor::new(Vec::new())));
    }
}
