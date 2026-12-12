# pigeon-kit-machine

Jobs that ask their host for effects, and pure tools (design.md, "Two shapes" and
"`kit::machine::Snapshot`"). Layer 0.

- `trait Machine { type Effect; type Outcome; type Receipt; const SNAPSHOT_SCHEMA; const
  RESUMES: SchemaRange; const FORMERLY (default none); fn declaration(); fn step(&mut self, &Env, Option<Outcome>) ->
  Step<Effect, Receipt>; fn save(&self) -> Value; fn load(Value) -> Result<Self, Problems>;
  fn migrate(Snapshot) -> Result<Snapshot, Problems> }`.
- `Step::{Do(Vec<E>), Wait, Done(R)}`, `map`. `SchemaRange { from, to }` (`new`, `only`,
  `NONE`, `contains`).
- `Run<M>`: `start(machine, run, &Env)`, `step(&Env, outcome)` → `Step<Keyed<Effect>, _>`,
  `snapshot()`, `resume(Snapshot)`. Each effect carries an `EffectKey { component, run, step,
  index }` (written `email.import/run-1/3.0`); a resumed run asked `step(None)` while its last
  effects are pending asks again under the same keys. The run keeps the latest `now_ms` it has
  seen and passes the later of that and the host's to the machine.
- `Snapshot { component, version, schema, run, step, pending, at_ms, state, digest }`: `new`,
  `with_run`, `sealed`, `computed`, `verify` (`snapshot.corrupt`), `state_as`. The digest is
  `kit::change`'s, kind `snapshot`, over every other field.
- `migrate_chain::<M>(snapshot)`: digest, component (`snapshot.component`; one of
  `M::FORMERLY`, a renamed component's former name, is taken as its own and sealed again), schema
  (`snapshot.schema`), then one `migrate` per schema (`snapshot.no_migration` by default).
- `decide_resume(&snapshot, pin, &[Offered], now_ms, max_idle_ms) -> Resume::{On { version,
  migrate }, Drain { version }, Corrupt, Idle, Stranded}`, the design's flowchart. `Offered {
  version, schema, resumes }`, `Offered::of::<M>()`.
- `Common::{Approve(Subject), Call { to, args }, Checkpoint, Sleep { ms }, Progress(Progress)}`
  (`{"effect": …}` on the wire, `kind()`), and `Reply::{Approved { digest }, Declined {
  problems }, Answered { value }, Failed { problems }, Done}` (`{"reply": …}`).
- `trait Pure { fn declaration(); fn call(&Env, tool, &Value) -> Result<Value, Problems> }`,
  with `unknown_tool`, `args::<T>` (`wire.bad_request`) and `output`.

`fixtures/copy-0.2.0.snap` is a golden snapshot; its digest was checked independently.

## Deviations

- `Snapshot.state` is a JSON `Value` rather than `Vec<u8>`: the canonical encoding is applied
  when digesting, and `.snap` fixtures stay readable. `run`, `step` and `pending` are added so
  effect keys survive a resume.
- `declaration()` returns `Declaration` by value (as every capability crate's does), not
  `&'static`.
- `snapshot`/`resume` on the design's trait are `save`/`load` of the state; `Run` builds and
  checks the snapshot around them, so a machine cannot forget the digest or its keys.
- `Pure::tools()` is left out: tools are in the declaration.

## Deferred

- Leaving `sensitive` option values out of a state automatically (P1, with `options` in
  machines; today each machine's `save` is responsible).
- `xtask check` refusing a `SNAPSHOT_SCHEMA` bump without a `migrate` step and fixture (needs
  the first machine, P5).
