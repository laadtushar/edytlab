//! Tagging a FLAC file frees what it allocates.
//!
//! In its own test binary: the count is of the whole process's heap.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicIsize, Ordering};

use audio_engine::{tag_flac, write_flac, Chapter, Tags};

struct Counting;
static LIVE: AtomicIsize = AtomicIsize::new(0);

// SAFETY: every call is passed to the system allocator unchanged.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        LIVE.fetch_add(layout.size() as isize, Ordering::SeqCst);
        // SAFETY: the caller's layout, as `alloc` requires.
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size() as isize, Ordering::SeqCst);
        // SAFETY: `ptr` came from `System.alloc` with this layout.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

#[test]
fn tagging_chapters_leaves_nothing_allocated() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.flac");
    write_flac(&[0.0; 4096], 48_000, 1, &path).unwrap();
    let tags = Tags {
        chapters: (0..100)
            .map(|i| Chapter {
                start_sec: f64::from(i),
                title: "part".into(),
            })
            .collect(),
        ..Tags::default()
    };
    let tag_once = || tag_flac(&path, &tags).unwrap();
    // The first calls set up whatever is set up once, and grow the file to
    // its final size.
    tag_once();
    tag_once();
    let before = LIVE.load(Ordering::SeqCst);
    for _ in 0..20 {
        tag_once();
    }
    let grown = LIVE.load(Ordering::SeqCst) - before;
    // The leaked keys were about 2 KiB a call.
    assert!(grown < 8 * 1024, "{grown} bytes still allocated");
}
