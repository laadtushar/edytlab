//! `WavStreamReader` reads samples in blocks (#1237). These pin its output
//! to what hound's per-sample iterator, which it replaced, gave for the same
//! file: every PCM layout the reader takes, any batch size, skips, seeks, a
//! file cut short and a layout hound refuses.

use std::path::{Path, PathBuf};

use audio_decoder::{DecodeError, WavStreamReader};
use hound::{SampleFormat, WavSpec, WavSpecEx, WavWriter};

/// Every layout, as (format, bits, bytes per sample).
const LAYOUTS: &[(SampleFormat, u16, u16)] = &[
    (SampleFormat::Int, 8, 1),
    (SampleFormat::Int, 16, 2),
    (SampleFormat::Int, 24, 3),
    (SampleFormat::Int, 24, 4),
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
