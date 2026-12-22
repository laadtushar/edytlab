//! A single-producer, single-consumer ring of samples for the audio callback
//! (#1203).
//!
//! The input callback runs on the audio thread, where a lock can wait on the
//! thread that holds it and an allocation can wait on the allocator; either
//! is a dropout (`docs/agents/recording.md`: the callbacks never lock,
//! allocate or log). So the callback pushes into this ring, allocated once
//! before the stream starts, and a writer thread drains it to disk: the
//! pattern of Ardour's capture ring buffers and its butler thread, and of
//! `rtrb`, a wait-free SPSC ring. It is written here on `std` atomics, as
//! `duplex.rs` keeps its capture in a preallocated `Vec<AtomicU32>`, rather
//! than adding a dependency for some sixty lines.
//!
//! Samples are stored as their bits in `AtomicU32`s, so neither side needs
//! `unsafe`. Each side owns one counter and only reads the other's: the
//! producer publishes what it wrote with a `Release` store of `written`, which
//! the consumer's `Acquire` load pairs with, and the reverse for `read`. The
//! counters only grow (wrapping), and a slot is `counter % capacity`.
//!
//! Only whole frames go in and come out, so a full ring drops a frame whole
//! and never shifts the channels of what follows. What did not fit is counted
//! (`lost_frames`), never waited for.

use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;

struct Shared {
    slots: Box<[AtomicU32]>,
    channels: usize,
    written: AtomicUsize,
    read: AtomicUsize,
    lost_frames: AtomicU64,
}

impl Shared {
    fn capacity(&self) -> usize {
        self.slots.len()
    }
}

/// The audio callback's end.
pub struct Producer {
    shared: Arc<Shared>,
}

/// The writer thread's end.
pub struct Consumer {
    shared: Arc<Shared>,
}

/// A ring holding `frames` frames of `channels` channels. Allocates here, and
/// never after.
pub fn ring(frames: usize, channels: u16) -> (Producer, Consumer) {
    let channels = usize::from(channels.max(1));
    let slots: Box<[AtomicU32]> = (0..frames.max(1) * channels)
        .map(|_| AtomicU32::new(0))
        .collect();
    let shared = Arc::new(Shared {
        slots,
        channels,
        written: AtomicUsize::new(0),
        read: AtomicUsize::new(0),
        lost_frames: AtomicU64::new(0),
    });
    (
        Producer {
            shared: Arc::clone(&shared),
        },
        Consumer { shared },
    )
}

impl Producer {
    /// Push as many whole frames of `data` as fit, and count the rest as
    /// lost. Never blocks, locks or allocates. Answers the frames pushed.
    pub fn push(&mut self, data: &[f32]) -> usize {
        let s = &*self.shared;
        let w = s.written.load(Ordering::Relaxed);
        let r = s.read.load(Ordering::Acquire);
        let free = s.capacity() - w.wrapping_sub(r);
        let offered = data.len() / s.channels * s.channels;
        let n = offered.min(free / s.channels * s.channels);
        for (i, sample) in data[..n].iter().enumerate() {
            s.slots[w.wrapping_add(i) % s.capacity()].store(sample.to_bits(), Ordering::Relaxed);
        }
        s.written.store(w.wrapping_add(n), Ordering::Release);
        let lost = (data.len() - n) / s.channels;
        if lost > 0 {
            s.lost_frames.fetch_add(lost as u64, Ordering::Relaxed);
        }
        n / s.channels
    }
}

impl Consumer {
    /// Move up to `out.len()` samples (whole frames) out of the ring into
    /// `out`. Answers how many samples were moved; 0 when it is empty.
    pub fn pop(&mut self, out: &mut [f32]) -> usize {
        let s = &*self.shared;
        let r = s.read.load(Ordering::Relaxed);
        let w = s.written.load(Ordering::Acquire);
        let ready = w.wrapping_sub(r);
        let n = ready.min(out.len() / s.channels * s.channels);
        for (i, slot) in out[..n].iter_mut().enumerate() {
            *slot =
                f32::from_bits(s.slots[r.wrapping_add(i) % s.capacity()].load(Ordering::Relaxed));
        }
        s.read.store(r.wrapping_add(n), Ordering::Release);
        n
    }

    /// Frames the producer could not fit, so far.
    pub fn lost_frames(&self) -> u64 {
        self.shared.lost_frames.load(Ordering::Relaxed)
    }

    /// Channels per frame.
    pub fn channels(&self) -> usize {
        self.shared.channels
    }

    /// A handle that reads the lost-frame count after this end has moved to
    /// the writer thread.
    pub fn lost(&self) -> LostFrames {
        LostFrames {
            shared: Arc::clone(&self.shared),
        }
    }
}

/// Reads how many frames a ring has lost, from any thread.
pub struct LostFrames {
    shared: Arc<Shared>,
}

impl LostFrames {
    pub fn get(&self) -> u64 {
        self.shared.lost_frames.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_goes_in_comes_out_in_order_across_the_wrap() {
        let (mut p, mut c) = ring(4, 2);
        let mut out = [0.0f32; 8];
        let mut next = 0.0f32;
        let mut expect = 0.0f32;
        for _ in 0..50 {
            let data: Vec<f32> = (0..6)
                .map(|_| {
                    next += 1.0;
                    next
                })
                .collect();
            assert_eq!(p.push(&data), 3);
            let n = c.pop(&mut out);
            assert_eq!(n, 6);
            for v in &out[..n] {
                expect += 1.0;
                assert_eq!(*v, expect);
            }
        }
        assert_eq!(c.lost_frames(), 0);
    }

    /// A full ring drops whole frames and counts them, and what it kept is
    /// still aligned on frames.
    #[test]
    fn a_full_ring_drops_whole_frames_and_counts_them() {
        let (mut p, mut c) = ring(3, 2);
        assert_eq!(p.push(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0]), 3);
        assert_eq!(c.lost_frames(), 1);
        // A ragged tail (half a frame) is not a frame: dropped, not stored.
        let mut out = [0.0f32; 16];
        assert_eq!(c.pop(&mut out), 6);
        assert_eq!(&out[..6], &[1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
        assert_eq!(p.push(&[9.0, 10.0, 11.0]), 1);
        assert_eq!(c.pop(&mut out), 2);
        assert_eq!(&out[..2], &[9.0, 10.0]);
    }

    /// The producer on one thread and the consumer on another, many times
    /// the ring's size: every sample arrives once, in order, or is counted
    /// lost as a whole frame.
    #[test]
    fn two_threads_lose_nothing_silently() {
        const CH: u16 = 2;
        const FRAMES: usize = 200_000;
        let (mut p, mut c) = ring(256, CH);
        let producer = std::thread::spawn(move || {
            let mut frame = 0usize;
            while frame < FRAMES {
                let n = (FRAMES - frame).min(37);
                let data: Vec<f32> = (frame..frame + n)
                    .flat_map(|f| [f as f32, -(f as f32)])
                    .collect();
                p.push(&data);
                frame += n;
                if frame % 1_000 < 37 {
                    std::thread::yield_now();
                }
            }
        });
        let mut got = Vec::new();
        let mut out = [0.0f32; 64];
        loop {
            let n = c.pop(&mut out);
            got.extend_from_slice(&out[..n]);
            if n == 0 && producer.is_finished() {
                let n = c.pop(&mut out);
                got.extend_from_slice(&out[..n]);
                if n == 0 {
                    break;
                }
            }
        }
        producer.join().unwrap();
        assert_eq!(got.len() % 2, 0);
        let frames = got.len() / 2;
        assert_eq!(frames as u64 + c.lost_frames(), FRAMES as u64);
        let mut last = -1.0f32;
        for pair in got.chunks(2) {
            assert_eq!(pair[1], -pair[0], "channels stay aligned");
            assert!(pair[0] > last, "in order, each once");
            last = pair[0];
        }
    }
}
