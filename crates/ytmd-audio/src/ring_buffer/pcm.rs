use super::pcm_sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use super::pcm_sync::Arc;

struct RingStorage {
    buf: Box<[AtomicU32]>,
    mask: usize,
    write_idx: AtomicUsize,
    read_idx: AtomicUsize,
}

/// Creates a lock-free SPSC PCM ring buffer with capacity rounded up to a power of 2 (min 256).
pub fn pcm_ring_buffer(min_capacity: usize) -> (PcmProducer, PcmConsumer) {
    allocate_ring(min_capacity.max(256).next_power_of_two())
}

fn allocate_ring(cap: usize) -> (PcmProducer, PcmConsumer) {
    debug_assert!(cap.is_power_of_two());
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

    /// Producer-owned cursor at a discontinuity, before publishing the new samples.
    pub fn write_position(&self) -> usize {
        self.storage.write_idx.load(Ordering::Relaxed)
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

    /// Discard the prefix preceding a producer marker. Never rewind a reader.
    pub fn discard_before(&mut self, position: usize) {
        let read = self.storage.read_idx.load(Ordering::Relaxed);
        if position.wrapping_sub(read) <= self.available_read() {
            self.storage.read_idx.store(position, Ordering::Release);
        }
    }

    /// Discards all currently buffered samples in O(1) without blocking.
    pub fn clear(&mut self) {
        let w = self.storage.write_idx.load(Ordering::Acquire);
        self.storage.read_idx.store(w, Ordering::Release);
    }
}
