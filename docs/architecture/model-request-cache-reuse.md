# Model Request Cache Reuse In OpenBitFun

This document owns session cache identity, persistence, cloning, invalidation,
and cache-use observability. The exact model-visible request ordering is owned
by [`cache-friendly-message-structure.md`](cache-friendly-message-structure.md);
this document references that order but does not redefine it.

This note summarizes the mechanisms OpenBitFun uses to improve model-side prompt
cache reuse and to avoid unnecessary cache invalidation across long-running
agent sessions.

The implementation is mostly in the shared Rust runtime under
`src/crates/assembly/core/src/agentic/`.

## The Core Idea

OpenBitFun tries to keep the model-visible request prefix as stable as possible.
It does that in four complementary ways:

1. Cache stable prompt fragments at the session level.
2. Reuse or clone existing conversation prefixes when creating derived
   sessions.
3. Keep compatible coding modes on the same prompt-cache identity.
4. Move frequently changing surfaces, such as skill and subagent listings, out
   of the cached base prompt and update them incrementally.

There is also explicit observability for provider-reported cache reads versus
cache writes so OpenBitFun can measure whether these strategies are actually
working.

## 1. Stable Prompt Layers Are Cached Separately

OpenBitFun does not treat the whole request prefix as one opaque string.
Instead, it separates four relatively stable layers:

- the system prompt (`system_prompt`)
- the user-context reminder (`user_context`)
- the runtime-context reminder (`runtime_context`)
- the PTC tool-calling guide (`ptc_tool_calling_guide`, when PTC mode is active)

The cache model lives in
`third_party/agent-sdk/src/crates/runtime/src/engine/prompt_cache.rs`
(re-exported as `openbitfun_agent_runtime::prompt_cache` in
`src/crates/execution/agent-runtime/src/lib.rs`).

Core still exposes `src/crates/assembly/core/src/agentic/session/prompt_cache.rs`, but
that file is a compatibility facade that re-exports the owner types from
`openbitfun-agent-runtime` (which in turn re-exports `obf_agent_runtime::host::prompt_cache`).

Key details:

- `SystemPromptCacheIdentity` keys `system_prompt`.
- `UserContextCacheIdentity` keys `user_context`.
- `RuntimeContextCacheIdentity` keys `runtime_context`.
- `PtcToolCallingGuideCacheIdentity` keys `ptc_tool_calling_guide`.
- `SessionPromptCache` stores all four active entries independently and retains
  up to `MAX_PROMPT_CACHE_VARIANTS` (8) secondary variant slots per layer
  (`*_variants`) so alternating identities within one session (such as smart
  routing between primary and economy models or temporary capability shifts) do
  not evict the prior cached fragment.
- `PromptCachePolicy` supports both in-memory TTL and persistence TTL.
- the default persistence TTL is one day
  (`DEFAULT_PROMPT_CACHE_PERSISTENCE_TTL`)

Session-level loading, saving, invalidation, and cloning live in
`src/crates/assembly/core/src/agentic/session/session_manager.rs`.

The test coverage in that file also explicitly exercises:

- persistence across session restore
- persisted invalidation cleanup
- prompt-cache cloning between sessions

Persistence details:

- prompt cache is persisted as `prompt_cache.json`
- the file is stored under the session directory in `.openbitfun/sessions/...`
- restore-time TTL cleanup happens before the cache is accepted back into
  memory

Request assembly uses the cache in
`src/crates/assembly/core/src/agentic/execution/execution_engine.rs`:

- `resolve_cached_system_prompt(...)` reuses a cached system prompt when the
  scope key still matches
- `build_cached_prepended_prompt_reminders(...)` reuses the cached
  `user_context`, `runtime_context`, and `ptc_tool_calling_guide` reminders
  when their respective scope keys still match

One important design choice is documented directly in
`prompt_builder_impl.rs`: workspace context is intentionally injected outside
the system prompt cache. That lets OpenBitFun keep the global instruction template
stable while still handling workspace-dependent context separately.

## 2. Derived Sessions Reuse Existing Prefixes Instead Of Starting Cold

### Session branching

Persisted session branching is implemented in
`src/crates/assembly/core/src/agentic/persistence/session_branch.rs`.

When OpenBitFun branches a session from an existing turn, it copies more than turn
text:

- the branched turns up to the selected turn
- persisted turn context snapshots
- persisted skill/subagent listing snapshots
- persisted `skill-agent-baseline-override.json` when the source session has one
- the source session's prompt cache
- compression state and lineage metadata

This means a branch can continue from a pre-built prefix instead of paying to
reconstruct everything from scratch.

### `/btw` side questions

`/btw` is implemented as a persisted side-thread child session, not as an ad hoc detached
request.

Relevant code:

- desktop adapter:
  `src/apps/desktop/src/api/btw_api.rs`
- child-session creation:
  `ConversationCoordinator::ensure_btw_session(...)` in
  `src/crates/assembly/core/src/agentic/coordination/coordinator.rs`
- side-question prompt wrapper:
  `src/crates/assembly/core/src/agentic/side_question.rs`

The parent context snapshot is not limited to a hot in-memory session. When
needed, `load_session_context_messages(...)` restores the parent session from
persistence first and then captures the context snapshot.

The child session is initialized from a captured parent context snapshot:

- same parent agent type
- same workspace, with parent model configuration inherited by default
- inherited message context
- cloned session-level prompt cache
- seeded skill/agent listing baselines derived from the parent session

`ai.btw.model_selection` may instead choose a model or pool for new side questions.
The host resolves that default before the first turn, below an explicit child
selection, and existing children retain their own choice. A changed model starts
with its own default reasoning. The context snapshot remains inherited; provider
cache reuse still depends on the selected model's normal cache identity checks.

That gives the side thread an already-built conversational prefix.

In other words, `/btw` now reuses both:

- the parent message context snapshot
- the parent session's prompt cache via `SessionManager::clone_prompt_cache(...)`
- the parent session's full skill/agent listing baseline via
  `SessionManager::seed_forked_skill_agent_listing_baselines(...)`

### `AgentFork` (`fork_context`) subagents

Forked subagents reuse even more.

Relevant code:

- snapshot model:
  `src/crates/assembly/core/src/agentic/fork_agent/mod.rs`
- tool contract, input validation, and model-override policy:
  `src/crates/assembly/core/src/agentic/tools/implementations/agent_collaboration/agent_control.rs`,
  `input.rs`, `model_policy.rs`, and `mod.rs`
- execution and prompt-cache cloning:
  `src/crates/assembly/core/src/agentic/coordination/coordinator.rs`

Models invoke `AgentFork` (`AgentForkTool`, which translates to internal
`fork_context=true`; the legacy `Task` tool in `legacy_task.rs` is retired from
the active product tool registry). When `AgentFork` runs, OpenBitFun:

- captures the parent session's model-visible message context
- creates an isolated child session with the parent session's agent type,
  workspace, remote metadata, and model selection (unless overridden by an
  allowed `model_id`)
- clones the parent session's prompt cache into the child session via
  `SessionManager::clone_prompt_cache(...)`
- seeds a fork-aware skill/agent listing baseline split via
  `SessionManager::seed_forked_skill_agent_listing_baselines(...)`

That seed step intentionally keeps two different baselines:

- the parent's turn-0 skill/agent snapshot is preserved as a prompt/listing
  baseline override so the child can reuse the same full-listing prefix on its
  first request
- the parent's latest snapshot at fork time becomes the child's own turn-0
  snapshot so later child turns diff against the fork-time surface, not forever
  against the parent's original turn-0 baseline

`AgentFork` restricts its input schema to `AGENT_FORK_FIELDS`
(`agent_id`, `prompt`, and optional `model_id`), rejecting fields that would
alter the inherited agent identity or workspace (such as `subagent_type`,
`workspace_path`, `timeout_seconds`, and DeepReview retry fields). Optional
`model_id` is gated by the execution-host `ModelOverridePolicy`
(`ai.allow_subagent_model_override`): omitting `model_id` keeps the child on
the parent's model for maximum prefix-cache reuse, while an explicit override
still inherits the context snapshot and cloned prompt cache subject to the
selected model's normal cache checks.

### Prompt suggestion

The background next-input suggestion
(`src/crates/assembly/core/src/agentic/execution/prompt_suggestion.rs`) sends
the final round's send-time messages plus one instruction, with the turn's own
client. It deliberately keeps the turn's reasoning settings: in live-provider
measurements recorded in October 2026 (commit `74650c522d`), DeepSeek rendered
reasoning effort and thinking mode at the very start of the prompt, so a
"cheaper" low-reasoning suggestion measured 0% cache hits on a prefix the main
loop had at 99% (empirical external-provider observation, not a repo-tested
invariant). Only the output schema is cleared.

## 3. Coding Workflows Keep The Standard Cache Identity Stable

`Standard` (`StandardHarness`, with `"agentic"` retained only as a legacy
compatibility alias in
`third_party/agent-sdk/src/crates/core/src/types/agent_identity.rs`) owns the
stable coding prompt base. Planning and parallel task coordination are
built-in `plan` and `multitask` Skills rather than separate Agent modes.

Relevant code:

- the `Standard` prompt identity (`STANDARD_HARNESS_CONFIG_ID = "Standard"`) and
  coding profile facts:
  `third_party/agent-sdk/src/crates/runtime/src/engine/agents.rs`
  (re-exported via `openbitfun_agent_runtime::agents`)
- the `Standard` harness definition:
  `src/crates/assembly/core/src/agentic/agents/definitions/modes/standard.rs`
- built-in Skill catalog and mode policy:
  `third_party/agent-sdk/src/crates/runtime/src/engine/skills/`
  (`catalog.rs`, `policy.rs`; re-exported via `openbitfun_agent_runtime::skills`)

Skill availability and loading use the dynamic listing path described below.
Invoking a coding workflow therefore does not create another base Agent prompt
identity; only the dynamic Skill context changes.

Backend metadata exposes this compatibility contract to clients:

- `AgentInfo.prompt_cache_scope_key` is produced in
  `src/crates/assembly/core/src/agentic/agents/registry/types.rs` and returned
  by the desktop and CLI peer-host APIs
  (`src/apps/desktop/src/api/agentic_api.rs`,
  `src/apps/cli/src/peer_host/commands/session.rs`)
- the retired React desktop UI (`src/web-ui`) previously used this key to show
  a mode-switch prompt-cache warning; the current native NSH frontend
  (`src/nsh-ui`) does not yet consume `prompt_cache_scope_key` for a warning,
  though the backend contract remains in place so any client can compare scope
  keys without duplicating backend rules.

## 4. Skill And Subagent Listings Are Hot-Updated Without Rebuilding The Base Prompt

A major source of cache churn in agent systems is dynamic capability listing.
OpenBitFun explicitly avoids baking that surface into one permanently rebuilt prompt.

Relevant code:

- snapshot and diff model:
  `src/crates/assembly/core/src/agentic/skill_agent_snapshot.rs`
- sparse snapshot store:
  `src/crates/assembly/core/src/agentic/session/turn_skill_agent_snapshot_store.rs`
- fork baseline override persistence:
  `snapshots/skill-agent-baseline-override.json` via
  `src/crates/assembly/core/src/agentic/persistence/manager.rs`
- turn-time diff injection:
  `ConversationCoordinator::wrap_user_input(...)`
- baseline reminder reuse:
  `ExecutionEngine::build_cached_prepended_prompt_reminders(...)`
- reminder ordering owner:
  `third_party/agent-sdk/src/crates/runtime/src/engine/prompt.rs`
  (re-exported via `openbitfun_agent_runtime::prompt`)

The strategy is:

1. On the first turn, OpenBitFun saves a full skill/subagent snapshot.
2. On later turns, it resolves the current snapshot again.
3. It diffs the latest prior snapshot against the new one.
4. Only the diff is injected as a reminder when something changed.

This keeps the base cached prefix stable while still letting the model see
fresh capability changes.

Forked child sessions add one extra wrinkle: prompt/listing reuse and later diff
correctness do not always want the same baseline. In those cases OpenBitFun can keep
the child's turn-0 snapshot as the diff baseline while reading the separate
baseline-override snapshot first when rebuilding the full skill/agent listing
reminder.

What gets updated dynamically:

- skills
- visible subagents / agents
- the deferred tool catalog behind `GetToolSpec` (including MCP tools); its
  head rendering follows the baseline snapshot, and changes arrive as
  `# Deferred Tool Listing Update` diff reminders because deferred tools are
  called through the stable `CallDeferredTool` gateway rather than the request
  tool definitions

Why this is effectively "hot update":

- local custom subagents are reloaded during request wrapping via
  `load_custom_subagents(...)`
- skills are rescanned for the current workspace via
  `get_resolved_skills_for_workspace(...)`
- the desktop app also exposes an explicit `reload_subagents` command in
  `src/apps/desktop/src/api/subagent_api.rs`

So capability changes can reach the next request without restarting the session
and without rebuilding the main prompt template.

### Current gap: per-agent tool changes still churn request-prefix cache

This is not fully solved yet.

OpenBitFun does allow tool customization at the agent/profile level:

- built-in modes resolve their effective tools from default tools plus user
  `added_tools` / `removed_tools`
- custom subagents can define their own tool lists directly

Relevant code:

- mode/profile tool overrides:
  `src/crates/assembly/core/src/service/config/types.rs`
  and `src/crates/assembly/core/src/service/config/mode_config_canonicalizer.rs`
- runtime resolution of effective agent tool policy:
  `src/crates/assembly/core/src/agentic/agents/registry/query.rs`

However, tool manifests are still recomputed per turn/request, not diff-patched
like skill and subagent listings.

More precisely:

- `ExecutionEngine` resolves `get_agent_tool_policy(...)` at turn start
- it then resolves `resolve_tool_manifest(...)`
- the resulting `tool_definitions` are attached to the model request for that
  turn
- all model rounds inside the same turn reuse that resolved tool surface

Relevant code:

- request-time tool manifest resolution:
  `src/crates/assembly/core/src/agentic/execution/execution_engine.rs`
- tool definitions included in token estimation:
  `src/crates/assembly/core/src/util/token_counter.rs`
- provider request-body tool attachment:
  `third_party/agent-sdk/src/crates/providers/src/providers/openai/responses.rs`
  (re-exported through `openbitfun-ai-adapters` in
  `src/crates/adapters/ai-adapters/src/lib.rs`)

This is why tool changes cannot currently be handled the same way as
skill/subagent listing updates.

Skill and subagent listings are prompt-visible descriptive surfaces, so OpenBitFun
can:

- keep a baseline
- send only a diff reminder when they change

But tool availability is different. For many tool-calling providers, the model
is only allowed to call tools that are present in the current request's tool
definitions/schema payload.

That creates an asymmetry:

- removing a tool or changing its description can be partially explained with a
  reminder
- adding a new callable tool cannot be expressed by reminder alone
- the new tool must exist in the turn's actual `tool_definitions`

So as long as the callable tool set is request-attached in this provider style,
new tool additions will necessarily mutate the request prefix surface and
typically break prompt-cache reuse for that turn.

One plausible future direction would be to expose only a single stable
"tool-dispatch" entry in the provider request and let that entry accept:

- the real tool name
- the real tool arguments

In that design, the provider-visible tool schema could stay nearly constant
even when the product's actual tool catalog changes underneath it.

Deferred tools already work this way: `GetToolSpec` and `CallDeferredTool` are
the only request-attached entries, and the deferred catalog is a snapshot +
diff listing (see above). The remaining gap is limited to direct tools, plus
the moment a session gains or loses its first deferred tool, which adds or
removes the two gateway definitions.

However, OpenBitFun does not currently plan to extend this to direct tools.

Reasons:

- it would be a fairly large architectural change across tool schema exposure,
  execution, validation, safety checks, and provider adapters
- the cache misses caused by tool-set changes are relatively low-frequency in
  practice
- those misses are usually user-driven, because changing an agent's tool set is
  an explicit configuration action rather than a high-churn runtime event

So while the direction is technically viable, it is not currently attractive
enough relative to its implementation cost.

## 5. Compression Rebuilds A Smaller Stable Prefix

Compression is not a pure cache-preserving operation, but it is still part of
OpenBitFun's cache-hit strategy.

Relevant code:

- compression request assembly and prefetch:
  `src/crates/assembly/core/src/agentic/execution/compression_job.rs`
  and `src/crates/assembly/core/src/agentic/execution/compression_request.rs`
- automatic compression lifecycle and manual entrypoint:
  `src/crates/assembly/core/src/agentic/execution/compression_lifecycle.rs`
  and `src/crates/assembly/core/src/agentic/execution/execution_engine.rs`
- compressor:
  `src/crates/assembly/core/src/agentic/session/compression/`

There are two different cache-reuse stories around compression:

1. the compression request itself reuses the current session prefix
2. the completed compression result intentionally invalidates and rebuilds the
   session prompt cache

### Compression request path: reuses the existing prefix

OpenBitFun does not send compression as a detached, prompt-from-scratch request.

Instead:

- `CompressionJob::request_summary(...)` (`compression_job.rs`) calls
  `ExecutionEngine::build_ai_message_prefix_for_send(...)` on
  `plan.summary_request_messages`
- that means the compression request is assembled through the same prefix-build
  path used for ordinary model rounds
- prepended reminders are preserved
- the current conversation messages are preserved (with replay compatibility
  projected for the active client)

For automatic compression (handled in `compression_lifecycle.rs`, including
optional background prefetch via `PrefetchedCompression`), the
`runtime_messages` passed into `CompressionJob` come from the active `messages`
buffer, which already includes the current system prompt at the front of the
request.

For manual compaction (`execution_engine.rs` ->
`build_planned_compression_result(...)`), the code explicitly rebuilds
`runtime_messages` as:

- `system_prompt_message`
- followed by the current session messages

Only after that shared prefix is rebuilt does `CompressionJob::request_summary(...)`
append the final compression-specific user message from
`self.compressor.build_compact_prompt()` and send it via
`compression_request::request_summary(...)`.

So the compression model call itself is prefix-reusing by design: it keeps the
same stable prefix and adds one extra user message that asks the model to
compact the conversation.

There is even an explicit runtime comment documenting why an older pre-pass was
removed: the removed "microcompact" rewrite mutated already-sent prefixes and
"kill[ed] provider KV-cache hits on every round". The current compression path
keeps that concern front and center.

### Compression completion path: invalidate, then rebuild against a shorter prefix

When compression is applied, OpenBitFun does three important things:

1. Replaces the live context messages with the compressed result.
2. Rebuilds the skill/subagent listing baseline to the latest snapshot.
3. Invalidates the session prompt cache because the mutable prefix changed.

That invalidation happens on purpose. After compression, the old cached prompt
fragments no longer match the new conversation prefix.

However, the next request can rebuild cache entries against a much shorter and
more stable post-compression prefix. In practice, compression is a "reset once,
reuse many times after" mechanism, not a permanent loss.

## 6. Provider Cache Activation

Most providers cache prefixes automatically (DeepSeek, OpenAI, Gemini implicit
caching). OpenAI additionally routes requests by `prompt_cache_key`; OpenBitFun
sends the session's prompt-cache lineage as that key on Responses requests and
on Chat Completions requests to `https://api.openai.com/v1` only, because other
Chat Completions servers may reject unknown fields.

Anthropic Messages caches only content marked with `cache_control`
and writes cache entries only at those breakpoints, checking at most 20 blocks
back from each one.

The Anthropic adapter
(`third_party/agent-sdk/src/crates/providers/src/providers/anthropic/request.rs`,
re-exported via `openbitfun-ai-adapters`) therefore adds three
`{"type": "ephemeral"}` breakpoints to every request:

- the last `system` block (or the last tool when there is no system prompt),
  so tools + system are reusable across sessions
- the last cacheable block of the last message, so each request writes the
  entry the next request extends
- the last cacheable block of the penultimate message, which lines up with the
  previous request's write and keeps a lookback anchor when a request appends
  many blocks

Thinking and blank text blocks are skipped. The system prompt is sent as one
text block so it can carry the marker; on prefix-caching gateways this did not
change the cached prefix in October 2026 live-endpoint checks on DeepSeek's
`/anthropic` endpoint (external empirical observation, not a repo-tested
invariant).
Compatible gateways accept the same block-level markers that Claude Code
sends. A top-level `cache_control` in the model's custom request body replaces
this policy: an object enables Anthropic automatic caching with the user's TTL,
and `null` removes all markers. Requests that already contain block-level
markers are left unchanged.

## 7. Cache Observability Is First-Class

OpenBitFun also normalizes provider-specific cache telemetry so cache reuse can be
measured instead of guessed.

Relevant code:

- unified usage types:
  `third_party/agent-sdk/src/crates/core/src/stream/unified.rs`
  (re-exported via
  `third_party/agent-sdk/src/crates/providers/src/stream/types/unified.rs`
  and `openbitfun-ai-adapters`)
- Anthropic mapping:
  `third_party/agent-sdk/src/crates/providers/src/stream/types/anthropic.rs`
- OpenAI / DeepSeek mapping:
  `third_party/agent-sdk/src/crates/providers/src/stream/types/openai.rs`
- runtime event emission:
  `src/crates/assembly/core/src/agentic/execution/round_executor.rs`

Two fields matter:

- `cached_content_token_count`: cache reads / hits
- `cache_creation_token_count`: cache writes / creation

OpenBitFun keeps them separate on purpose. That avoids overstating hit rate and
makes it possible to answer both of these questions correctly:

- "How many input tokens were served from cache?"
- "How many input tokens were spent creating new cache entries?"

## Summary

OpenBitFun improves request cache hit rate by combining prompt splitting, session
reuse, compatible mode identities, incremental capability-list updates, and
post-compression prefix rebuilding.

The most important implementation choices are:

- stable prompt pieces are cached separately and persisted per session
- derived sessions reuse parent prefixes instead of starting from zero
- shared coding modes keep the same cache identity and express differences as
  reminders
- dynamic capability surfaces are updated incrementally outside the base cached
  prompt
- provider cache-read and cache-write telemetry is tracked separately

## Implementation Map

- Prompt cache model:
  `third_party/agent-sdk/src/crates/runtime/src/engine/prompt_cache.rs`
  (re-exported via `openbitfun-agent-runtime` and
  `src/crates/assembly/core/src/agentic/session/prompt_cache.rs`)
- Prompt cache lifecycle:
  `src/crates/assembly/core/src/agentic/session/session_manager.rs`
- Request assembly and cache hits:
  `src/crates/assembly/core/src/agentic/execution/execution_engine.rs`
- Fork snapshot model:
  `src/crates/assembly/core/src/agentic/fork_agent/mod.rs`
- Session branching:
  `src/crates/assembly/core/src/agentic/persistence/session_branch.rs`
- Side-question child sessions:
  `src/crates/assembly/core/src/agentic/coordination/coordinator.rs`
  and `src/apps/desktop/src/api/btw_api.rs`
- Shared coding-mode identities:
  `third_party/agent-sdk/src/crates/runtime/src/engine/agents.rs`
  (re-exported via `openbitfun_agent_runtime::agents`)
  and `src/crates/assembly/core/src/agentic/agents/definitions/modes/standard.rs`
- Dynamic skill/agent listing snapshots:
  `src/crates/assembly/core/src/agentic/skill_agent_snapshot.rs`
- Provider cache telemetry:
  `third_party/agent-sdk/src/crates/providers/src/stream/types/`
  and `third_party/agent-sdk/src/crates/core/src/stream/unified.rs`
  (re-exported via `openbitfun-ai-adapters`)


## Responses transport and conversation continuation

Responses providers support three explicit combinations: HTTP with full input
(the unchanged default), WebSocket with full input, and WebSocket with incremental
input. Neither selector has an automatic mode. HTTP with incremental input is
rejected. WebSocket requests always use `store: false`; enabling continuation does
not enable server-side response storage. This policy is available for any configured
Responses route; the operator must select a provider that implements the WebSocket
protocol.

The provider editor writes `responses_defaults` alongside the existing shared
endpoint settings on its model records. A model's optional `responses` overrides
that default as a pair of `{ "transport": "websocket", "context": "incremental" }`.
Clearing the override restores inheritance; changing a provider default preserves
explicit model overrides. Non-Responses routes retain but do not consume either preference. Old
records omit both fields and remain HTTP/full; neither field is required or written
by default. Native CLI and headless hosts consume the same persisted configuration.

`third_party/agent-sdk/src/crates/providers/src/client/responses_websocket.rs`
(crate-internal `obf_agent_providers::client::responses_websocket`, exposed
behind the `openbitfun-ai-adapters` facade) owns HTTP upgrade, event framing,
connection reuse and response checkpoints. It uses the ordinary request header,
authorization, proxy, TLS and adaptive request-capacity policies. SSE and WebSocket
feed the same Responses event parser. Connection setup is bounded by the existing
30-second ceiling and a shorter configured TTFT budget. Metadata alone does not
satisfy TTFT. Streams retain cancellation, idle timeout, usage and tool-call
semantics, and actual transmitted attempts are recorded independently.

Each live runtime Session owns a nonserialized opaque conversation scope. Session
clones share it, while branches, restored sessions and other sessions receive new
scopes, even if their prompt-cache lineage is shared. The adapter partitions by
that scope and resolved client configuration, serializes requests on each socket,
and releases idle sockets/checkpoints after 300 seconds (5 minutes,
`IDLE_RETENTION`). Standalone requests do not reuse continuation state.
Suggestions and compression requests have no main-session scope. Credentials
and approved configuration are revalidated on every send.

A checkpoint contains the completed response id, full submitted request and ordered
output items. The next request may send `previous_response_id` only if all other
request properties match and its input starts with the prior full input plus the
prior output. Non-semantic provider metadata and empty `reasoning.content: []`
or `reasoning.content: null` placeholders are normalized for this comparison in
`comparable()`. Both an empty reasoning content array and `null` are treated as
equivalent to omission in canonical replay; nonempty or unknown content shapes
are not discarded. This comparison does not modify stored output or wire input.
Captured reasoning content is preserved through session persistence and request
reconstruction, including explicit empty arrays and the order and text of nonempty
`reasoning_text` parts. Legacy replay records without content remain readable and
omit the field on replay. Unsupported content shapes invalidate replay capture
instead of being silently reduced to empty content.
Assistant message phases, encrypted reasoning and tool call identities remain
part of replay. Edited history, compression, tools/instructions changes, a different
client, a replaced socket, cancellation or incomplete output start from full input.
Full canonical history remains local; response ids and sockets are never persisted.

A first-frame `previous_response_not_found` rejection may rebuild full input once
on the existing socket. A first-frame `websocket_connection_limit_reached` may
reconnect once and send full input. Both preserve `store: false`, revalidate
authorization and trace each real payload. A socket interruption or timeout after
sending has uncertain delivery: it returns a typed nonretryable error and forbids
automatic model/channel failover or partial-output recovery. There is no automatic
HTTP fallback. Explicit provider failures keep the shared error semantics.

The model socket belongs to the execution host, independently of the driving UI.
SSH workspace location does not move model state onto the controller. Peer Device
Mode advertises `responses_websocket_v1`; settings controls, config writes and
connection probes reject unsupported peers before RPC. Mobile/IM control uses the
selected host model configuration without a new per-turn protocol field. Detached
jobs use the target's configuration and create fresh runtime scopes after restore;
a submitter connection is not needed to continue a live model request.

Verification uses local WebSocket servers, contract round trips and simulated peer
capability negotiation. These fixtures cover message conversion, isolation,
continuation rejection, trace payloads, cancellation, authorization revocation and
TTFT interruption. They do not establish live provider compatibility or physical
SSH, Remote Control, Peer Device or Detached Dispatch connectivity.
