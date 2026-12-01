//! Pure `#![forbid(unsafe_code)]` VirtIO 1.2 Split Virtqueue (Section 2.7).
//!
//! Uses `#[repr(C)]` hardware-exact descriptor/available/used rings with `AtomicU16` ring indices
//! (`Release` on driver publication, `Acquire` on device completion polling) so the compiler
//! emits genuine load-acquire / store-release instructions without a single `unsafe` block.

use core::fmt;
use core::sync::atomic::{fence, AtomicU16, Ordering};

use crate::transport::QueueAddresses;

/// Descriptor continues via the `next` field (`VIRTQ_DESC_F_NEXT`).
pub const VIRTQ_DESC_F_NEXT: u16 = 1;
/// Buffer is device-writable rather than device-readable (`VIRTQ_DESC_F_WRITE`).
pub const VIRTQ_DESC_F_WRITE: u16 = 2;

/// Single 16-byte VirtIO 1.2 Split Virtqueue descriptor (`struct virtq_desc`).
#[repr(C, align(16))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VirtqDesc {
    /// Guest physical address of the buffer.
    pub addr: u64,
    /// Byte length of the buffer.
    pub len: u32,
    /// `VIRTQ_DESC_F_*` flags.
    pub flags: u16,
    /// Index of the next descriptor if `VIRTQ_DESC_F_NEXT` is set.
    pub next: u16,
}

impl VirtqDesc {
    /// Zeroed inactive descriptor.
    pub const ZERO: Self = Self {
        addr: 0,
        len: 0,
        flags: 0,
        next: 0,
    };
}

/// VirtIO 1.2 Driver / Available Ring (`struct virtq_avail`), cache-line aligned to avoid false sharing.
#[repr(C, align(64))]
pub struct VirtqAvail<const N: usize> {
    flags: u16,
    idx: AtomicU16,
    ring: [u16; N],
    used_event: u16,
}

impl<const N: usize> VirtqAvail<N> {
    const fn new() -> Self {
        Self {
            flags: 0,
            idx: AtomicU16::new(0),
            ring: [0; N],
            used_event: 0,
        }
    }
}

/// Single 8-byte VirtIO 1.2 Used Ring element (`struct virtq_used_elem`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VirtqUsedElem {
    /// Head descriptor index of the completed chain.
    pub id: u32,
    /// Total bytes written into device-writable buffers of the chain.
    pub len: u32,
}

impl VirtqUsedElem {
    /// Zeroed unused completion element.
    pub const ZERO: Self = Self { id: 0, len: 0 };
}

/// VirtIO 1.2 Device / Used Ring (`struct virtq_used`), cache-line aligned to avoid false sharing.
#[repr(C, align(64))]
pub struct VirtqUsed<const N: usize> {
    flags: u16,
    idx: AtomicU16,
    ring: [VirtqUsedElem; N],
    avail_event: u16,
}

impl<const N: usize> VirtqUsed<N> {
    const fn new() -> Self {
        Self {
            flags: 0,
            idx: AtomicU16::new(0),
            ring: [VirtqUsedElem::ZERO; N],
            avail_event: 0,
        }
    }
}

/// Single buffer segment to chain into a [`SplitVirtqueue`] submission.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DescEntry {
    phys_addr: u64,
    len: u32,
    device_writable: bool,
}

impl DescEntry {
    /// Buffer readable by the device (host -> device).
    #[must_use]
    pub const fn device_read(phys_addr: u64, len: u32) -> Self {
        Self {
            phys_addr,
            len,
            device_writable: false,
        }
    }

    /// Buffer writable by the device (device -> host).
    #[must_use]
    pub const fn device_write(phys_addr: u64, len: u32) -> Self {
        Self {
            phys_addr,
            len,
            device_writable: true,
        }
    }

    /// Physical address of this buffer segment.
    #[must_use]
    pub const fn phys_addr(self) -> u64 {
        self.phys_addr
    }

    /// Byte length of this buffer segment.
    #[must_use]
    pub const fn len(self) -> u32 {
        self.len
    }

    /// Returns `true` if `len == 0`.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.len == 0
    }

    /// Returns `true` if the device is allowed to write into this buffer.
    #[must_use]
    pub const fn is_device_writable(self) -> bool {
        self.device_writable
    }
}

/// Completed descriptor chain popped from the Device Used Ring.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UsedCompletion {
    head: u16,
    bytes_written: u32,
}

impl UsedCompletion {
    /// Primary constructor.
    #[must_use]
    pub const fn new(head: u16, bytes_written: u32) -> Self {
        Self {
            head,
            bytes_written,
        }
    }

    /// Head descriptor index that completed.
    #[must_use]
    pub const fn head(self) -> u16 {
        self.head
    }

    /// Total bytes written by the device into writable descriptors of this chain.
    #[must_use]
    pub const fn bytes_written(self) -> u32 {
        self.bytes_written
    }
}

/// Typed failure raised by [`SplitVirtqueue`] descriptor management.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueueFault {
    /// Attempted to push an empty descriptor chain.
    EmptyChain,
    /// Not enough free descriptors remain to hold the requested chain.
    RingFull { needed: usize, available: usize },
    /// Descriptor segment had a null physical address or zero length.
    InvalidDescriptor,
}

impl fmt::Display for QueueFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyChain => f.write_str("cannot submit empty virtqueue descriptor chain"),
            Self::RingFull { needed, available } => write!(
                f,
                "virtqueue ring full (needed {needed} descriptors, {available} free)"
            ),
            Self::InvalidDescriptor => {
                f.write_str("virtqueue descriptor has null physical address or zero length")
            }
        }
    }
}

/// Fixed-capacity VirtIO 1.2 Split Virtqueue with `N` descriptors (`N` must be a power of two).
#[repr(C, align(4096))]
pub struct SplitVirtqueue<const N: usize> {
    desc: [VirtqDesc; N],
    avail: VirtqAvail<N>,
    used: VirtqUsed<N>,
    allocated: [bool; N],
    free_count: u16,
    avail_shadow: u16,
    last_used_idx: u16,
}

impl<const N: usize> SplitVirtqueue<N> {
    /// Primary code-free constructor initializing an empty Split Virtqueue.
    #[must_use]
    pub const fn new() -> Self {
        const {
            assert!(N > 0 && N <= 256 && N.is_power_of_two());
        }
        Self {
            desc: [VirtqDesc::ZERO; N],
            avail: VirtqAvail::new(),
            used: VirtqUsed::new(),
            allocated: [false; N],
            free_count: N as u16,
            avail_shadow: 0,
            last_used_idx: 0,
        }
    }

    /// Fixed descriptor capacity `N`.
    #[must_use]
    pub const fn capacity(&self) -> u16 {
        N as u16
    }

    /// Number of descriptors currently free for allocation.
    #[must_use]
    pub const fn free_descriptors(&self) -> u16 {
        self.free_count
    }

    /// Number of descriptors currently owned by the device (in-flight).
    #[must_use]
    pub const fn in_flight_descriptors(&self) -> u16 {
        (N as u16) - self.free_count
    }

    /// Computes physical [`QueueAddresses`] by applying `virt_to_phys` to each ring base pointer.
    #[must_use]
    pub fn queue_addresses(&self, virt_to_phys: impl Fn(*const u8) -> u64) -> QueueAddresses {
        let desc_ptr = core::ptr::addr_of!(self.desc) as *const u8;
        let avail_ptr = core::ptr::addr_of!(self.avail) as *const u8;
        let used_ptr = core::ptr::addr_of!(self.used) as *const u8;
        QueueAddresses::new(
            virt_to_phys(desc_ptr),
            virt_to_phys(avail_ptr),
            virt_to_phys(used_ptr),
        )
    }

    /// Inspects descriptor `index` (used by simulators and unit tests).
    #[must_use]
    pub const fn descriptor(&self, index: u16) -> Option<VirtqDesc> {
        let idx = index as usize;
        if idx < N {
            Some(self.desc[idx])
        } else {
            None
        }
    }

    /// Allocates and chains `entries`, publishes the head into the Available Ring with release
    /// semantics, and returns the head descriptor index.
    pub fn push_chain(&mut self, entries: &[DescEntry]) -> Result<u16, QueueFault> {
        if entries.is_empty() {
            return Err(QueueFault::EmptyChain);
        }
        if entries.len() > usize::from(self.free_count) {
            return Err(QueueFault::RingFull {
                needed: entries.len(),
                available: usize::from(self.free_count),
            });
        }
        for entry in entries {
            if entry.phys_addr == 0 || entry.len == 0 {
                return Err(QueueFault::InvalidDescriptor);
            }
        }

        let mut indices = [0_u16; 8];
        if entries.len() > indices.len() {
            return Err(QueueFault::RingFull {
                needed: entries.len(),
                available: indices.len(),
            });
        }

        let mut found = 0;
        let mut scan = 0;
        while scan < N && found < entries.len() {
            if !self.allocated[scan] {
                indices[found] = scan as u16;
                found += 1;
            }
            scan += 1;
        }
        if found < entries.len() {
            return Err(QueueFault::RingFull {
                needed: entries.len(),
                available: found,
            });
        }

        let mut i = 0;
        while i < entries.len() {
            let slot = indices[i] as usize;
            let entry = entries[i];
            let has_next = i + 1 < entries.len();
            let mut flags = if entry.device_writable {
                VIRTQ_DESC_F_WRITE
            } else {
                0
            };
            let next = if has_next {
                flags |= VIRTQ_DESC_F_NEXT;
                indices[i + 1]
            } else {
                0
            };
            self.desc[slot] = VirtqDesc {
                addr: entry.phys_addr,
                len: entry.len,
                flags,
                next,
            };
            self.allocated[slot] = true;
            i += 1;
        }
        self.free_count -= entries.len() as u16;

        let head = indices[0];
        let ring_slot = (self.avail_shadow as usize) & (N - 1);
        self.avail.ring[ring_slot] = head;

        // Ensure descriptor table and avail.ring writes are visible before advancing avail.idx.
        fence(Ordering::SeqCst);
        self.avail_shadow = self.avail_shadow.wrapping_add(1);
        self.avail.idx.store(self.avail_shadow, Ordering::Release);
        fence(Ordering::SeqCst);

        Ok(head)
    }

    /// Polls the Device Used Ring once. If a chain completed, reclaims every descriptor in that
    /// chain and returns [`UsedCompletion`].
    pub fn pop_used(&mut self) -> Option<UsedCompletion> {
        let device_idx = self.used.idx.load(Ordering::Acquire);
        if device_idx == self.last_used_idx {
            return None;
        }
        fence(Ordering::SeqCst);

        let slot = (self.last_used_idx as usize) & (N - 1);
        let elem = self.used.ring[slot];
        self.last_used_idx = self.last_used_idx.wrapping_add(1);

        let head = elem.id as u16;
        self.reclaim_chain(head);
        Some(UsedCompletion::new(head, elem.len))
    }

    /// Simulates a hardware device completing `head` with `bytes_written` (for host tests).
    pub fn complete_simulated(&mut self, head: u16, bytes_written: u32) {
        let cur = self.used.idx.load(Ordering::Relaxed);
        let slot = (cur as usize) & (N - 1);
        self.used.ring[slot] = VirtqUsedElem {
            id: u32::from(head),
            len: bytes_written,
        };
        fence(Ordering::SeqCst);
        self.used.idx.store(cur.wrapping_add(1), Ordering::Release);
    }

    fn reclaim_chain(&mut self, head: u16) {
        let mut cursor = head as usize;
        let mut guard = 0;
        while cursor < N && guard < N {
            if !self.allocated[cursor] {
                break;
            }
            let desc = self.desc[cursor];
            self.allocated[cursor] = false;
            self.desc[cursor] = VirtqDesc::ZERO;
            self.free_count += 1;
            if (desc.flags & VIRTQ_DESC_F_NEXT) == 0 {
                break;
            }
            cursor = desc.next as usize;
            guard += 1;
        }
    }
}

impl<const N: usize> Default for SplitVirtqueue<N> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_virtqueue_chains_descriptors_publishes_avail_and_reclaims_on_used() {
        let mut q = SplitVirtqueue::<8>::new();
        assert_eq!(q.capacity(), 8);
        assert_eq!(q.free_descriptors(), 8);

        let head = q
            .push_chain(&[
                DescEntry::device_read(0x4100_0000, 16),
                DescEntry::device_write(0x4100_1000, 512),
                DescEntry::device_write(0x4100_2000, 1),
            ])
            .expect("3-descriptor chain should succeed");
        assert_eq!(head, 0);
        assert_eq!(q.free_descriptors(), 5);
        assert_eq!(q.in_flight_descriptors(), 3);

        let d0 = q.descriptor(0).unwrap();
        assert_eq!(d0.flags, VIRTQ_DESC_F_NEXT);
        assert_eq!(d0.next, 1);
        let d1 = q.descriptor(1).unwrap();
        assert_eq!(d1.flags, VIRTQ_DESC_F_WRITE | VIRTQ_DESC_F_NEXT);
        assert_eq!(d1.next, 2);
        let d2 = q.descriptor(2).unwrap();
        assert_eq!(d2.flags, VIRTQ_DESC_F_WRITE);
        assert_eq!(d2.next, 0);

        assert_eq!(q.pop_used(), None);
        q.complete_simulated(head, 513);
        let done = q.pop_used().expect("completed chain should pop");
        assert_eq!(done, UsedCompletion::new(0, 513));
        assert_eq!(q.free_descriptors(), 8);
        assert_eq!(q.in_flight_descriptors(), 0);
    }

    #[test]
    fn split_virtqueue_rejects_empty_invalid_and_overflowing_chains() {
        let mut q = SplitVirtqueue::<4>::new();
        assert_eq!(q.push_chain(&[]), Err(QueueFault::EmptyChain));
        assert_eq!(
            q.push_chain(&[DescEntry::device_read(0, 64)]),
            Err(QueueFault::InvalidDescriptor)
        );
        assert_eq!(
            q.push_chain(&[DescEntry::device_read(0x1000, 0)]),
            Err(QueueFault::InvalidDescriptor)
        );
        assert_eq!(
            q.push_chain(&[
                DescEntry::device_read(0x1000, 16),
                DescEntry::device_read(0x2000, 16),
                DescEntry::device_read(0x3000, 16),
                DescEntry::device_read(0x4000, 16),
                DescEntry::device_read(0x5000, 16),
            ]),
            Err(QueueFault::RingFull {
                needed: 5,
                available: 4
            })
        );
    }
}
