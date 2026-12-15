//! Process-local deadlock detection for mutexes and semaphores.
//! Need represents outstanding requests, not a declared maximum demand.

use alloc::{collections::{BTreeMap, BTreeSet}, vec, vec::Vec};

/// Error returned when a request would leave no safe completion sequence.
pub(crate) const DEADLOCK: isize = -0xDEAD;

/// Resource state for one class of synchronization objects.
#[derive(Default)]
pub(crate) struct ResourceState {
    available: Vec<usize>,
    allocation: BTreeMap<(usize, usize), usize>,
    need: BTreeMap<usize, usize>,
}

impl ResourceState {
    /// Register a new resource and its initial available count.
    pub(crate) fn register(&mut self, id: usize, count: usize) {
        if self.available.len() <= id {
            self.available.resize(id + 1, 0);
        }
        self.available[id] = count;
        self.allocation.retain(|&(_, resource), _| resource != id);
        self.need.retain(|_, resource| *resource != id);
    }

    /// Simulate the current outstanding requests including a proposed request.
    /// Each pending request is for one unit of one resource.
    pub(crate) fn is_safe(&self, tid: usize, id: usize) -> bool {
        let mut need = self.need.clone();
        need.insert(tid, id);
        let mut threads = BTreeSet::new();
        threads.extend(self.allocation.keys().map(|&(t, _)| t));
        threads.extend(need.keys().copied());
        let threads: Vec<usize> = threads.into_iter().collect();
        let mut work = self.available.clone();
        let mut finish = vec![false; threads.len()];
        loop {
            let mut progress = false;
            for (i, &t) in threads.iter().enumerate() {
                if finish[i] {
                    continue;
                }
                if let Some(&r) = need.get(&t) {
                    if work[r] == 0 {
                        continue;
                    }
                }
                // Pretend this thread completes and returns its held units.
                // Its pending unit is borrowed and returned, so Work only
                // increases by the units already held (Allocation).
                for (r, count) in work.iter_mut().enumerate() {
                    *count += self.allocation.get(&(t, r)).copied().unwrap_or(0);
                }
                finish[i] = true;
                progress = true;
            }
            if finish.iter().all(|&done| done) {
                return true;
            }
            if !progress {
                return false;
            }
        }
    }

    /// Record the actual result of a resource acquisition.
    pub(crate) fn acquired_or_waiting(&mut self, tid: usize, id: usize, acquired: bool) {
        if acquired {
            self.available[id] -= 1;
            *self.allocation.entry((tid, id)).or_insert(0) += 1;
            self.need.remove(&tid);
        } else {
            self.need.insert(tid, id);
        }
    }

    /// Record release or direct handoff to a blocked thread.
    /// A semaphore up may be performed by a thread that did not acquire it.
    pub(crate) fn release(&mut self, tid: usize, id: usize, waking: Option<usize>, mutex: bool) {
        let key = if mutex && !self.allocation.contains_key(&(tid, id)) {
            // Preserve the existing mutex implementation's non-owner unlock
            // semantics: the real lock does not validate its owner.
            self.allocation.keys().find(|&&(_, r)| r == id).copied()
        } else {
            Some((tid, id))
        };
        if let Some(key) = key {
            if let Some(count) = self.allocation.get_mut(&key) {
                *count -= 1;
                if *count == 0 {
                    self.allocation.remove(&key);
                }
            }
        }
        if let Some(next) = waking {
            self.need.remove(&next);
            *self.allocation.entry((next, id)).or_insert(0) += 1;
        } else {
            self.available[id] += 1;
        }
    }

    /// Forget a terminated thread without inventing resource releases.
    /// The existing kernel does not automatically unlock or up on exit.
    pub(crate) fn forget_thread(&mut self, tid: usize) {
        self.need.remove(&tid);
        self.allocation.retain(|&(t, _), _| t != tid);
    }
}

/// Per-process switch and two independent resource graphs.
#[derive(Default)]
pub(crate) struct DeadlockState {
    /// Whether to reject unsafe requests; accounting remains active when off.
    pub(crate) enabled: bool,
    /// Blocking mutex resource state.
    pub(crate) mutex: ResourceState,
    /// Semaphore resource state.
    pub(crate) semaphore: ResourceState,
}
