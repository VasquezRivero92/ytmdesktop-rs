//! Compile the same ring implementation without linking a device backend.
#[cfg(feature = "model")]
use loom::sync as pcm_sync;
#[cfg(not(feature = "model"))]
use std::sync as pcm_sync;

pub mod ring {
    #[cfg(all(test, feature = "model"))]
    use loom::{model as exercise, thread::spawn};
    #[cfg(all(test, not(feature = "model")))]
    use std::thread::spawn;
    #[cfg(all(test, not(feature = "model")))]
    fn exercise(f: impl FnOnce()) {
        f()
    }

    include!("../../crates/ytmd-audio/src/ring_buffer/pcm.rs");

    #[cfg(test)]
    #[test]
    fn loom_publish_across_counter_wrap() {
        exercise(|| {
            let (mut tx, mut rx) = allocate_ring(2);
            tx.storage.write_idx.store(usize::MAX, Ordering::Relaxed);
            tx.storage.read_idx.store(usize::MAX, Ordering::Relaxed);
            let writer = spawn(move || {
                assert_eq!(tx.push_slice(&[1.0, 2.0, 3.0]), 2);
            });
            let mut out = [0.0; 2];
            let first = rx.pop_slice(&mut out);
            assert!(matches!(first, 0 | 2));
            writer.join().unwrap();
            assert_eq!(rx.pop_slice(&mut out[first..]), 2 - first);
            assert_eq!(out, [1.0, 2.0]);
            assert_eq!(rx.available_read(), 0);
        });
    }

    #[cfg(test)]
    #[test]
    fn loom_clear_and_reuse() {
        exercise(|| {
            let (mut tx, mut rx) = allocate_ring(2);
            assert_eq!(tx.push_slice(&[1.0, 2.0]), 2);
            let writer = spawn(move || tx.push_slice(&[3.0, 4.0]));
            rx.clear();
            let written = writer.join().unwrap();
            assert!(matches!(written, 0 | 2));
            let mut out = [0.0; 2];
            assert_eq!(rx.pop_slice(&mut out), written);
            if written != 0 {
                assert_eq!(out, [3.0, 4.0]);
            }
        });
    }

    #[cfg(test)]
    #[test]
    fn seek_boundary_survives_wrap_and_concurrent_publication() {
        exercise(|| {
            let (mut tx, mut rx) = allocate_ring(4);
            tx.storage.write_idx.store(usize::MAX, Ordering::Relaxed);
            tx.storage.read_idx.store(usize::MAX, Ordering::Relaxed);
            assert_eq!(tx.push_slice(&[1.0, 2.0]), 2);
            let boundary = tx.write_position();
            let writer = spawn(move || tx.push_slice(&[3.0, 4.0]));
            rx.discard_before(boundary);
            assert_eq!(writer.join().unwrap(), 2);
            let mut samples = [0.0; 4];
            assert_eq!(rx.pop_slice(&mut samples), 2);
            assert_eq!(samples, [3.0, 4.0, 0.0, 0.0]);
            rx.discard_before(boundary);
            assert_eq!(rx.available_read(), 0);
        });
    }
}
