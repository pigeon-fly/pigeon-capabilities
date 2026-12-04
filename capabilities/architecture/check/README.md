# pigeon-architecture-check

Findings about the platform model that the drawing would show missing or misplaced: outside
services with no place, no caller or an unknown path, Workers nothing reaches, tool calls no
Worker hosts, and routes with no or an unknown declared kind.

Component `architecture.check`, layer 2 (Part). Ported from the platform's architecture
capability (`check.rs`), on `architecture.scan`'s model.

Tools (read): `check` (with `strict`, each finding is an `architecture.check.findings`
problem carrying its rule and subject).
