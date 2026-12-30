# Cache-Friendly Message Structure In OpenBitFun

This document owns the model-visible request ordering and the rules for keeping
that prefix stable. Session cache identity, persistence, cloning, invalidation,
and observability are owned by
[`model-request-cache-reuse.md`](model-request-cache-reuse.md); changes should
update the owning document instead of duplicating the same contract in both.

This note explains the cache-friendly request shape OpenBitFun tries to preserve
for long-running agent sessions, where each layer is stored, and which kinds
of changes tend to preserve or break provider-side prefix cache reuse.

The implementation is mostly in `src/crates/assembly/core/src/agentic/`.

## Request Shape

OpenBitFun's model requests are intentionally assembled in a stable order:

1. `system prompt`
2. `tool definitions`
3. `collapsed tool listing` (`deferred_tool_listing`)
4. `PTC tool-calling guide` (`ptc_tool_calling_guide`, when PTC mode is active)
5. `skill listing`
6. `agent listing`
7. `runtime context` (`runtime_context`)
8. `user context` (`user_context`)
9. `conversation history`

Two details matter here:

- `tool definitions` are request-attached provider payload, not a chat message
- `collapsed tool listing`, `PTC tool-calling guide`, `skill listing`,
  `agent listing`, `runtime context`, and `user context` are prepended
  reminders injected immediately before the first non-system conversation
  message (absent layers are omitted without changing the relative order of the
  remaining reminders)
- `tool definitions` are rebuilt every turn and are not restored from a
  dedicated session-level cache artifact; the deferred catalog inside the
  `collapsed tool listing` follows the session's listing baseline snapshot

Relevant code:

- request assembly:
  `src/crates/assembly/core/src/agentic/execution/execution_engine.rs`
- prepended reminder ordering (`PrependedPromptReminders::ordered_reminders`):
  `third_party/agent-sdk/src/crates/runtime/src/engine/prompt.rs`
  (re-exported via `openbitfun_agent_runtime::prompt` in
  `src/crates/execution/agent-runtime/src/lib.rs`)
- tool manifest resolution:
  `src/crates/assembly/core/src/agentic/tools/manifest_resolver.rs`

In practice the model-visible layout looks like this:

```text
system prompt message
tool definitions payload
collapsed tool listing reminder
PTC tool-calling guide reminder   # when PTC mode is active
skill listing reminder
agent listing reminder
runtime context reminder
user context reminder
conversation history messages
```

The reminder order is fixed on purpose:

1. collapsed tool listing (`deferred_tool_listing`)
2. PTC tool-calling guide (`ptc_tool_calling_guide`)
3. skill listing (`skill_listing`)
4. agent listing (`agent_listing`)
5. runtime context (`runtime_context`)
6. user context (`user_context`)

That fixed order is part of the cache strategy.

## Layer By Layer

### 1. System prompt

What it is:

- the agent/mode system prompt template rendered into the first system message

How it is reused:

- cached per session in `SessionPromptCache.system_prompt` (with up to 8
  secondary variant slots in `system_prompt_variants`)
- keyed by `SystemPromptCacheIdentity`

Where it is persisted:

- `prompt_cache.json`

What usually preserves reuse:

- staying on a compatible prompt template / prompt-cache scope
- cloning prompt cache into derived sessions instead of rebuilding from scratch

What usually breaks reuse:

- changing to a different prompt template or incompatible mode
- explicit prompt-cache invalidation
- context compression, which intentionally resets the prompt cache after
  rewriting history

Relevant code:

- cache model:
  `third_party/agent-sdk/src/crates/runtime/src/engine/prompt_cache.rs`
  (re-exported via `openbitfun_agent_runtime::prompt_cache` in
  `src/crates/execution/agent-runtime/src/lib.rs`)
- cache lifecycle:
  `src/crates/assembly/core/src/agentic/session/session_manager.rs`

The old core path `src/crates/assembly/core/src/agentic/session/prompt_cache.rs` is now
a compatibility facade that re-exports the owner types from `openbitfun-agent-runtime`
(which in turn re-exports `obf_agent_runtime::host::prompt_cache`).

### 2. Tool definitions

What it is:

- the callable tool schema payload attached to the provider request

How it is reused:

- not stored in `prompt_cache.json`
- resolved at turn start from the effective tool manifest
- reused within the turn's model rounds, but not persisted as a session cache

Where it is persisted:

- nowhere as a dedicated session cache artifact

What usually preserves reuse:

- keeping the effective tool manifest stable across turns

What usually breaks reuse:

- adding, removing, or materially changing callable tools
- switching to an agent/profile with a different effective tool set

Why this layer is different:

- unlike prompt-visible descriptive listings, callable tools must exist in the
  actual request payload, so new tool availability cannot be represented by a
  reminder alone

### 3. Collapsed tool listing

What it is:

- a prompt-visible reminder with the tool-calling guide, the direct tool names,
  and the deferred tool catalog that `GetToolSpec` / `CallDeferredTool` serve

How it is reused:

- the deferred catalog is part of `TurnSkillAgentSnapshot.deferred_tools` and
  follows the same baseline + diff model as skill/agent listings: the head
  renders the baseline catalog in baseline order, and later additions,
  description changes, and removals (for example an MCP server that connects
  after turn 0 or reconnects with a different tool list) are appended as a
  `# Deferred Tool Listing Update` diff reminder
- deferred tools are invoked through the stable `CallDeferredTool` gateway, so
  catalog changes never touch the tool definitions payload
- the direct tool names follow the current turn's tool definitions, which
  already change the request at the tools layer when they differ
- the reminder is rendered only while the current agent exposes `GetToolSpec`
- ordered before skill/agent listings to keep the reminder prefix stable

Where it is persisted:

- inside the per-turn skill-agent snapshots and the fork baseline override
- snapshots written before deferred tools were tracked have no
  `deferred_tools` field; a session whose baseline lacks it (or lists no
  deferred tools) keeps rendering the current catalog each turn until a
  baseline rebuild adopts a tracked snapshot
- deferred-tool diff reminders reuse the `skill_listing_diff` reminder kind,
  because reminder kinds are persisted and older builds reject unknown kinds

What usually preserves reuse:

- appending deferred-catalog diffs instead of re-rendering the catalog
- catalog reordering alone, which produces no diff

What usually breaks reuse:

- changing the agent's direct tool set, which also changes tool definitions
- a listing baseline rebuild, which re-renders the head from the latest snapshot

### 4. PTC tool-calling guide

What it is:

- the programmatic tool-calling (PTC) SDK/usage reminder generated when PTC
  mode is active for the current turn

How it is reused:

- cached per session in `SessionPromptCache.ptc_tool_calling_guide` (with up to
  8 secondary variant slots in `ptc_tool_calling_guide_variants`)
- keyed by `PtcToolCallingGuideCacheIdentity` (agent name, PTC language,
  image-understanding support, and remote execution connection name)
- omitted when PTC mode is inactive

Where it is persisted:

- `prompt_cache.json`

What usually preserves reuse:

- keeping the same agent, PTC language, vision capability, and execution host

What usually breaks reuse:

- enabling/disabling PTC mode, switching PTC language, or changing remote
  execution host
- explicit prompt-cache invalidation or context compression

Relevant code:

- guide rendering:
  `src/crates/assembly/core/src/agentic/tools/product_runtime/catalog.rs`
- cache lookup and population:
  `src/crates/assembly/core/src/agentic/execution/execution_engine.rs`

### 5. Skill listing and agent listing

What it is:

- prompt-visible reminders for available skills and visible subagents/agents

How it is reused:

- first turn saves a full `TurnSkillAgentSnapshot`
- later turns diff the latest prior snapshot against the current snapshot
- only diff reminders are injected when the listing changes
- full listing reminder rebuild reads a baseline snapshot first, then renders
  from that baseline instead of recomputing the historical prefix from scratch

Where it is persisted:

- per-turn snapshots:
  `snapshots/skill-agent-0000.json`, `snapshots/skill-agent-0001.json`, ...
- optional fork baseline override:
  `snapshots/skill-agent-baseline-override.json`

Why there is an override file:

- forked child sessions sometimes need two different baselines at once
- the child's prompt/full-listing prefix may need to stay aligned with the
  parent's original listing baseline
- the child's later diff calculations should still use the child's own fork-time
  baseline

So OpenBitFun can keep:

- `skill-agent-baseline-override.json` as the prompt/full-listing baseline
- child `turn-0 skill-agent snapshot` as the diff baseline for later child turns

What usually preserves reuse:

- appending listing diffs instead of rebuilding full listing every turn
- seeding derived sessions from parent baselines instead of starting with a new
  full listing

What usually breaks reuse:

- losing the baseline snapshot when creating a derived session
- forcing full-listing rebuilds too often

Special rewrite path:

- when OpenBitFun rebuilds the listing baseline to the latest snapshot, it also
  removes old skill/agent/deferred-tool diff reminders from live context and
  from pre-rebuild persisted context snapshots
- a turn also rebuilds the baseline when the baseline tracks deferred tools but
  the previous snapshot does not (written by a build without deferred-tool
  tracking), because the deferred changes in between are unknown
- this is the main non-compression exception to the normal append-only message
  pattern

Relevant code:

- snapshot model and diffing:
  `src/crates/assembly/core/src/agentic/skill_agent_snapshot.rs`
- sparse snapshot store:
  `src/crates/assembly/core/src/agentic/session/turn_skill_agent_snapshot_store.rs`
- baseline rebuild and cleanup:
  `src/crates/assembly/core/src/agentic/session/session_manager.rs`

### 6. Runtime context

What it is:

- host and environment runtime facts that can change independently from the
  base system prompt (host OS/arch, local shell info, remote execution host
  details, image-understanding support, terminal transcript guide path, and
  deep-research session hints)

How it is reused:

- cached per session in `SessionPromptCache.runtime_context` (with up to 8
  secondary variant slots in `runtime_context_variants`)
- keyed by `RuntimeContextCacheIdentity` (agent name, runtime-context needs
  key, image-understanding support, remote execution connection name, and
  deep-research session flags)

Where it is persisted:

- `prompt_cache.json`

What usually preserves reuse:

- keeping the same agent, execution host, and runtime capability profile
- retaining recent variant slots when smart routing alternates between
  primary/economy models with differing vision support

What usually breaks reuse:

- changing execution host or runtime-context needs outside cached variants
- explicit prompt-cache invalidation or context compression

Relevant code:

- reminder builder:
  `src/crates/assembly/core/src/agentic/agents/prompt_builder/prompt_builder_impl.rs`
- cache lookup and population:
  `src/crates/assembly/core/src/agentic/execution/execution_engine.rs`

### 7. User context

What it is:

- workspace context, workspace instructions, memory files, project layout, and
  other user-context sections selected by the current policy

How it is reused:

- cached per session in `SessionPromptCache.user_context` (with up to 8
  secondary variant slots in `user_context_variants`)
- keyed by `UserContextCacheIdentity`

Where it is persisted:

- `prompt_cache.json`

What usually preserves reuse:

- keeping the same user-context policy scope

What usually breaks reuse:

- changing to a different user-context policy scope
- explicit prompt-cache invalidation
- context compression, which resets prompt cache after rewriting history

The user-facing `/reload instructions` command intentionally invalidates only
the current Session's `UserContext` cache. The active turn is not rewritten;
workspace instructions are read again when the next message is assembled.
Plain `/reload` combines that operation with the independently owned Skill
Registry refresh, while `/reload skills` leaves `UserContext` intact.
An in-memory generation guard rejects a user-context build that started before
the invalidation from repopulating the cache after it, so active-turn reloads
preserve the same next-message guarantee.

### 8. Conversation history

What it is:

- the actual user / assistant / tool / internal-reminder message stream sent as
  conversation context after the prepended reminders

How it is reused:

- normal session flow is append-only: new turns extend history instead of
  rewriting already-sent prefixes
- derived sessions reuse captured parent history instead of reconstructing it

Where it is persisted:

- per-turn records:
  `turns/turn-0000.json`, `turns/turn-0001.json`, ...
- context snapshots:
  `snapshots/context-0000.json`, `snapshots/context-0001.json`, ...

Important exceptions:

- listing baseline rebuild removes old skill/agent diff reminders from live
  context and older persisted context snapshots
- context compression intentionally rewrites conversation history into a shorter
  summary form, then invalidates prompt cache and starts a new stable prefix
- Vision requests include all pending tool observations until a model-visible
  assistant reply. Later requests keep tool call IDs, text and available image
  references. The prefix can change at the newly answered tool batch. Starting
  a new turn after a failed request leaves the pending observations intact.
- User uploads remain available for visual follow-ups. At the input budget
  threshold, answered uploads become references before the runtime considers
  summarizing history. If the provider explicitly rejects the context before
  output, the runtime can retry once without replayed uploads, even with
  automatic compression disabled. Summary requests also omit answered images.
- The provider adapter still bounds ordinary images to a 2,000 px long edge
  and 5 MiB of base64. Coordinate-sensitive screenshots retain their pixel grid.
  Above 25 MiB of inline images, the oldest are replaced with text until the
  rest fit in 15 MiB. The model's optional image count limit also applies.
  These projections leave stored snapshots intact. Session deletion removes
  tool snapshots and forks copy those referenced by their retained history.

## Session Storage Layout

Persisted session artifacts live under `.openbitfun/sessions/{session_id}/`
(or the session's effective storage mirror for remote workspaces).

The cache-relevant files are:

```text
metadata.json
state.json
prompt_cache.json
turn-catalog.json
turns/
  turn-0000.json
  turn-0001.json
snapshots/
  context-0000.json
  context-0001.json
  skill-agent-0000.json
  skill-agent-0001.json
  skill-agent-baseline-override.json   # only when a session needs it
```

## Developer Rules Of Thumb

If you want to preserve prefix cache reuse:

1. Keep the system prompt identity stable.
2. Keep the user-context, runtime-context, and PTC guide scopes stable.
3. Avoid changing the effective tool manifest unless the feature really needs
   it.
4. Treat skill/agent listings and the deferred tool catalog as snapshot + diff
   state, not as text to rebuild from scratch every turn.
5. When creating derived sessions, clone prompt cache and seed listing baselines
   from the parent session.
6. Prefer append-only history updates; do not rewrite already-sent prefixes in
   normal turn flow.
7. Side requests that extend a turn's prefix (prompt suggestion, compression,
   finalize) must keep the turn's model, tools, and reasoning/thinking
   settings. Providers render reasoning settings into the prompt itself
   (DeepSeek at token 0; Anthropic invalidates the message cache when thinking
   changes), so changing them is a full miss, not a cheaper request.
8. Do not insert `system`-role messages after the start of history. Some
   chat templates (for example DeepSeek V4) hoist every system message to the
   front, which rewrites the head; use user-role reminders at the tail.

If you intentionally need to reset or rewrite the prefix:

1. Do it explicitly, like compression does.
2. Rebuild the listing baseline if the old diff chain is no longer the right
   baseline.
3. Invalidate prompt cache when the old cached prefix no longer matches the
   rewritten history.

## Implementation Map

- request assembly:
  `src/crates/assembly/core/src/agentic/execution/execution_engine.rs`
- reminder ordering and prompt builder helpers:
  `third_party/agent-sdk/src/crates/runtime/src/engine/prompt.rs`
  (re-exported via `openbitfun_agent_runtime::prompt` in
  `src/crates/execution/agent-runtime/src/lib.rs`)
- prompt cache model:
  `third_party/agent-sdk/src/crates/runtime/src/engine/prompt_cache.rs`
  (re-exported via `openbitfun_agent_runtime::prompt_cache` and
  `src/crates/assembly/core/src/agentic/session/prompt_cache.rs`)
- prompt cache lifecycle and listing baseline rebuild:
  `src/crates/assembly/core/src/agentic/session/session_manager.rs`
- listing snapshots and diffs:
  `src/crates/assembly/core/src/agentic/skill_agent_snapshot.rs`
- session storage layout and persistence paths:
  `third_party/agent-sdk/src/crates/runtime/src/local/session/layout.rs`
  and `src/crates/assembly/core/src/agentic/persistence/manager.rs`
