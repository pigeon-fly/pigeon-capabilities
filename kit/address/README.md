# pigeon-kit-address

Every call names a space (design.md, "Federation"). Layer 0.

- `Address { space: SpaceRef, capability, tool }`: `Address::new(space, capability, tool)`,
  `Address::parse`, `tool_ref`, `problems`, `location`.
- `SpaceRef { platform: Option<String>, id }`: `local(id)`, `remote(platform, id)`, `is_local`.
- `ToolRef { capability, tool }`: a tool with no space (`email.import.runs`), as console sources
  and policy rules name tools; `in_space(space)`.
- `valid_space_id`, `valid_platform`, `valid_component`, `valid_tool`.

## Text form (chosen here)

```text
home-a:email.import.runs                              space:capability.tool
tenant-a@platform-b.example.test:email.import.runs    space@platform:capability.tool
email.import.runs                                     ToolRef
```

The space is before the first `:`, `@` splits off the platform, and the tool is after the last
`.`. On the wire an `Address` is a struct (fields can be added); `as_text` serializes it as text
where that reads better.

## Deferred

- Address patterns (`buckets.import.*`) for grants and policy: P1 (`approvals/grants`).
