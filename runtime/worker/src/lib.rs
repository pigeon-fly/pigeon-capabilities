//! The Worker every space runs. It reads the space's record and settings as data, never
//! compiled in, and is released once per version. Its code comes in H3 (docs/plan.md, "H: hosts
//! as data").
#![forbid(unsafe_code)]
