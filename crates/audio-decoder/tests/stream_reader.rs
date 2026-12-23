//! `WavStreamReader` reads samples in blocks (#1237). These pin its output
//! to what hound's per-sample iterator, which it replaced, gave for the same
//! file: every PCM layout the reader takes, any batch size, skips, seeks, a
//! file cut short and a layout hound refuses. Valid bits narrower than
//! their container are pinned to the WAV format's rule instead, and to files
//! other programs wrote.

use std::path::{Path, PathBuf};

use audio_decoder::{DecodeError, WavStreamReader};
use hound::{SampleFormat, WavSpec, WavSpecEx, WavWriter};

/// Every layout whose valid bits fill their container, as (format, bits,
/// bytes per sample). Narrower valid bits are below
/// ([`valid_bits_narrower_than_the_container_are_read_from_its_top`]):
/// hound writes those at the bottom of the container and reads them from
/// there, which is not where the WAV format puts them.
const LAYOUTS: &[(SampleFormat, u16, u16)] = &[
    (SampleFormat::Int, 8, 1),
    (SampleFormat::Int, 16, 2),
    (SampleFormat::Int, 24, 3),
    (SampleFormat::Int, 32, 4),
    (SampleFormat::Float, 32, 4),
];

/// A deterministic signal spanning each format's full range, extremes
/// included, with a short odd chunk before `data` so the header is not the
/// minimal one.
fn write(
    dir: &Path,
    format: SampleFormat,
    bits: u16,
    bytes: u16,
    channels: u16,
    frames: usize,
) -> PathBuf {
    let path = dir.join(format!("{format:?}-{bits}-{bytes}-{channels}.wav"));
    let spec = WavSpecEx {
        spec: WavSpec {
            channels,
            sample_rate: 44_100,
            bits_per_sample: bits,
            sample_format: format,
        },
        bytes_per_sample: bytes,
    };
    let mut w = WavWriter::new_with_spec_ex(std::fs::File::create(&path).unwrap(), spec).unwrap();
    let mut x: u32 = 0x1234_5678;
    for i in 0..frames * usize::from(channels) {
        x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let unit = match i % 7 {
            0 => 1.0,
            1 => -1.0,
            _ => (x as f64 / u32::MAX as f64) * 2.0 - 1.0,
        };
        match (format, bits) {
            (SampleFormat::Float, _) => w.write_sample(unit as f32).unwrap(),
            (SampleFormat::Int, 8) => w.write_sample((unit * 127.0) as i8).unwrap(),
            (SampleFormat::Int, 16) => w.write_sample((unit * 32_767.0) as i16).unwrap(),
            (SampleFormat::Int, 24) => w.write_sample((unit * 8_388_607.0) as i32).unwrap(),
            _ => w.write_sample((unit * 2_147_483_647.0) as i32).unwrap(),
        }
    }
    w.finalize().unwrap();
    path
}

/// What the reader returned before #1237: hound's iterator, converted the
/// same way.
fn reference(path: &Path) -> Vec<f32> {
    let mut r = hound::WavReader::open(path).unwrap();
    let spec = r.spec();
    match (spec.sample_format, spec.bits_per_sample) {
        (SampleFormat::Int, 8) => r
            .samples::<i16>()
            .map(|s| (s.unwrap().clamp(-128, 127) as i8) as f32 / 128.0)
            .collect(),
        (SampleFormat::Int, 16) => r
            .samples::<i16>()
            .map(|s| s.unwrap() as f32 / 32_768.0)
            .collect(),
        (SampleFormat::Int, 24) => {
            let denom = (1i32 << 23) as f32;
            r.samples::<i32>()
                .map(|s| s.unwrap() as f32 / denom)
                .collect()
        }
        (SampleFormat::Int, 32) => {
            let denom = (1i64 << 31) as f32;
            r.samples::<i32>()
                .map(|s| s.unwrap() as f32 / denom)
                .collect()
        }
        _ => r.samples::<f32>().map(|s| s.unwrap()).collect(),
    }
}

fn read_all(reader: &mut WavStreamReader, batch_frames: usize) -> Vec<f32> {
    let channels = usize::from(reader.channels());
    let mut buf = vec![0.0f32; batch_frames * channels];
    let mut out = Vec::new();
    loop {
        let n = reader.read_frames(&mut buf).unwrap();
        if n == 0 {
            return out;
        }
        out.extend_from_slice(&buf[..n * channels]);
    }
}

fn bits_of(v: &[f32]) -> Vec<u32> {
    v.iter().map(|x| x.to_bits()).collect()
}

#[test]
fn every_layout_reads_bit_equal_to_hound_at_any_batch_size() {
    let dir = tempfile::tempdir().unwrap();
    for &(format, bits, bytes) in LAYOUTS {
        for channels in [1u16, 2, 3] {
            // More frames than one block, and not a multiple of it.
            let path = write(dir.path(), format, bits, bytes, channels, 70_001);
            let want = reference(&path);
            for batch in [1, 7, 4096, 65_536, 200_000] {
                let mut r = WavStreamReader::open(&path).unwrap();
                let got = read_all(&mut r, batch);
                assert_eq!(
                    bits_of(&got),
                    bits_of(&want),
                    "{format:?} {bits}/{bytes} x{channels}, batch {batch}"
                );
                assert_eq!(r.frames_remaining(), 0);
            }
            if let Some(mut r) = WavStreamReader::open_seekable(&path) {
                assert_eq!(bits_of(&read_all(&mut r, 1000)), bits_of(&want));
            }
        }
    }
}

#[test]
fn a_skip_and_a_seek_land_on_the_same_samples_as_hound() {
    let dir = tempfile::tempdir().unwrap();
    for &(format, bits, bytes) in LAYOUTS {
        let path = write(dir.path(), format, bits, bytes, 2, 100_000);
        let want = reference(&path);

        let mut r = WavStreamReader::open(&path).unwrap();
        r.skip_frames(66_667).unwrap();
        assert_eq!(r.frames_remaining(), 100_000 - 66_667);
        assert_eq!(
            bits_of(&read_all(&mut r, 333)),
            bits_of(&want[66_667 * 2..])
        );

        // A skip past the end stops at it.
        let mut r = WavStreamReader::open(&path).unwrap();
        r.skip_frames(1_000_000).unwrap();
        assert_eq!(r.frames_remaining(), 0);
        assert!(read_all(&mut r, 10).is_empty());

        if let Some(mut r) = WavStreamReader::open_seekable(&path) {
            read_all(&mut r, 999);
            r.seek_frame(12_345).unwrap();
            assert_eq!(r.frames_remaining(), 100_000 - 12_345);
            assert_eq!(
                bits_of(&read_all(&mut r, 4096)),
                bits_of(&want[12_345 * 2..])
            );
            r.seek_frame(100_000).unwrap();
            assert!(read_all(&mut r, 10).is_empty());
        }
    }
}

#[test]
fn a_file_cut_short_is_an_io_error_where_hound_gave_one() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), SampleFormat::Int, 16, 2, 2, 10_000);
    let bytes = std::fs::read(&path).unwrap();
    // Cut mid-frame, well before the length the header claims.
    std::fs::write(&path, &bytes[..bytes.len() - 15_001]).unwrap();

    let mut r = WavStreamReader::open(&path).unwrap();
    let mut buf = vec![0.0f32; 20_000];
    match r.read_frames(&mut buf) {
        // Hound's own error for a short read, kind and text.
        Err(DecodeError::Io(e)) => {
            assert_eq!(e.kind(), std::io::ErrorKind::Other);
            assert_eq!(e.to_string(), "Failed to read enough bytes.");
        }
        other => panic!("expected an I/O error, got {other:?}"),
    }
    // And hound agreed.
    let mut h = hound::WavReader::open(&path).unwrap();
    assert!(h.samples::<i16>().any(|s| s.is_err()));
}

#[test]
fn a_float_file_hound_cannot_read_is_refused_on_the_first_read() {
    // 64-bit float: hound parses the header but cannot read it as f32.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("f64.wav");
    let mut wav = Vec::new();
    let frames: u32 = 4;
    let data_len = frames * 8;
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_len).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&3u16.to_le_bytes()); // IEEE float
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&48_000u32.to_le_bytes());
    wav.extend_from_slice(&(48_000u32 * 8).to_le_bytes());
    wav.extend_from_slice(&8u16.to_le_bytes());
    wav.extend_from_slice(&64u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    wav.resize(wav.len() + data_len as usize, 0);
    std::fs::write(&path, wav).unwrap();

    let Ok(mut r) = WavStreamReader::open(&path) else {
        // Hound refusing the header is fine too: nothing to compare.
        assert!(hound::WavReader::open(&path).is_err());
        return;
    };
    let mut buf = [0.0f32; 4];
    assert!(matches!(r.read_frames(&mut buf), Err(DecodeError::Corrupt)));
    let mut h = hound::WavReader::open(&path).unwrap();
    assert!(matches!(
        h.samples::<f32>().next(),
        Some(Err(hound::Error::TooWide))
    ));
}

/// A `WAVE_FORMAT_EXTENSIBLE` PCM file of `valid` bits in `bytes`-byte
/// containers, written as the format says: "If wValidBitsPerSample is less
/// than wBitsPerSample, then the actual PCM data is \"left-aligned\" within
/// the container ... All non-valid data bits must be set to 0."
/// (Microsoft, "Multiple channel audio data and WAVE files"). Returns the
/// path and the samples as `valid`-bit integers.
fn write_left_aligned(
    dir: &Path,
    valid: u16,
    bytes: u16,
    channels: u16,
    frames: usize,
) -> (PathBuf, Vec<i32>) {
    let path = dir.join(format!("valid-{valid}-in-{bytes}-x{channels}.wav"));
    let max = (1i64 << (valid - 1)) - 1;
    let mut x: u32 = 0x8765_4321;
    let values: Vec<i32> = (0..frames * usize::from(channels))
        .map(|i| match i % 7 {
            0 => max as i32,
            1 => -(max as i32) - 1,
            _ => {
                x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                ((i64::from(x) % (2 * max + 1)) - max) as i32
            }
        })
        .collect();
    let shift = u32::from(bytes) * 8 - u32::from(valid);
    let mut data = Vec::with_capacity(values.len() * usize::from(bytes));
    for v in &values {
        let container = (i64::from(*v) << shift) as u32;
        data.extend_from_slice(&container.to_le_bytes()[..usize::from(bytes)]);
    }
    let block_align = channels * bytes;
    let rate = 48_000u32;
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(4 + 8 + 40 + 8 + data.len() as u32).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&40u32.to_le_bytes());
    wav.extend_from_slice(&0xFFFEu16.to_le_bytes());
    wav.extend_from_slice(&channels.to_le_bytes());
    wav.extend_from_slice(&rate.to_le_bytes());
    wav.extend_from_slice(&(rate * u32::from(block_align)).to_le_bytes());
    wav.extend_from_slice(&block_align.to_le_bytes());
    wav.extend_from_slice(&(bytes * 8).to_le_bytes());
    wav.extend_from_slice(&22u16.to_le_bytes());
    wav.extend_from_slice(&valid.to_le_bytes());
    wav.extend_from_slice(&0u32.to_le_bytes());
    // KSDATAFORMAT_SUBTYPE_PCM
    wav.extend_from_slice(&[
        0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b,
        0x71,
    ]);
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(data.len() as u32).to_le_bytes());
    wav.extend_from_slice(&data);
    std::fs::write(&path, wav).unwrap();
    (path, values)
}

/// Valid bits narrower than their container are read from its top, as the
/// whole container: the values the file holds, exactly, the buffered
/// decoder's reading bit for bit, through `open`, `open_seekable`, a skip and
/// a seek. Hound reads 24 in 4 bytes from the bottom three, and refuses the
/// rest outright; neither is the file's audio.
#[test]
fn valid_bits_narrower_than_the_container_are_read_from_its_top() {
    let dir = tempfile::tempdir().unwrap();
    for (valid, bytes) in [(24, 4), (20, 3), (16, 3), (16, 4), (12, 2), (8, 2)] {
        for channels in [1u16, 2] {
            let (path, values) = write_left_aligned(dir.path(), valid, bytes, channels, 70_001);
            let label = format!("{valid} in {bytes} bytes x{channels}");
            let scale = (1i64 << (valid - 1)) as f32;
            let exact: Vec<f32> = values.iter().map(|v| *v as f32 / scale).collect();
            let mut r = WavStreamReader::open(&path).unwrap();
            assert_eq!(bits_of(&read_all(&mut r, 4096)), bits_of(&exact), "{label}");
            let decoded = audio_decoder::decode_file(&path).unwrap();
            assert_eq!(
                bits_of(&decoded.samples),
                bits_of(&exact),
                "{label}: decode"
            );

            let mut r = WavStreamReader::open_seekable(&path)
                .unwrap_or_else(|| panic!("{label}: not seekable"));
            let c = usize::from(channels);
            r.seek_frame(12_345).unwrap();
            assert_eq!(
                bits_of(&read_all(&mut r, 999)),
                bits_of(&exact[12_345 * c..]),
                "{label}: seek"
            );
            let mut r = WavStreamReader::open(&path).unwrap();
            r.skip_frames(66_667).unwrap();
            assert_eq!(
                bits_of(&read_all(&mut r, 333)),
                bits_of(&exact[66_667 * c..]),
                "{label}: skip"
            );

            let mut h = hound::WavReader::open(&path).unwrap();
            let first = h.samples::<i32>().next().unwrap();
            if (valid, bytes) == (24, 4) {
                assert_ne!(first.unwrap(), values[0], "{label}: hound");
            } else {
                assert!(first.is_err(), "{label}: hound read it");
            }
        }
    }
}

/// Files other programs wrote with valid bits narrower than the container
/// read as the same audio in a full-width container: ffmpeg's 24-bit audio in
/// 32-bit containers, and SoX's 16-bit audio in 24-bit ones. How each was
/// made: `tests/fixtures/README.md`.
#[test]
fn other_programs_narrow_files_read_as_their_full_width_copies() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    for (narrow, full) in [
        ("wav_24_in_32_ffmpeg.wav", "wav_24_in_32_ffmpeg_ref.wav"),
        ("wav_16_in_24_sox.wav", "wav_16_in_24_sox_ref.wav"),
    ] {
        let want = read_all(
            &mut WavStreamReader::open(&fixtures.join(full)).unwrap(),
            4096,
        );
        assert!(want.iter().any(|s| s.abs() > 0.4), "{full} is silent");
        let mut r = WavStreamReader::open_seekable(&fixtures.join(narrow)).unwrap();
        assert_eq!(bits_of(&read_all(&mut r, 4096)), bits_of(&want), "{narrow}");
        let decoded = audio_decoder::decode_file(&fixtures.join(narrow)).unwrap();
        assert_eq!(
            bits_of(&decoded.samples),
            bits_of(&want),
            "{narrow}: decode"
        );
    }
}

/// `F=/path/to.wav cargo test --release -p audio-decoder --test stream_reader
/// -- --ignored --nocapture`: times a whole read. Without `F`, a 10-minute
/// stereo 16-bit file is written first.
#[test]
#[ignore]
fn time_a_whole_read() {
    let dir = tempfile::tempdir().unwrap();
    let path = match std::env::var_os("F") {
        Some(f) => PathBuf::from(f),
        None => write(dir.path(), SampleFormat::Int, 16, 2, 2, 48_000 * 600),
    };
    let mut r = WavStreamReader::open(&path).unwrap();
    let mut buf = vec![0.0f32; 16_384 * usize::from(r.channels())];
    let t = std::time::Instant::now();
    let mut sum = 0.0f64;
    loop {
        let n = r.read_frames(&mut buf).unwrap();
        if n == 0 {
            break;
        }
        sum += f64::from(buf[0]);
    }
    println!(
        "READ {:.2}s for {} frames ({sum})",
        t.elapsed().as_secs_f64(),
        r.total_frames()
    );
}

/// A PCM WAV with these `fmt ` fields and `data`, nothing checked.
fn write_plain_fmt(path: &Path, channels: u16, block_align: u16, bits: u16, data: &[u8]) {
    let rate = 8_000u32;
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(4 + 8 + 16 + 8 + data.len() as u32).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&channels.to_le_bytes());
    wav.extend_from_slice(&rate.to_le_bytes());
    wav.extend_from_slice(&(rate * u32::from(block_align)).to_le_bytes());
    wav.extend_from_slice(&block_align.to_le_bytes());
    wav.extend_from_slice(&bits.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(data.len() as u32).to_le_bytes());
    wav.extend_from_slice(data);
    std::fs::write(path, wav).unwrap();
}

/// A `fmt ` chunk whose block alignment is not one container
/// (`wBitsPerSample`) per channel is read one way by the buffered decoder,
/// which sizes a sample by its bits, and another by a reader stepping by the
/// alignment. The stream reader reads neither, so what plays is always what
/// the decoder analysed (a caller transcodes such a file from the decoder).
/// The consistent header beside each is read, and the same way by both.
#[test]
fn a_block_alignment_that_is_not_one_container_per_channel_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let data: Vec<u8> = (0..4_800u32)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
        .collect();
    for (channels, align, bits, consistent) in [
        (1, 3, 16, false),
        (1, 4, 16, false),
        (2, 6, 16, false),
        (2, 8, 24, false),
        (1, 4, 24, false),
        (1, 2, 16, true),
        (2, 6, 24, true),
        (2, 8, 32, true),
    ] {
        let path = dir.path().join(format!("c{channels}-a{align}-b{bits}.wav"));
        write_plain_fmt(&path, channels, align, bits, &data);
        let opened = WavStreamReader::open(&path);
        let what = format!("{channels} ch, align {align}, {bits} bits");
        if consistent {
            let mut reader = opened.unwrap_or_else(|e| panic!("{what}: {e}"));
            assert!(WavStreamReader::open_seekable(&path).is_some(), "{what}");
            let mut streamed = vec![0.0; data.len()];
            let got = reader.read_frames(&mut streamed).unwrap();
            streamed.truncate(got * usize::from(channels));
            let decoded = audio_decoder::decode_file(&path).unwrap();
            assert_eq!(streamed, decoded.samples, "{what}");
        } else {
            assert!(matches!(opened, Err(DecodeError::Corrupt)), "{what}");
            assert!(WavStreamReader::open_seekable(&path).is_none(), "{what}");
        }
    }
}

/// A file with two `fmt ` chunks is read by the last one before its samples,
/// as hound and the buffered decoder both read it, so the stream reader and
/// the decoder read the same samples whichever chunk says what.
#[test]
fn of_two_format_chunks_the_last_is_read_as_the_decoder_reads_it() {
    let fmt = |channels: u16, bits: u16, align: u16| {
        let mut f = b"fmt ".to_vec();
        f.extend_from_slice(&16u32.to_le_bytes());
        f.extend_from_slice(&1u16.to_le_bytes());
        f.extend_from_slice(&channels.to_le_bytes());
        f.extend_from_slice(&8_000u32.to_le_bytes());
        f.extend_from_slice(&(8_000 * u32::from(align)).to_le_bytes());
        f.extend_from_slice(&align.to_le_bytes());
        f.extend_from_slice(&bits.to_le_bytes());
        f
    };
    let dir = tempfile::tempdir().unwrap();
    let data: Vec<u8> = (0..4_800u32)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
        .collect();
    for (first, last) in [
        (fmt(1, 16, 2), fmt(1, 8, 1)),
        (fmt(1, 8, 1), fmt(2, 16, 4)),
        (fmt(2, 16, 4), fmt(1, 16, 2)),
    ] {
        let mut body = b"WAVE".to_vec();
        body.extend_from_slice(&first);
        body.extend_from_slice(&last);
        body.extend_from_slice(b"data");
        body.extend_from_slice(&(data.len() as u32).to_le_bytes());
        body.extend_from_slice(&data);
        let mut wav = b"RIFF".to_vec();
        wav.extend_from_slice(&(body.len() as u32).to_le_bytes());
        wav.extend_from_slice(&body);
        let path = dir.path().join("two-formats.wav");
        std::fs::write(&path, wav).unwrap();

        let decoded = audio_decoder::decode_file(&path).unwrap();
        let mut reader = WavStreamReader::open_seekable(&path).expect("seekable");
        assert_eq!(reader.channels(), decoded.channels);
        let mut streamed = vec![0.0; data.len()];
        let got = reader.read_frames(&mut streamed).unwrap();
        streamed.truncate(got * usize::from(reader.channels()));
        assert_eq!(streamed, decoded.samples);
    }
}
