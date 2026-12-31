use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::Arc;

struct RingStorage {
    buf: Box<[AtomicU32]>,
    mask: usize,
    write_idx: AtomicUsize,
    read_idx: AtomicUsize,
}

/// Creates a lock-free SPSC PCM ring buffer with capacity rounded up to a power of 2 (min 256).
pub fn pcm_ring_buffer(min_capacity: usize) -> (PcmProducer, PcmConsumer) {
    let cap = min_capacity.max(256).next_power_of_two();
    let mut vec = Vec::with_capacity(cap);
    for _ in 0..cap {
        vec.push(AtomicU32::new(0));
    }
    let storage = Arc::new(RingStorage {
        buf: vec.into_boxed_slice(),
        mask: cap - 1,
        write_idx: AtomicUsize::new(0),
        read_idx: AtomicUsize::new(0),
    });
    (
        PcmProducer {
            storage: storage.clone(),
        },
        PcmConsumer { storage },
    )
}

pub struct PcmProducer {
    storage: Arc<RingStorage>,
}

impl PcmProducer {
    #[inline]
    pub fn capacity(&self) -> usize {
        self.storage.buf.len()
    }

    #[inline]
    pub fn available_write(&self) -> usize {
        let w = self.storage.write_idx.load(Ordering::Relaxed);
        let r = self.storage.read_idx.load(Ordering::Acquire);
        self.capacity() - w.wrapping_sub(r)
    }

    /// Pushes as many samples as fit without blocking. Returns the count written.
    pub fn push_slice(&mut self, samples: &[f32]) -> usize {
        let w = self.storage.write_idx.load(Ordering::Relaxed);
        let r = self.storage.read_idx.load(Ordering::Acquire);
        let avail = self.capacity() - w.wrapping_sub(r);
        let count = samples.len().min(avail);
        if count == 0 {
            return 0;
        }
        let mask = self.storage.mask;
        for (i, &sample) in samples[..count].iter().enumerate() {
            let slot = (w.wrapping_add(i)) & mask;
            self.storage.buf[slot].store(sample.to_bits(), Ordering::Relaxed);
        }
        self.storage
            .write_idx
            .store(w.wrapping_add(count), Ordering::Release);
        count
    }
}

pub struct PcmConsumer {
    storage: Arc<RingStorage>,
}

impl PcmConsumer {
    #[inline]
    pub fn available_read(&self) -> usize {
        let w = self.storage.write_idx.load(Ordering::Acquire);
        let r = self.storage.read_idx.load(Ordering::Relaxed);
        w.wrapping_sub(r)
    }

    /// Pops up to `out.len()` samples without blocking. Returns the count read.
    pub fn pop_slice(&mut self, out: &mut [f32]) -> usize {
        let w = self.storage.write_idx.load(Ordering::Acquire);
        let r = self.storage.read_idx.load(Ordering::Relaxed);
        let avail = w.wrapping_sub(r);
        let count = out.len().min(avail);
        if count == 0 {
            return 0;
        }
        let mask = self.storage.mask;
        for (i, dst) in out[..count].iter_mut().enumerate() {
            let slot = (r.wrapping_add(i)) & mask;
            *dst = f32::from_bits(self.storage.buf[slot].load(Ordering::Relaxed));
        }
        self.storage
            .read_idx
            .store(r.wrapping_add(count), Ordering::Release);
        count
    }

    /// Discards all currently buffered samples in O(1) without blocking.
    pub fn clear(&mut self) {
        let w = self.storage.write_idx.load(Ordering::Acquire);
        self.storage.read_idx.store(w, Ordering::Release);
    }
}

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
