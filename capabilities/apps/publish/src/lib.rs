//! Releases a space's own iOS app: its signing identity and each release, as approved writes.
#![forbid(unsafe_code)]

use pigeon_kit::Declaration;

/// What `apps.publish` is: its tools, writes, options and problems.
pub fn declaration() -> Declaration {
    Declaration::new("apps.publish", "Releases a space's own iOS app: its signing identity and each release, as approved writes.", pigeon_kit::version!())
}

#[cfg(test)]
mod tests {
    #[test]
    fn its_declaration_checks() {
        let problems = pigeon_kit::declare::check(&super::declaration());
        assert!(problems.is_empty(), "{problems}");
    }
}
