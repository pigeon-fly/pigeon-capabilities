//! `ios`: the iOS app template (docs/apps.md). The app itself is SwiftUI, in `app/`; its CI is
//! in `ci/`. This crate decides the only files that differ between two spaces' apps:
//!
//! - [`render()`]: the settings, the project's names and ids, the icon and the accent, written
//!   over `app/` on the Mac that builds it.
//! - [`check_icon`]: what the App Store asks of the icon.
//!
//! Pure: the icon comes in as bytes, the files go out as data.
#![forbid(unsafe_code)]

pub mod codes;
pub mod icon;
pub mod render;

pub use icon::check_icon;
pub use render::{AppBuild, File, render};

use pigeon_kit::declare::code;
use pigeon_kit::{Declaration, Placement};

/// What `ios` is. It has no tools: `apps.publish` calls it, and an icon is not JSON.
pub fn declaration() -> Declaration {
    let mut d = Declaration::new(
        "ios",
        "The iOS app template: the SwiftUI shell, its CI, and the files that make it one space's app.",
        pigeon_kit::version!(),
    )
    .placement(Placement::Inline);
    for (c, summary) in codes::ALL {
        d = d.problem(code(c.clone()).summary(*summary));
    }
    d
}

#[cfg(test)]
mod tests {
    #[test]
    fn its_declaration_checks() {
        let problems = pigeon_kit::declare::check(&super::declaration());
        assert!(problems.is_empty(), "{problems}");
    }
}
