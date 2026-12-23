//! Runs stepped together in one alarm (plan.md T4): what they share, and the ports counted.
//!
//! - **Memory.** A Worker isolate has 128 MB. The runs of an alarm hold their objects in the
//!   isolate's scratch (by run), so before a `stage` (of an object or a member), an `open` of
//!   a zip not held, or a `put` of an object of [`SINGLE_MAX`](super::SINGLE_MAX) or more, a
//!   run asks [`Together::admit`] for the bytes it will hold: a smaller object its listed
//!   size, a larger one two of its parts (`2 ×` [`part_size`](super::part_size) its size,
//!   16 MiB for the 8 MiB parts of objects up to about 84 GB: a part read while the one
//!   before it is uploaded, plan.md T3 and V2). It waits while what the isolate holds
//!   (every run's objects and zips, and the bytes admitted to effects in flight) and its own
//!   would pass [`MEMORY_BUDGET`], unless nothing else is held (a lone object over the
//!   budget goes on alone), or every run of the alarm waits (then one goes on: runs never
//!   wait on each other forever). What a run held of objects no longer in hand is let go of
//!   after each step, before it asks, so a run never waits on itself. Each object of a run's
//!   window (plan.md V1) is admitted on its own: an effect under way counts as one that may
//!   go on ([`Together::aboard`]), and a run waiting only on its window's effects as one that
//!   waits ([`Together::park`]), so "every run waits" is every run and every effect.
//! - **Large objects** (0.13.2). An object of a chunk or more is staged and put by at most
//!   [`LARGE_AT_ONCE`] effects of an alarm at a time, whatever the memory budget says
//!   ([`Together::take_large`]): its bytes cross between JavaScript and WebAssembly and are
//!   hashed twice, so it holds more of the isolate than its two parts, and two such objects at
//!   once (0.12.2, within 64 MiB) still lost the isolate live. Smaller objects go on beside it.
//! - **Subrequests.** Cloudflare allows a Worker invocation (an alarm) about 1000
//!   subrequests: every `fetch` to the source and every call to an R2 binding counts. The
//!   alarm counts them as they are made ([`Counted`] around the state bucket, the content
//!   bucket and the source) and estimates each batch before it starts
//!   ([`super::Host::subrequests_of`]); a run starts no batch that would take the alarm past
//!   [`SLICE_SUBREQUESTS`] (what is in flight counted too), leaving the rest for keeping
//!   each run's record and snapshot. A batch that alone is larger than that (an object of
//!   several GB in parts) is started only as the alarm's first; the run is then stepped alone
//!   in the next alarm, and the alarm after that steps the others without it (0.13.3). An object needing more than about 1000 by itself fails as it did
//!   before shards; `skip_over` leaves such objects out.
//! - **Effects and time.** The slice's effect batches ([`super::SLICE_EFFECTS`]; each effect
//!   of a window counts as one) are shared, and each run stops at the same deadline.
//!
//! The runs are futures awaited together on one thread: nothing here is held across an
//! `await` (every `RefCell` borrow ends before one), and the scratch is keyed by run.

use std::cell::{Cell, RefCell};
use std::future::poll_fn;
use std::task::{Poll, Waker};

use pigeon_content::Head;

use super::ports::{Content, Fetch, Imported, Objects};
use crate::store::{Got, Listed, Store};

/// The most bytes the runs of an alarm hold in the isolate at once: 64 MiB, a large object
/// counted as two chunks ([`super::Host::memory_of`]); of those, at most [`LARGE_AT_ONCE`] at
/// a time.
pub const MEMORY_BUDGET: u64 = 64 << 20;
/// How many effects of an alarm stage or put an object of a chunk or more at once (0.13.2).
pub const LARGE_AT_ONCE: u32 = 1;
/// The same for a run reading an imported bucket (plan.md S2): two, since only the hash's
/// read holds the isolate's memory (the write is piped).
pub const R2_LARGE_AT_ONCE: u32 = 2;
/// The subrequests past which no run of an alarm starts another batch: under Cloudflare's
/// 1000 an invocation, with room for each run's record and the sharded runs' sums.
pub const SLICE_SUBREQUESTS: u32 = 800;
/// The most runs an alarm steps together: as many as a run's shards.
pub const AT_ONCE: usize = pigeon_buckets_hydrate::MAX_SHARDS as usize;

/// What the runs of one alarm share.
#[derive(Default)]
pub struct Together {
    /// Subrequests made so far.
    pub sent: Cell<u32>,
    /// Subrequests estimated for batches in flight.
    planned: Cell<u32>,
    /// Whether any batch was started.
    started: Cell<bool>,
    /// Bytes admitted to effects in flight.
    reserved: Cell<u64>,
    /// Runs in their slice, and how many of them wait to hold more.
    pub active: Cell<usize>,
    waiting: Cell<usize>,
    wakers: RefCell<Vec<Waker>>,
    /// Effect batches left.
    pub effects: Cell<usize>,
    /// The most bytes held and admitted at once (for tests).
    pub peak: Cell<u64>,
    /// Whether an admission went past the budget only because every run waited (for tests).
    pub forced: Cell<bool>,
    /// Effects staging or putting a large object now, and the most at once (for tests).
    large: Cell<u32>,
    pub large_peak: Cell<u32>,
}

impl Together {
    /// Runs stepped together, `effects` batches between them.
    pub fn new(runs: usize, effects: usize) -> Together {
        let t = Together::default();
        t.active.set(runs);
        t.effects.set(effects);
        t
    }

    fn wake(&self) {
        let wakers = std::mem::take(&mut *self.wakers.borrow_mut());
        for w in wakers {
            w.wake();
        }
    }

    /// Whether a batch estimated at `est` subrequests may start under `limit`: it is the
    /// alarm's first, or it fits with what was sent and what is in flight. Counted in flight
    /// when it may.
    pub fn room(&self, est: u32, limit: u32) -> bool {
        let after = self
            .sent
            .get()
            .saturating_add(self.planned.get())
            .saturating_add(est);
        if self.started.get() && after > limit {
            return false;
        }
        self.started.set(true);
        self.planned.set(self.planned.get().saturating_add(est));
        true
    }

    /// A batch estimated at `est` is done: what it sent is counted already.
    pub fn sent_for(&self, est: u32) {
        self.planned.set(self.planned.get().saturating_sub(est));
    }

    /// Waits until `need` more bytes may be held (see the module's docs), then holds them
    /// until [`Together::release`]. `held` answers what the run holds and what the others do;
    /// `late` whether the slice's time is up. False, holding nothing, when the time is up first.
    pub async fn admit(
        &self,
        need: u64,
        budget: u64,
        held: impl Fn() -> (u64, u64),
        late: impl Fn() -> bool,
    ) -> bool {
        let mut counted = false;
        let admitted = poll_fn(|cx| {
            let (own, others) = held();
            let others = others.saturating_add(self.reserved.get());
            let total = others.saturating_add(own).saturating_add(need);
            let all_wait = self.waiting.get() + usize::from(!counted) >= self.active.get();
            if others == 0 || total <= budget || all_wait {
                if total > budget && others > 0 {
                    self.forced.set(true);
                }
                self.reserved.set(self.reserved.get().saturating_add(need));
                self.peak.set(self.peak.get().max(total));
                return Poll::Ready(true);
            }
            if late() {
                return Poll::Ready(false);
            }
            if !counted {
                counted = true;
                self.waiting.set(self.waiting.get() + 1);
            }
            self.wakers.borrow_mut().push(cx.waker().clone());
            Poll::Pending
        })
        .await;
        if counted {
            self.waiting.set(self.waiting.get().saturating_sub(1));
        }
        admitted
    }

    /// Waits until fewer than `most` effects stage or put a large object, then counts this
    /// one among them until [`Together::drop_large`]. As [`Together::admit`], it is counted
    /// waiting meanwhile, so when every run and effect waits one goes on; false, counting
    /// nothing, when the slice's time (`late`) is up first.
    pub async fn take_large(&self, most: u32, late: impl Fn() -> bool) -> bool {
        let mut counted = false;
        let taken = poll_fn(|cx| {
            let all_wait = self.waiting.get() + usize::from(!counted) >= self.active.get();
            if self.large.get() < most.max(1) || all_wait {
                self.large.set(self.large.get() + 1);
                self.large_peak
                    .set(self.large_peak.get().max(self.large.get()));
                return Poll::Ready(true);
            }
            if late() {
                return Poll::Ready(false);
            }
            if !counted {
                counted = true;
                self.waiting.set(self.waiting.get() + 1);
            }
            self.wakers.borrow_mut().push(cx.waker().clone());
            Poll::Pending
        })
        .await;
        if counted {
            self.waiting.set(self.waiting.get().saturating_sub(1));
        }
        taken
    }

    /// A large object's effect ended: the next may start.
    pub fn drop_large(&self) {
        self.large.set(self.large.get().saturating_sub(1));
        self.wake();
    }

    /// Lets go of `need` bytes admitted, and lets the waiting runs look again.
    pub fn release(&self, need: u64) {
        self.reserved.set(self.reserved.get().saturating_sub(need));
        self.wake();
    }

    /// What the runs hold now, as measured after an effect.
    pub fn observe(&self, held: u64) {
        self.peak.set(
            self.peak
                .get()
                .max(held.saturating_add(self.reserved.get())),
        );
    }

    /// A run's slice ended: the others no longer wait on it.
    pub fn leave(&self) {
        self.active.set(self.active.get().saturating_sub(1));
        self.wake();
    }

    /// An effect of a run's window (plan.md V1) starts: counted among those that may go on
    /// (and let go of memory) until it ends, as a run in its slice is.
    pub fn aboard(&self) -> Aboard<'_> {
        self.active.set(self.active.get() + 1);
        Aboard(self)
    }

    /// A run waits only on its window's effects: counted waiting, as one waiting for memory
    /// is, so that when every run and effect waits, one goes on.
    pub fn park(&self) {
        self.waiting.set(self.waiting.get() + 1);
        self.wake();
    }

    /// The run goes on.
    pub fn unpark(&self) {
        self.waiting.set(self.waiting.get().saturating_sub(1));
    }
}

/// An effect of a window under way ([`Together::aboard`]), until it is dropped.
pub struct Aboard<'t>(&'t Together);

impl Drop for Aboard<'_> {
    fn drop(&mut self) {
        let t = self.0;
        t.active.set(t.active.get().saturating_sub(1));
        t.wake();
    }
}

/// A port whose calls are counted as subrequests.
pub struct Counted<'a, T> {
    pub inner: &'a T,
    pub sent: &'a Cell<u32>,
}

impl<'a, T> Counted<'a, T> {
    pub fn new(inner: &'a T, sent: &'a Cell<u32>) -> Self {
        Counted { inner, sent }
    }

    fn one(&self) {
        self.sent.set(self.sent.get().saturating_add(1));
    }
}

impl<T: Fetch> Fetch for Counted<'_, T> {
    async fn send(&self, req: &pigeon_buckets_s3::Request) -> Result<(u16, Vec<u8>), String> {
        self.one();
        self.inner.send(req).await
    }

    async fn send_with_retry(
        &self,
        req: &pigeon_buckets_s3::Request,
    ) -> Result<(u16, Vec<u8>, Option<String>), String> {
        self.one();
        self.inner.send_with_retry(req).await
    }

    async fn pause(&self, ms: u64) {
        self.inner.pause(ms).await;
    }
}

impl<T: Content> Content for Counted<'_, T> {
    async fn head(&self, key: &str) -> Result<Option<Head>, String> {
        self.one();
        self.inner.head(key).await
    }

    async fn get(&self, key: &str) -> Result<Option<Vec<u8>>, String> {
        self.one();
        self.inner.get(key).await
    }

    async fn read(&self, key: &str, offset: u64, length: u64) -> Result<Vec<u8>, String> {
        self.one();
        self.inner.read(key, offset, length).await
    }

    async fn create(
        &self,
        key: &str,
        bytes: Vec<u8>,
        content_type: &str,
        sha256: Option<&str>,
        blake3: Option<&str>,
    ) -> Result<bool, String> {
        self.one();
        self.inner
            .create(key, bytes, content_type, sha256, blake3)
            .await
    }

    async fn put(&self, key: &str, bytes: Vec<u8>, content_type: &str) -> Result<(), String> {
        self.one();
        self.inner.put(key, bytes, content_type).await
    }

    async fn delete(&self, key: &str) -> Result<(), String> {
        self.one();
        self.inner.delete(key).await
    }

    async fn start_multipart(
        &self,
        key: &str,
        content_type: &str,
        sha256: Option<&str>,
        blake3: Option<&str>,
    ) -> Result<String, String> {
        self.one();
        self.inner
            .start_multipart(key, content_type, sha256, blake3)
            .await
    }

    async fn upload_part(
        &self,
        key: &str,
        upload: &str,
        number: u16,
        bytes: Vec<u8>,
    ) -> Result<String, String> {
        self.one();
        self.inner.upload_part(key, upload, number, bytes).await
    }

    async fn complete_multipart(
        &self,
        key: &str,
        upload: &str,
        parts: Vec<(u16, String)>,
    ) -> Result<(), String> {
        self.one();
        self.inner.complete_multipart(key, upload, parts).await
    }

    async fn abort_multipart(&self, key: &str, upload: &str) -> Result<(), String> {
        self.one();
        self.inner.abort_multipart(key, upload).await
    }
}

impl<T: Imported> Imported for Counted<'_, T> {
    fn has(&self, bucket: &str) -> bool {
        self.inner.has(bucket)
    }

    async fn list(
        &self,
        bucket: &str,
        prefix: &str,
        after: Option<&str>,
        cursor: Option<&str>,
        max: u32,
    ) -> Result<(Vec<pigeon_buckets::Object>, Option<String>), String> {
        self.one();
        self.inner.list(bucket, prefix, after, cursor, max).await
    }

    async fn read(
        &self,
        bucket: &str,
        key: &str,
        etag: Option<&str>,
        offset: u64,
        length: u64,
    ) -> Result<Option<(Vec<u8>, String)>, String> {
        self.one();
        self.inner.read(bucket, key, etag, offset, length).await
    }

    async fn copy(
        &self,
        bucket: &str,
        key: &str,
        etag: &str,
        to: &str,
        content_type: &str,
        sha256: &str,
        blake3: Option<&str>,
    ) -> Result<bool, String> {
        // A read of the source and a write.
        self.one();
        self.one();
        self.inner
            .copy(bucket, key, etag, to, content_type, sha256, blake3)
            .await
    }

    async fn copy_part(
        &self,
        bucket: &str,
        key: &str,
        etag: &str,
        offset: u64,
        length: u64,
        to: &str,
        upload: &str,
        number: u16,
    ) -> Result<String, String> {
        self.one();
        self.one();
        self.inner
            .copy_part(bucket, key, etag, offset, length, to, upload, number)
            .await
    }
}

impl<T: Objects> Objects for Counted<'_, T> {
    async fn shard(&self, run: &str, path: &str) -> Result<String, String> {
        self.one();
        self.inner.shard(run, path).await
    }

    async fn space(
        &self,
        path: &str,
        body: &serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        self.one();
        self.inner.space(path, body).await
    }
}

impl<T: Store> Store for Counted<'_, T> {
    async fn get(&self, key: &str) -> Result<Option<Got>, String> {
        self.one();
        self.inner.get(key).await
    }

    async fn has(&self, key: &str) -> Result<bool, String> {
        self.one();
        self.inner.has(key).await
    }

    async fn put(
        &self,
        key: &str,
        bytes: Vec<u8>,
        content_type: &str,
        cache_control: Option<&str>,
    ) -> Result<(), String> {
        self.one();
        self.inner
            .put(key, bytes, content_type, cache_control)
            .await
    }

    async fn put_if(&self, key: &str, bytes: Vec<u8>, etag: &str) -> Result<bool, String> {
        self.one();
        self.inner.put_if(key, bytes, etag).await
    }

    async fn delete(&self, key: &str) -> Result<(), String> {
        self.one();
        self.inner.delete(key).await
    }

    async fn list(&self, prefix: &str) -> Result<Vec<Listed>, String> {
        self.one();
        self.inner.list(prefix).await
    }

    async fn count(&self, prefix: &str, cap: usize) -> Result<(usize, bool), String> {
        self.one();
        self.inner.count(prefix, cap).await
    }

    fn ops(&self) -> usize {
        self.inner.ops()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::future::Future as _;

    use super::*;

    #[test]
    fn room_is_counted_in_flight_and_the_first_batch_always_goes() {
        let t = Together::new(2, 10);
        assert!(t.room(900, 800), "the alarm's first batch goes alone");
        assert!(!t.room(1, 800));
        t.sent.set(900);
        t.sent_for(900);
        assert!(!t.room(1, 800));
        let t = Together::new(2, 10);
        assert!(t.room(400, 800) && t.room(400, 800) && !t.room(1, 800));
    }

    #[test]
    fn a_lone_object_over_the_budget_goes_and_one_over_it_waits_until_released() {
        let t = Together::new(2, 10);
        let held = Cell::new((0u64, 0u64));
        let never = || false;
        assert!(pollster::block_on(t.admit(100, 50, || held.get(), never)));
        // Another run, with 100 admitted for the first: it waits, until released.
        let mut f = std::pin::pin!(t.admit(10, 50, || held.get(), never));
        let waker = Waker::noop();
        let mut cx = std::task::Context::from_waker(waker);
        assert!(f.as_mut().poll(&mut cx).is_pending());
        t.release(100);
        assert_eq!(f.as_mut().poll(&mut cx), Poll::Ready(true));
        assert!(!t.forced.get());
        assert_eq!(t.peak.get(), 100);
    }

    #[test]
    fn a_second_large_object_waits_for_the_first() {
        let t = Together::new(2, 10);
        let never = || false;
        assert!(pollster::block_on(t.take_large(1, never)));
        let mut f = std::pin::pin!(t.take_large(1, never));
        let waker = Waker::noop();
        let mut cx = std::task::Context::from_waker(waker);
        assert!(f.as_mut().poll(&mut cx).is_pending());
        t.drop_large();
        assert_eq!(f.as_mut().poll(&mut cx), Poll::Ready(true));
        assert_eq!(t.large_peak.get(), 1);
        // Its slice's time up first: it goes without counting.
        let t = Together::new(2, 10);
        assert!(pollster::block_on(t.take_large(1, never)));
        assert!(!pollster::block_on(t.take_large(1, || true)));
    }

    #[test]
    fn when_every_run_waits_one_goes_on() {
        let t = Together::new(1, 10);
        // Others hold 60 (a zip each of runs that ended their slice), the budget is 64.
        assert!(pollster::block_on(t.admit(10, 64, || (0, 60), || false)));
        assert!(t.forced.get());
    }
}
