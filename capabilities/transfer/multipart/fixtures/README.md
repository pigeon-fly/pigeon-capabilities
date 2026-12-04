Tool fixtures for `transfer.multipart` (`fixtures/tools/*.toml`): a plan and its refusals,
each start decision of the slot, the completion's answers (an error inside a 200 included),
and reconciliation. The part chain itself is tested with real 16 MiB parts in
`tests/multipart.rs` (in order across a resume, parts ahead, the last part's digest).
