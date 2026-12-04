# pigeon-models-openai

OpenAI as a model provider: Messages turns translated to Chat Completions or Responses requests.

Component `models.openai`, layer 2 (Provider). Ported from the platform's model gateway
(`openai.rs`): system text, tools, tool choices, effort, images (noted, not sent), tool results
and stop sequences translated, and the Responses API used when the model's row says so.

Tools: `request` (read).

## Deferred

- The key check against the provider and the calls themselves: the host's.
