# pigeon-kit-problem

One shape for every refusal (design.md, "`kit::problem`"). Layer 0; depends on nothing in `kit`.

- `Problem { code, at, message, severity, data, next }`, built with `Problem::error(code, msg)`
  and `.at_path(..)`, `.at_file(..)`, `.at_step(..)`, `.with(key, value)`, `.retry(ms)`,
  `.command(..)`, `.ask_person()`, `.under(prefix)`.
- `Code`: stable and dotted (`options.required`). Agents act on codes; messages may be reworded.
- `Location::{Path, File { path, line, col }, Address, Step}`.
- `Next::{Retry { after_ms }, Propose(Value), Command(String), AskPerson}`.
- `Problems(Vec<Problem>)`: always a list. `has_errors`, `codes`, `has`, `find`, `under`,
  `into_result`, `check`, `to_mcp` (`{"problems": [...]}`); `fail(code, msg)` for `?`.
- `codes::*`: the families `kit` owns (`options`, `policy`, `approval`, `federation`,
  `snapshot`, `wire`, `env`, `host`, `routes`, `console`, `declare`, `version`, `address`,
  `change`, `fixtures`), with `codes::all()` and `codes::is_kit_code`.

`Display` is the CLI form:

```text
error[options.required]: pick at least one tool
  --> .pigeon/site.toml:4:1
  = next: run `pigeon space set site tools=read`
```

## Deviations

- `Next::Propose` holds a JSON value (a list of `kit::change::Subject`s), not typed subjects:
  `Subject` lives in `kit/change`, which depends on this crate. `pigeon_kit_change::propose`
  builds one and `pigeon_kit_change::proposed` reads it back.
- `Location::Address` holds the address's text form for the same reason; build it with
  `pigeon_kit_address::Address::location()`.

## Deferred

- An HTTP status per family for the wire (the host's choice; P2/stand-up).
- `xtask check` of every code in a crate's fixtures being declared (needs capability crates).
