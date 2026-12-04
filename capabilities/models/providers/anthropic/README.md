# pigeon-models-anthropic

Anthropic as a model provider: Messages requests shaped for the model they name.

Component `models.anthropic`, layer 2 (Provider). Ported from the platform's model gateway
(`anthropic.rs`): tool choices a model refuses become `auto` or are left out, `max_tokens` is
cut to the model's largest output, and assistant messages never end in thinking.

Tools: `request` (read).

## Deferred

- The key check against the provider and the calls themselves: the host's.
