//! `buckets.read` says what hydrate would do with a zip from its directory alone
//! (`buckets.read::verdict::hydrate`), with hydrate's constants kept there (a job is never a
//! dependency, so it cannot call hydrate). These checks keep the two from drifting apart:
//! a change to a constant here fails until buckets.read's is changed with it.

use pigeon_buckets_hydrate::{ARCHIVE_SCRATCH, MEMBERS_MAX, SINGLE_MAX};

#[test]
fn buckets_read_holds_hydrate_s_own_zip_constants() {
    assert_eq!(pigeon_buckets_read::SINGLE_MAX, SINGLE_MAX);
    assert_eq!(pigeon_buckets_read::ARCHIVE_SCRATCH, ARCHIVE_SCRATCH);
    assert_eq!(pigeon_buckets_read::MEMBERS_MAX, MEMBERS_MAX);
}
