// The isolated model substitutes Loom primitives for this same implementation.
use std::sync as pcm_sync;
mod pcm;
pub use pcm::{pcm_ring_buffer, PcmConsumer, PcmProducer};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_buffer_handles_wrap_around_full_empty_and_clear() {
        let (mut prod, mut cons) = pcm_ring_buffer(256);
        assert_eq!(prod.capacity(), 256);
        assert_eq!(prod.available_write(), 256);
        assert_eq!(cons.available_read(), 0);

        let first: Vec<f32> = (0..200).map(|i| i as f32).collect();
        assert_eq!(prod.push_slice(&first), 200);
        assert_eq!(prod.available_write(), 56);
        assert_eq!(cons.available_read(), 200);

        let mut out = vec![0.0_f32; 150];
        assert_eq!(cons.pop_slice(&mut out), 150);
        assert_eq!(out, first[..150]);
        assert_eq!(prod.available_write(), 206);

        // Push 220 samples to wrap around the 256-slot buffer; only 206 fit.
        let second: Vec<f32> = (1000..1220).map(|i| i as f32).collect();
        assert_eq!(prod.push_slice(&second), 206);
        assert_eq!(prod.available_write(), 0);

        let mut tail = vec![0.0_f32; 300];
        let popped = cons.pop_slice(&mut tail);
        assert_eq!(popped, 256);
        assert_eq!(&tail[..50], &first[150..200]);
        assert_eq!(&tail[50..256], &second[..206]);

        let mut empty = [0.0_f32; 8];
        assert_eq!(cons.pop_slice(&mut empty), 0);

        assert_eq!(prod.push_slice(&[1.0, 2.0, 3.0]), 3);
        cons.clear();
        assert_eq!(cons.available_read(), 0);
        assert_eq!(cons.pop_slice(&mut empty), 0);
    }

    #[test]
    fn ring_buffer_concurrent_spsc_preserves_exact_order() {
        let total = 100_000usize;
        let (mut prod, mut cons) = pcm_ring_buffer(1024);

        let producer_handle = std::thread::spawn(move || {
            let mut sent = 0usize;
            let mut batch = [0.0_f32; 127];
            while sent < total {
                let n = (total - sent).min(batch.len());
                for (i, slot) in batch[..n].iter_mut().enumerate() {
                    *slot = (sent + i) as f32;
                }
                let mut offset = 0;
                while offset < n {
                    let pushed = prod.push_slice(&batch[offset..n]);
                    if pushed == 0 {
                        std::thread::yield_now();
                    } else {
                        offset += pushed;
                    }
                }
                sent += n;
            }
        });

        let mut received = 0usize;
        let mut out = [0.0_f32; 93];
        while received < total {
            let n = cons.pop_slice(&mut out);
            if n == 0 {
                std::thread::yield_now();
                continue;
            }
            for &sample in &out[..n] {
                assert_eq!(sample, received as f32);
                received += 1;
            }
        }

        producer_handle.join().unwrap();
    }

    #[test]
    fn ring_buffer_stress_wrap_and_clear_100k_samples() {
        let (mut prod, mut cons) = pcm_ring_buffer(512);
        let total = 100_000usize;
        let mut produced = 0usize;
        let mut consumed = 0usize;
        let mut buf = [0.0_f32; 73];

        while consumed < total {
            while produced < total {
                let to_push = (total - produced).min(61);
                let chunk: Vec<f32> = (0..to_push).map(|i| (produced + i) as f32).collect();
                let pushed = prod.push_slice(&chunk);
                produced += pushed;
                if pushed == 0 {
                    break;
                }
            }
            let popped = cons.pop_slice(&mut buf);
            for &v in &buf[..popped] {
                assert_eq!(v, consumed as f32);
                consumed += 1;
            }
        }
        assert_eq!(cons.pop_slice(&mut buf), 0);
        assert_eq!(prod.push_slice(&[1.0, 2.0, 3.0]), 3);
        cons.clear();
        assert_eq!(cons.pop_slice(&mut buf), 0);
    }
}
