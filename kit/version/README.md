# pigeon-kit-version

Versions, requirements, components, changelogs and pins, with a smoke test
(`tests/versions.rs`). Errors are `Problems` (`version.invalid`, `version.requirement`,
`version.changelog`, `version.unknown`, `declare.name`, `declare.serves`), each located at its
field.

- `Version { major, minor, patch }`, `Version::parse`, `compatible`, `caret`; `version!()`
  gives the calling crate's version as a `const`.
- `Requirement` (Cargo's grammar: `=1.2.3`, `^1.2`, `~1.2`, `*`, bare as `^`), `parse`,
  `matches`, `floor`; serialized as its text.
- `Component { name, kind, version, serves, changelog }`, `Entry`, `Kind`; `select`, `work`,
  `problems`.
- `Changelog::parse(file, text)` reads a crate's `CHANGELOG.toml`; `problems(name, version)`
  applies the rules (top entry equals the version; breaking entries move MAJOR, MINOR below 1.0,
  and name their migration).
- `pin_problems`, `pin_status` (`PinStatus`, `PinState`), `upgrade` (`UpgradeStep`).

## Notes

- `Component::problems` and `pin_problems` answer `Problems`; `PinStatus.note` stays text for
  people.

## Deferred

- Pre-release and build parts (not used by pigeon).
