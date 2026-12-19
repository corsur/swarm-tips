//! Non-blocking `3 + 1` priority slot pool for Phase 3 `execute_code`.
//!
//! Enforces the `mcp_code_mode_plan.md` Phase 3 bulkhead invariant:
//! - `3` shared execution slots available to all authenticated tiers
//!   (`SessionVerified`, `WalletVerified`, `Reputable`).
//! - `1` reserved priority slot exclusively accessible when
//!   `priority_eligible == true` (`WalletVerified` / `Reputable`).
//! - Strictly non-blocking (`try_acquire` only): never queues behind full slots,
//!   ensuring a `SessionVerified` flood can saturate the `3` shared slots without
//!   starving `WalletVerified` / `Reputable` callers.

use std::sync::Arc;

use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// Default number of shared slots accessible to `SessionVerified`, `WalletVerified`, and `Reputable`.
pub const DEFAULT_SHARED_SLOTS: usize = 3;

/// Default number of reserved priority slots accessible exclusively to `WalletVerified` / `Reputable`.
pub const DEFAULT_RESERVED_PRIORITY_SLOTS: usize = 1;

/// Which sub-pool granted a [`SlotPermit`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotLane {
    Shared,
    ReservedPriority,
}

/// RAII permit holding one execution slot inside [`PrioritySlotPool`].
/// Dropping the permit immediately returns it to its originating lane.
#[derive(Debug)]
pub struct SlotPermit {
    _permit: OwnedSemaphorePermit,
    lane: SlotLane,
}

impl SlotPermit {
    /// Returns whether this permit came from the shared lane or the reserved priority lane.
    pub fn lane(&self) -> SlotLane {
        self.lane
    }
}

/// Non-blocking `shared + reserved_priority` slot pool (`3 + 1` by default).
#[derive(Debug, Clone)]
pub struct PrioritySlotPool {
    shared: Arc<Semaphore>,
    reserved_priority: Arc<Semaphore>,
    shared_capacity: usize,
    reserved_capacity: usize,
}

impl Default for PrioritySlotPool {
    fn default() -> Self {
        Self::default_three_plus_one()
    }
}

impl PrioritySlotPool {
    /// Construct the canonical Phase 3 `3 + 1` priority slot pool (`3` shared + `1` reserved priority).
    pub fn default_three_plus_one() -> Self {
        Self::new(DEFAULT_SHARED_SLOTS, DEFAULT_RESERVED_PRIORITY_SLOTS)
    }

    /// Construct a priority slot pool with explicit lane capacities.
    pub fn new(shared_slots: usize, reserved_priority_slots: usize) -> Self {
        Self {
            shared: Arc::new(Semaphore::new(shared_slots)),
            reserved_priority: Arc::new(Semaphore::new(reserved_priority_slots)),
            shared_capacity: shared_slots,
            reserved_capacity: reserved_priority_slots,
        }
    }

    /// Attempt to acquire an execution slot immediately without blocking.
    ///
    /// - Always prefers a shared slot first (preserving the reserved priority slot
    ///   when shared capacity is available).
    /// - When shared slots are full and `priority_eligible == true`, acquires from
    ///   the reserved priority lane.
    /// - Returns `None` immediately when no eligible slot is available.
    pub fn try_acquire(&self, priority_eligible: bool) -> Option<SlotPermit> {
        if let Ok(permit) = self.shared.clone().try_acquire_owned() {
            return Some(SlotPermit {
                _permit: permit,
                lane: SlotLane::Shared,
            });
        }
        if priority_eligible {
            if let Ok(permit) = self.reserved_priority.clone().try_acquire_owned() {
                return Some(SlotPermit {
                    _permit: permit,
                    lane: SlotLane::ReservedPriority,
                });
            }
        }
        None
    }

    /// Currently free permits in the shared lane.
    pub fn available_shared(&self) -> usize {
        self.shared.available_permits()
    }

    /// Currently free permits in the reserved priority lane.
    pub fn available_reserved_priority(&self) -> usize {
        self.reserved_priority.available_permits()
    }

    /// Total configured slot capacity (`shared + reserved_priority`).
    pub fn capacity(&self) -> usize {
        self.shared_capacity.saturating_add(self.reserved_capacity)
    }

    /// Total slots currently held across both lanes.
    pub fn in_use(&self) -> usize {
        self.capacity()
            .saturating_sub(self.available_shared())
            .saturating_sub(self.available_reserved_priority())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_verified_flood_cannot_starve_priority_slot_and_drops_return_cleanly() {
        let pool = PrioritySlotPool::default_three_plus_one();
        assert_eq!(pool.capacity(), 4);
        assert_eq!(pool.available_shared(), 3);
        assert_eq!(pool.available_reserved_priority(), 1);
        assert_eq!(pool.in_use(), 0);

        // (a) 3 concurrent SessionVerified (non-priority) calls saturate the 3 shared slots.
        let s1 = pool.try_acquire(false).expect("shared slot 1");
        let s2 = pool.try_acquire(false).expect("shared slot 2");
        let s3 = pool.try_acquire(false).expect("shared slot 3");
        assert_eq!(s1.lane(), SlotLane::Shared);
        assert_eq!(s2.lane(), SlotLane::Shared);
        assert_eq!(s3.lane(), SlotLane::Shared);
        assert_eq!(pool.available_shared(), 0);
        assert_eq!(pool.available_reserved_priority(), 1);
        assert_eq!(pool.in_use(), 3);

        // 4th SessionVerified fails fast (None).
        assert!(
            pool.try_acquire(false).is_none(),
            "4th non-priority caller must fail fast when 3 shared slots are saturated"
        );

        // (b) While all 3 shared slots are held by SessionVerified, a WalletVerified/Reputable
        // caller immediately acquires the 4th reserved priority slot.
        let p4 = pool
            .try_acquire(true)
            .expect("priority caller must acquire reserved 4th slot");
        assert_eq!(p4.lane(), SlotLane::ReservedPriority);
        assert_eq!(pool.available_shared(), 0);
        assert_eq!(pool.available_reserved_priority(), 0);
        assert_eq!(pool.in_use(), 4);

        // (c) 5th concurrent call (even priority) fails fast (None).
        assert!(
            pool.try_acquire(true).is_none(),
            "5th concurrent call must fail fast even if priority_eligible"
        );
        assert!(pool.try_acquire(false).is_none());

        // (d) Dropping permits returns them strictly to their exact originating lane.
        drop(p4);
        assert_eq!(pool.available_shared(), 0);
        assert_eq!(pool.available_reserved_priority(), 1);
        assert_eq!(pool.in_use(), 3);

        // Non-priority still cannot take the freed reserved priority slot!
        assert!(
            pool.try_acquire(false).is_none(),
            "non-priority caller must never acquire reserved priority lane"
        );
        // Priority can re-acquire the reserved slot.
        let p4_again = pool.try_acquire(true).expect("re-acquire reserved slot");
        assert_eq!(p4_again.lane(), SlotLane::ReservedPriority);

        // Dropping one shared permit frees strictly the shared lane.
        drop(s2);
        assert_eq!(pool.available_shared(), 1);
        assert_eq!(pool.available_reserved_priority(), 0);

        let s_replacement = pool.try_acquire(false).expect("freed shared slot");
        assert_eq!(s_replacement.lane(), SlotLane::Shared);

        // Drop everything and verify full pool recovery.
        drop(s1);
        drop(s3);
        drop(s_replacement);
        drop(p4_again);
        assert_eq!(pool.available_shared(), 3);
        assert_eq!(pool.available_reserved_priority(), 1);
        assert_eq!(pool.in_use(), 0);
    }

    #[test]
    fn priority_caller_prefers_shared_lane_before_consuming_reserved_slot() {
        let pool = PrioritySlotPool::default_three_plus_one();

        let p1 = pool.try_acquire(true).expect("p1");
        let p2 = pool.try_acquire(true).expect("p2");
        let p3 = pool.try_acquire(true).expect("p3");
        assert_eq!(p1.lane(), SlotLane::Shared);
        assert_eq!(p2.lane(), SlotLane::Shared);
        assert_eq!(p3.lane(), SlotLane::Shared);
        assert_eq!(pool.available_shared(), 0);
        assert_eq!(pool.available_reserved_priority(), 1);

        let p4 = pool.try_acquire(true).expect("p4");
        assert_eq!(p4.lane(), SlotLane::ReservedPriority);
        assert_eq!(pool.in_use(), 4);
    }
}
