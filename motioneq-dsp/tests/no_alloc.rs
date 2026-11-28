//! Proves the audio-thread functions never touch the heap. A counting
//! allocator is armed on this thread only while they run.

use motioneq_dsp::filter::FilterParams;
use motioneq_dsp::{response, EqSettings, GraphicLayout, Processor};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Counting;

static ALLOCATIONS: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    static ARMED: Cell<bool> = const { Cell::new(false) };
}

fn note() {
    if ARMED.with(|a| a.get()) {
        ALLOCATIONS.fetch_add(1, Ordering::SeqCst);
    }
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        note();
        System.alloc(layout)
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        note();
        System.alloc_zeroed(layout)
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        note();
        System.realloc(ptr, layout, new_size)
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        System.dealloc(ptr, layout)
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

#[test]
fn audio_path_never_allocates() {
    // Set-up is allowed to allocate (the APO does this outside the audio thread).
    let graphic = GraphicLayout::ThirtyOne.settings(&[3.0; 31], -3.0);
    let mut parametric = EqSettings::with_filters(
        -6.0,
        &[FilterParams::low_shelf(100.0, 6.0, 0.7), FilterParams::high_pass(25.0, 0.7)],
    );
    let mut p = Box::new(Processor::new(48_000.0, 8, &graphic));
    let mut buf = vec![0.25f32; 480 * 8];
    let mut freqs = [0f32; 256];
    let mut curve = [0f32; 256];
    response::log_frequencies(&mut freqs, 20.0, 20000.0);

    ARMED.with(|a| a.set(true));
    for i in 0..200 {
        if i % 10 == 0 {
            parametric.filters[0].freq_hz = 100.0 + i as f32;
            parametric.filters[1].kind =
                if i % 20 == 0 { motioneq_dsp::FilterKind::HighPass } else { motioneq_dsp::FilterKind::Peak };
            parametric.bypass = i % 40 == 0;
            p.apply(&parametric);
        }
        if i == 100 {
            p.set_format(44_100.0, 2);
        }
        p.process_interleaved(&mut buf);
        let _ = p.take_stats();
    }
    response::compute(&parametric, &freqs, 48_000.0, &mut curve);
    let _ = parametric.suggested_preamp_db();
    ARMED.with(|a| a.set(false));

    assert_eq!(ALLOCATIONS.load(Ordering::SeqCst), 0, "the audio path allocated");
}
