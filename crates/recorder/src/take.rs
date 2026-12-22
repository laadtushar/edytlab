//! The writer thread that streams a take from the ring to disk (#1203).
//!
//! The audio callback only pushes into a [`ring`](crate::ring); this thread
//! drains it into a WAV file as the take runs, so a long take costs the ring's
//! few seconds of memory, not the whole take, and whatever was written before
//! a crash is still on disk. Ardour's butler thread does this job for its
//! capture buffers (<https://ardour.org/transport_threading.html>).
//!
//! Every [`FLUSH_EVERY_SEC`] the writer calls [`hound::WavWriter::flush`],
//! which writes what is buffered and updates the header's lengths, so the file
//! reads back up to that point if the app dies mid-take; it also keeps the
//! file's modification time fresh, which is how the store tells a take being
//! written from a leftover (`session::audio_store::STALE_PUT_AGE`).

use std::io::{Seek, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use crate::ring::Consumer;

/// Seconds between checkpoints (header rewritten, file flushed).
pub const FLUSH_EVERY_SEC: u32 = 1;

/// How long the writer sleeps when the ring is empty. The ring holds
/// [`RING_SECONDS`](crate::RING_SECONDS) of audio, so this is far inside it.
const IDLE: Duration = Duration::from_millis(10);

/// The most bytes of samples a take writes. A WAV's lengths are 32-bit, and
/// hound counts the bytes written in a `u32` that wraps past 4 GiB (a header
/// that then reads as a few seconds), so a take stops here, with room for the
/// header: about 3 h 6 min of 48 kHz stereo.
pub const MAX_DATA_BYTES: u64 = u32::MAX as u64 - 1024;

/// What the writer wrote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Written {
    /// Frames in the file.
    pub frames: u64,
    /// The take reached [`MAX_DATA_BYTES`]; what came after is not in the file.
    pub too_long: bool,
}

/// Start the writer thread: drain `ring` into `writer` until `stop` is set and
/// the ring is empty, then finalize the file. `sample_rate` sets how often it
/// checkpoints. Answers the frames written, or the first write error (after
/// which it stops writing; what the callback pushes then is lost, and the
/// file holds what the last checkpoint wrote).
pub fn spawn_writer<W>(
    ring: Consumer,
    writer: hound::WavWriter<W>,
    sample_rate: u32,
    stop: Arc<AtomicBool>,
) -> std::io::Result<JoinHandle<Result<Written, hound::Error>>>
where
    W: Write + Seek + Send + 'static,
{
    spawn_writer_limited(ring, writer, sample_rate, stop, MAX_DATA_BYTES)
}

/// [`spawn_writer`] with the byte limit passed in, so a test can reach it.
fn spawn_writer_limited<W>(
    mut ring: Consumer,
    mut writer: hound::WavWriter<W>,
    sample_rate: u32,
    stop: Arc<AtomicBool>,
    max_data_bytes: u64,
) -> std::io::Result<JoinHandle<Result<Written, hound::Error>>>
where
    W: Write + Seek + Send + 'static,
{
    std::thread::Builder::new()
        .name("recorder-writer".into())
        .spawn(move || {
            let channels = ring.channels();
            // A tenth of a second per pop; allocated once.
            let mut buf = vec![0.0f32; (sample_rate as usize / 10).max(1) * channels];
            let checkpoint = u64::from(sample_rate.max(1)) * u64::from(FLUSH_EVERY_SEC);
            let max_frames = max_data_bytes / (4 * channels as u64);
            let mut too_long = false;
            let mut frames = 0u64;
            let mut since_flush = 0u64;
            loop {
                // Read the flag before draining: once it is set the callback
                // has stopped, so an empty ring after it is the end.
                let stopping = stop.load(Ordering::Acquire);
                let n = ring.pop(&mut buf);
                // Past the limit the ring is still drained, so the callback
                // never sees it full, and nothing more is written.
                let room = (max_frames - frames.min(max_frames)) as usize * channels;
                let keep = n.min(room);
                too_long |= keep < n;
                for s in &buf[..keep] {
                    writer.write_sample(*s)?;
                }
                let got = (keep / channels) as u64;
                frames += got;
                since_flush += got;
                if since_flush >= checkpoint {
                    writer.flush()?;
                    since_flush = 0;
                }
                if n == 0 {
                    if stopping {
                        break;
                    }
                    std::thread::sleep(IDLE);
                }
            }
            writer.finalize()?;
            Ok(Written { frames, too_long })
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ring::ring;
    use std::io::Cursor;
    use std::sync::Mutex;

    fn spec(sample_rate: u32, channels: u16) -> hound::WavSpec {
        hound::WavSpec {
            channels,
            sample_rate,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        }
    }

    /// A sample no other frame or channel shares, so a lost, repeated or
    /// swapped sample shows.
    fn sample(frame: u64, channel: u16) -> f32 {
        ((frame % 1_000_000) as f32) * if channel == 0 { 1.0 } else { -1.0 }
    }

    /// A `Write + Seek` the test can read after the writer is done with it.
    #[derive(Clone, Default)]
    struct Shared(Arc<Mutex<Cursor<Vec<u8>>>>);
    impl Write for Shared {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().write(b)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    impl Seek for Shared {
        fn seek(&mut self, p: std::io::SeekFrom) -> std::io::Result<u64> {
            self.0.lock().unwrap().seek(p)
        }
    }

    /// Sixty seconds of stereo at 8 kHz through a ring of one second, fed in
    /// callback-sized blocks at faster than real time: the file holds every
    /// frame, in order, and nothing is lost.
    #[test]
    fn a_take_many_times_the_ring_is_written_whole() {
        const RATE: u32 = 8_000;
        const CH: u16 = 2;
        const FRAMES: u64 = 60 * RATE as u64;
        let (mut producer, consumer) = ring(RATE as usize, CH);
        let out = Shared::default();
        let writer = hound::WavWriter::new(out.clone(), spec(RATE, CH)).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let handle = spawn_writer(consumer, writer, RATE, Arc::clone(&stop)).unwrap();

        let mut frame = 0u64;
        let mut block = Vec::with_capacity(400 * CH as usize);
        while frame < FRAMES {
            block.clear();
            let n = (FRAMES - frame).min(400);
            for f in frame..frame + n {
                block.extend((0..CH).map(|c| sample(f, c)));
            }
            // A real callback cannot wait; this one may, to model a device
            // that delivers no faster than the writer drains on a loaded
            // machine, while still being far faster than real time.
            let mut pushed = 0;
            while pushed == 0 {
                pushed = producer.push(&block);
                if pushed == 0 {
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
            assert_eq!(pushed as u64, n, "a block either fits whole or waits");
            frame += n;
        }
        stop.store(true, Ordering::Release);
        let written = handle.join().unwrap().unwrap();
        assert_eq!(
            written,
            Written {
                frames: FRAMES,
                too_long: false
            }
        );

        let bytes = out.0.lock().unwrap().get_ref().clone();
        let mut reader = hound::WavReader::new(Cursor::new(bytes)).unwrap();
        assert_eq!(reader.spec(), spec(RATE, CH));
        assert_eq!(u64::from(reader.duration()), FRAMES);
        for (i, s) in reader.samples::<f32>().enumerate() {
            let (f, c) = ((i / CH as usize) as u64, (i % CH as usize) as u16);
            assert_eq!(s.unwrap(), sample(f, c), "frame {f} channel {c}");
        }
    }

    /// A writer that cannot keep up (here, one that is not started until the
    /// ring has overflowed) loses whole frames and says how many; the file
    /// holds the rest, aligned.
    #[test]
    fn an_overflow_is_counted_and_the_rest_kept() {
        const RATE: u32 = 1_000;
        let (mut producer, consumer) = ring(100, 1);
        let block: Vec<f32> = (0..250).map(|f| sample(f, 0)).collect();
        assert_eq!(producer.push(&block), 100);
        assert_eq!(consumer.lost_frames(), 150);
        let out = Shared::default();
        let writer = hound::WavWriter::new(out.clone(), spec(RATE, 1)).unwrap();
        let stop = Arc::new(AtomicBool::new(true));
        let written = spawn_writer(consumer, writer, RATE, stop)
            .unwrap()
            .join()
            .unwrap()
            .unwrap();
        assert_eq!(written.frames, 100);
        let bytes = out.0.lock().unwrap().get_ref().clone();
        let reader = hound::WavReader::new(Cursor::new(bytes)).unwrap();
        let got: Vec<f32> = reader.into_samples::<f32>().map(Result::unwrap).collect();
        assert_eq!(got, block[..100]);
    }

    /// A take that reaches the WAV size limit stops there, says so, and keeps
    /// a file whose header is right.
    #[test]
    fn a_take_past_the_size_limit_stops_and_says_so() {
        const RATE: u32 = 1_000;
        let (mut producer, consumer) = ring(1_000, 2);
        let block: Vec<f32> = (0..500u64)
            .flat_map(|f| [sample(f, 0), sample(f, 1)])
            .collect();
        producer.push(&block);
        let out = Shared::default();
        let writer = hound::WavWriter::new(out.clone(), spec(RATE, 2)).unwrap();
        let stop = Arc::new(AtomicBool::new(true));
        // Room for 300 frames of stereo float.
        let written = spawn_writer_limited(consumer, writer, RATE, stop, 300 * 8)
            .unwrap()
            .join()
            .unwrap()
            .unwrap();
        assert_eq!(
            written,
            Written {
                frames: 300,
                too_long: true
            }
        );
        let bytes = out.0.lock().unwrap().get_ref().clone();
        let reader = hound::WavReader::new(Cursor::new(bytes)).unwrap();
        assert_eq!(reader.duration(), 300);
    }

    /// A take cut off mid-way (the app killed) still reads back up to the
    /// last checkpoint, because each checkpoint rewrites the header.
    #[test]
    fn a_checkpoint_leaves_a_readable_file() {
        const RATE: u32 = 1_000;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("take.wav");
        let (mut producer, consumer) = ring(10_000, 1);
        let writer = hound::WavWriter::create(&path, spec(RATE, 1)).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let handle = spawn_writer(consumer, writer, RATE, Arc::clone(&stop)).unwrap();
        let block: Vec<f32> = (0..2_500).map(|f| sample(f, 0)).collect();
        producer.push(&block);
        // Wait for the writer to pass two checkpoints, then read the file as
        // it stands, before it is finalized.
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        let frames = loop {
            if let Ok(r) = hound::WavReader::open(&path) {
                if r.duration() >= 2_000 {
                    break r.duration();
                }
            }
            assert!(
                std::time::Instant::now() < deadline,
                "no checkpoint written"
            );
            std::thread::sleep(Duration::from_millis(5));
        };
        let reader = hound::WavReader::open(&path).unwrap();
        let got: Vec<f32> = reader.into_samples::<f32>().map(Result::unwrap).collect();
        assert_eq!(got.len() as u32, frames);
        assert_eq!(got, block[..got.len()]);
        stop.store(true, Ordering::Release);
        assert_eq!(handle.join().unwrap().unwrap().frames, 2_500);
    }
}
