# Session Projection

What a client shows for a Session is a **projection of an ordered stream**. This
document records the backend projection and journal contracts active in
OpenBitFun 2.0 alongside the historical 1.x React frontend (`src/web-ui`)
migration that preceded the native NSH UI (`src/nsh-ui`).

> **2.0 NSH UI projection summary:** The React desktop UI (`src/web-ui`) and its
> client-side `SessionStream` / `sessionNavStatusService` / 7-writer machinery
> were retired with Tauri. In OpenBitFun 2.0, `src/nsh-ui` reads settled turns
> and any active turn from **`get_session_transcript_view`** (`src/nsh-ui/src/api.ts`,
> backed by `src/apps/desktop/src/api/transcript_view_api.rs`): settled history
> uses `tool_detail: "summary"` and expands individual tool results on demand
> via `src/nsh-ui/src/toolDetailStore.ts`, while `runningTurn` carries the
> host's `SessionEventJournal` snapshot (`running_turn_event_snapshot`) so the
> UI replays live `agentic://*` events coalesced per frame by
> `src/nsh-ui/src/textChunkCoalescer.ts` (dropping events at or below the
> snapshot cursor). Blocking interactions are hydrated via
> `get_session_interaction_mailbox`, and every session is keyed by
> `(deviceId, sessionId)` (`sessionKey` in `src/nsh-ui/src/state.ts`). See
> [`unified-client-architecture.md`](unified-client-architecture.md#display-only-frontend-logic-migration).

Read [`peer-device-mode.md`](peer-device-mode.md) for the historical 1.x peer
transport and [`unified-client-architecture.md`](unified-client-architecture.md#fleet-every-runtime-of-the-account-in-one-surface)
for how 2.0 frontends reach any runtime of the account over Fleet / OBP. This
document is about what happens to session data once it arrives, and applies
identically on the local surface.

## Interaction and attempt ownership

The current mailbox reconciler updates both representations of a model round:
`attempts[].items` owns attempt-aware rendering and subsequent streaming writes;
`items` is its flattened projection used by attention indicators and consumers
without attempt support. Recovered questions, including child-agent questions
projected into the controlling parent Session, must enter the current
non-diagnostic attempt. Diagnostic attempts remain history. Legacy rounds without
attempts keep their flat representation.

Reconciliation applies replacements and removals to both representations before
publishing the Session. An authoritative empty mailbox removes pending synthetic
cards but preserves completed tool results. Replaying the same revision must not
remount the card or erase drafts. A mailbox-only update must survive the next
ordinary stream update; merely asserting that the flat list contains a question
does not prove that FlowChat can display it.

## Read lifecycle and multi-session isolation

In OpenBitFun 2.0, `src/nsh-ui` isolates sessions by `(deviceId, sessionId)`
(`sessionKey` in `src/nsh-ui/src/state.ts`) over Fleet's per-origin OBP event
streams (`origin`, `originInstance`, `seq`). Reopening or reconnecting a session
reads `get_session_transcript_view` — whose `runningTurn` snapshot carries
`(streamId, cursor, events)` from `SessionEventJournal` — replays those events,
and drops subsequent live `agentic://*` events at or below that cursor
(`src/nsh-ui/src/textChunkCoalescer.ts` preserves per-part cursor spans across
coalesced chunks). An `instanceId` change or `backend://events-dropped`
triggers re-hydration (`src/nsh-ui/src/backendResync.ts`) without clearing
events for other sessions.

*Retired 1.x React frontend (`src/web-ui`) record:* In the retired React UI,
`SessionStream` owned both the read fence and whether a read was in flight. A
read ended exactly once so completion, abandonment, supersession, and attachment
disposal made its old handle unable to affect a subsequent read. Returning to a
healthy projection woke pending-message consumers coalesced to the rendered
surface epoch; replayed lifecycle events established Turn ownership before newer
held events were released; changing Runtime process reset old ownership; and a
Session restore fenced only that Session so buffered events for other Sessions
were flushed rather than cleared.

### ACP execution authority

The ACP client on the executing host owns admission, cancellation, agent binding
and the conversation transcript. A repeated submission with the same Turn ID
and input returns its existing admission. The host accepts the input before
contacting the agent. If earlier history is missing, it persists the admission
and assigns the Turn's storage index after replay, before sending the prompt.
The host records ordered text, thoughts and tool events in the Session journal.
On completion it writes the terminal Turn to ordinary conversation history.
If that write fails, the view receives the recorded outcome and a storage warning.
The journal retains the Turn for a later save. Closing a view leaves the Turn
running on the host. A restarted host can recover partial output and report an unknown
outcome when the agent's terminal response was never recorded.

Views use the existing Session read fence and the optional
`executionProjection: "acp"` marker to hydrate history and execution state.
Older hosts keep their persisted-history path. Older frontends can still send
their checkpoints. The persistence owner protects the runtime-owned range of
ordinary ACP turns. Legacy turns and other session types keep their existing
checkpoint rules. Peer views observe the executing host's state. CLI Peer hosts
continue to report unsupported ACP client operations explicitly.

Switching views and reopening or reconnecting a client view read the host's live metadata snapshot
or the saved options. The last confirmed model and conversation are available
with the agent offline. Opening a session that has never saved agent options
attaches it once to obtain them, even if the user never opens the model picker.
Sending or explicitly opening the agent controls can also attach the original
session. Normal reattachment prefers the agent's advertised resume capability.
After an unconfirmed stop the host requires load before sending another prompt.
An agent with neither capability needs a new chat. The old chat keeps its
original binding and local history. If load is available, a known gap takes
priority over resume. The runtime registers its receiver before requesting
load and consumes the history through the response. With complete local
history it extracts only session metadata. With a known gap it matches
stable message IDs and unambiguous legacy history. Consecutive user chunks
without message IDs can represent one prompt or several. The saved prompts
decide where they split, using the text the agent was sent, which the host
keeps when it differs from the visible message. A split counts only when
exactly one placement of the saved prompts explains the replay. Otherwise
only stable IDs repair that replay. A local unsent turn has no position in
the agent's history, so an unanchored remote suffix leaves the gap open.
An unresolvable boundary is remembered together with the local history it
was tried against, so a later attach skips the full replay until that history
changes. An incomplete or still growing replay is not remembered. A load
retires its connection after 60 seconds without an update or 10 minutes
overall. The next attempt uses the saved binding, and the user's input remains
available.

An accepted turn whose prompt is not sent yet follows its own Turn ID. A stop,
a session release or a newer Turn ends it before the prompt reaches the
agent, including while the agent starts or the saved session loads. Releasing
a session waits for a load already in progress, so no replay writes history
after the session is deleted.

## Historical problem replaced by the 2.0 projection (retired 1.x `src/web-ui`)

In the retired 1.x React desktop UI (`src/web-ui`, deleted with the Tauri
shell), seven independent writers produced a Session's on-screen state:

| # | Retired 1.x writer | Entry point |
|---|---|---|
| 1 | Live agentic events | `AgenticEventListener` → `eventBatcher` |
| 2 | Disk hydrate | `loadSessionHistory` → `restore_session_view` |
| 3 | Windowed history | `load_session_turn_window` |
| 4 | Snapshot reconcile | `refreshPeerSessionSnapshot`, `replaceRunningSnapshot` |
| 5 | Journal snapshot replay | `dispatchExternal(snapshot.events)` |
| 6 | Interaction mailbox | `reconcilePendingUserQuestions` |
| 7 | Backfill delta | `load_session_event_backfill` |

None of them carried a position that the others could compare against, so every
pair needed its own conflict rule — the fourteen invariants formerly kept in
`src/web-ui/src/infrastructure/peer-device/README.md` (removed with that UI; see
Git history), written in terms of painted content rather than ordering
(`snapshotDropsProjectedTurnContent` counted rounds and progress entries;
`runtimeProjectionCaughtUp` looked for tool cards on screen). Adding writer 7
required new pairwise rules (7↔1, 7↔6) and showed why client-side multi-writer
heuristics do not scale.

In OpenBitFun 2.0, all seven React writer classes were deleted with `src/web-ui`.
`src/nsh-ui` never calls `restore_session_view`, `load_session_turn_window`, or
`load_session_event_backfill`; it reads projected state from
`get_session_transcript_view` (settled turns + `runningTurn` from
`SessionEventJournal`) and `get_session_interaction_mailbox`, and applies live
`agentic://*` events coalesced by `src/nsh-ui/src/textChunkCoalescer.ts`.

## Contract

### 1. Every write carries a position, and the projection never regresses

A write whose position is not ahead of what has been applied is **dropped, not
merged**. There is no operation that replaces projected content, so no writer
needs to prove it is not about to lose any.

Positions are per `(surface, session)`:

- **Runtime positions** — `(streamId, cursor)`, minted by the Host journal as
  each event enters its ordered delivery stream. `streamId` identifies the
  Runtime process; cursors from different `streamId`s are never comparable.
- **History positions** — turn ordinal within the persisted record. Immutable
  and totally ordered.

The two are not compared with each other. They cannot conflict, because of
invariant 2.

### 2. A Turn has exactly one writer, decided by whether it is executing

- An **executing** Turn is owned by the runtime stream. No persisted record,
  checkpoint, or snapshot of that Turn may write it.
- A **settled** Turn is owned by the persisted record. No live event may
  write it.
- A terminal event starts client settlement, but it is not proof that the
  terminal record is durable. Ownership transfers **once**, at the Runtime's
  post-persistence history fence, driven by position — never by inspecting
  what is on screen.

This is why history and live events cannot race: they are never both
authoritative for the same Turn. The persisted checkpoint of an executing Turn
is identity only; it names the Turn and carries none of its content.

Native Runtime completion is rebuilt from the complete generation journal under
the same per-Session mutation lock used by projected saves. A projected
checkpoint may contribute additive display metadata, but it cannot shorten
canonical text or thinking, remove a round or tool result, or turn a settled
record back into an executing one. Externally projected sessions such as ACP
remain owned by their external projection.

The generation journal also owns the relative order of its model rounds.
Checkpoints may contain only a suffix or scattered rounds; filling gaps by tail
append would place earlier tool calls after the final response. Merge metadata
by stable round ID, then restore journal order and chronological round indexes.
Keep prior generations ahead of the current generation and retain other rounds
absent from the journal beside their preceding shared round. Repeating the merge
must preserve order and all retained records. Completion timestamps and the
checkpoint's partial indexes are not evidence of execution order.

Native Turn completion also reconciles cumulative token usage from the executing
host's durable request ledger before publishing the settled record. The query
uses native request-attempt identities scoped to the Session and Turn, including
retries and recovered generations. Auxiliary tool calls and unattributed legacy
ledger rows do not enter the rate. Completion does not depend on a controller or
its last debounced save.
Ledger reads happen before the Session mutation lock. Missing or unreadable usage
retains the checkpoint, and unreadable data is logged without resetting it.
Later projected saves cannot reduce an already observed aggregate. Clients talking
to older hosts likewise retain a more complete live aggregate when adopting the
settled record. Unknown cache telemetry stays unknown. This does not change the
output-rate denominator or backfill historical Turns on read.

A client can miss the terminal event entirely, for example while disconnected or
rendering another device's sessions. A host read resolves this: the Runtime
commits the terminal record before leaving the processing state, so in 2.0
`get_session_transcript_view` marks the committed turn `settled: true` and omits
any stale `runningTurn` for that turn ID. (In the retired 1.x React UI,
`adoptHostSettledTurn` performed the equivalent client-side handoff with a
shape-neutral content guard.)

After the terminal record is committed, `SessionHistoryChanged` is the durable
fence. Local and remote surfaces re-read the affected tail Turn. Remote
Connect polling sends an optional authoritative `message_snapshot`, because an
already-counted assistant message can grow from a streamed prefix to its full
persisted content without changing message count. New clients accept the
snapshot; older clients continue to use the existing additive fields.

### 3. Identity is `(device, session)` by construction

Workspace paths and session ids repeat across machines, so device/origin
identity is part of session identity rather than an extra argument each feature
remembers to thread through. In OpenBitFun 2.0, `src/nsh-ui` keys every session,
running turn, status mark, and composer draft by `(deviceId, sessionId)`
(`sessionKey` in `src/nsh-ui/src/state.ts`) over Fleet's per-origin event
streams. (In the retired 1.x React UI, one `SessionStream` object owned the
position, pending queue, and projection per `(DeviceSurfaceId, SessionId)`.)

## Desktop UI selection and scene lifetime

The React desktop UI (`src/web-ui`) that owned session selection and scene tabs
(`FlowChatStore`, `sceneStore`, `SceneViewport`) was retired with the Tauri
shell. Its view-reconciliation rules remain the contract for the native
desktop UI (`src/nsh-ui`, see [`nsh-frontend.md`](nsh-frontend.md)) and every
other surface: a missing rendered turn or a closed tab is never evidence that a
persisted session was removed, loading/offline/failed records stay recoverable, and view
reconciliation does not delete persisted sessions, create replacement sessions,
or change the runtime state machine and remote wire contracts.

## Navigation activity and result receipts

In OpenBitFun 2.0, the NSH UI sidebar drives device, workspace, and session
activity from backend projections — `fleet_navigator` (fed by each runtime's
`FleetDigest`) and `list_persisted_sessions_page` — combined with live events
and host queue state in `src/nsh-ui/src/sessionStatusStore.ts`. Opening a
session acknowledges host-recorded unread receipts through `mark_session_seen`
rather than keeping client-local unread state. (The retired 1.x React UI's
`sessionNavStatusService` — which managed client-side 100 ms invalidation
coalescing and 15 s / 60 s liveness timers per surface — was deleted with
`src/web-ui`.)

The backend activity projection and metadata contract below remains active on
both Desktop and CLI hosts:

`list_persisted_sessions_page` has an additive `activities` response extension.
The normal page includes the activity of its rows. An optional `session_ids`
request selects at most 128 compact summaries without returning metadata rows.
Both Desktop and CLI Peer Host use `CoreAgentRuntimeCompatibility` to join the
metadata index with the existing Session manager, scheduler and interaction
mailboxes. Initial pages do not restore Sessions, read Turn/state sidecars, clone
full runtime Sessions or acquire transcript-attachment fences. Metadata index reads
still scale with the index size; the bounded batch limits transfer and runtime
projection work, not the storage index's deserialization cost.

The latest user-Turn identity, generation and outcome are maintained in optional
`SessionMetadata.lastTurn` alongside existing metadata writes. The existing
`recoveryEpoch` preserves the generation after recovery settles. Headless terminal
writes also mark the existing unread field. Re-saving a terminal checkpoint does
not revive an acknowledged result. The optional `lastTurn.recoveryPending` fact
distinguishes a resumable interruption from an ordinary cancelled Turn; older
summaries omit it. Runtime execution, persisted outcome/recovery and read receipt
are separate facts. Running, queued, permission/question waits and resumable
pauses remain visible regardless of reading. Completed, failed and cancelled
results are notifications and disappear after acknowledgement, without changing
their persisted outcome. Even a runtime `error` state is not itself an unread
notification. A stale transcript cannot override a supplied host outcome or a
known absence of recovery; a missing old recovery fact may use the matching
hydrated Turn.

Legacy rows lacking a latest-Turn fact (or the recovery fact for cancellation)
remain immediately listable. Their activities are omitted from the initial page
so the application synchronizer can schedule a targeted batch. Only that batch
lazily reads backward to the latest user-Turn file, skipping maintenance Turns.
It decodes identity/outcome fields without materializing message/tool payloads,
never loads runtime state and has two process-wide repair slots
(`SESSION_ACTIVITY_REPAIR_SLOTS`). The existing per-Session writer locks fence
metadata re-reading and repair, so a concurrent result, acknowledgement, rename
or deletion wins. Repair writes only the missing summary and preserves unread
state and timestamps; subsequent reads use the index. It never recreates unread
notifications for old results. Staged revert projections are not persisted over
the physical history. Unreadable entries keep their Session data and are omitted
individually, using the existing missing-activity retry/backoff path instead of
claiming an idle outcome.

Completion unread state belongs to a specific result. Viewports acknowledge
unread state only when the latest result is actually observed on the active
session; maintenance and local-command Turns do not replace the latest user
result or its receipt. A newer summary cannot be acknowledged by an older
transcript still on screen. Local acknowledgements survive overlapping summary
reads, and persisted acknowledgements compare Turn, generation, outcome and the
known recovery fact (with a finish-time compatibility guard for older clients).
Notification saves send only their owned metadata fields without loading the
metadata record first. CLI Peer Host's `save_session_metadata`
(`src/apps/cli/src/peer_host/commands/session.rs`) accepts notification fields
(`unreadCompletion`, `needsUserAttention`) as well as `titleMetadata`, and
returns `"CLI Peer Host supports only session notification and title metadata updates"`
for other fields.

Remote workspace scope stays with the existing host storage resolver. Remote
Connect/bot-started native Turns feed the same runtime events and persisted
summary. Peer surfaces remain isolated even when session IDs coincide. Detached
Dispatch rows use the existing target observer and permission source and are
excluded from native summary/persistence requests. Automated contract tests cover
these routing and race boundaries; they are not end-to-end evidence for live
remote hosts or native visual acceptance.

## Sources are not writers

Every source becomes a way of **obtaining positioned data**, applied through one
path:

| Source | Used by | Produces |
|---|---|---|
| `get_session_transcript_view` | Primary 2.0 NSH UI read (`src/nsh-ui/src/api.ts`) | Settled Turns (with `tool_detail: "summary"`, expanded on demand via `toolDetailStore.ts`) plus `runningTurn` (`streamId`, `cursor`, journaled `agentic://*` events) |
| Live `agentic://*` events over OBP | 2.0 NSH UI (`textChunkCoalescer.ts`) and other OBP clients | Ordered events at `(origin, originInstance, seq)` / runtime `(streamId, cursor)` |
| `get_session_interaction_mailbox` | 2.0 NSH UI (`userQuestionStore.ts`) and other clients | Revisioned state of pending questions and permissions for an executing Turn |
| `restore_session_view` / `load_session_turn_window` / `load_session_event_backfill` | Retained host commands (not called by `src/nsh-ui`) | Persisted turns, compacted runtime prefix, and positioned event backfill (`snapshotRequired` when contiguity cannot be proven) |

A snapshot is a prefix. A delta is a suffix. History is the older part of the
same order. None of them is a distinct kind of write.

## Retired 1.x React (`src/web-ui`) migration record

> **Historical record only:** The sections below documented the incremental
> migration of the 1.x React desktop UI (`src/web-ui`) onto `SessionStream`.
> That entire React UI — including `SessionStream`, `replaceRunningSnapshot`,
> `runtimeProjectionCaughtUp`, `prepareRuntimeTurnReplay`, `asRuntimeReplayTurn`,
> `markRuntimeSessionProjectionStale`, `beginRuntimeSessionAttachment`,
> `snapshotDropsProjectedTurnContent`, `isRunningSnapshotForwardProgress`,
> `persistedReadMayReplaceTurn`, and
> `src/web-ui/src/infrastructure/peer-device/README.md` — was deleted when
> `src/web-ui` was retired in OpenBitFun 2.0 and replaced by the NSH UI's
> backend-projected `get_session_transcript_view` path.

### What the 1.x migration deleted

| Removed 1.x heuristic | Replaced by |
|---|---|
| `replaceRunningSnapshot` | there is no replace operation (contract 1) |
| `runtimeProjectionCaughtUp` | the applied position is the answer (contract 1) |
| `prepareRuntimeTurnReplay` / `asRuntimeReplayTurn` | an executing Turn has one writer (contract 2) |
| `hasGap` / `projectionStale` / `markRuntimeSessionProjectionStale` | a position discontinuity is the gap |
| `beginRuntimeSessionAttachment` fence | the stream's own queue (contract 3) |
| manual `(DeviceSurfaceId, …)` threading | stream identity (contract 3) |

### Historical 1.x gaps and migration steps

In the 1.x React UI, `snapshotDropsProjectedTurnContent` and
`isRunningSnapshotForwardProgress` (inside `persistedReadMayReplaceTurn`) were
retained temporarily to cover hosts without a runtime projection and partial
windowed history reads while writers 1–7 migrated in five stages (position
algebra + `SessionStream`, runtime-stream writers, snapshot reconcile,
interaction mailbox, and settled history). In 2.0, `get_session_transcript_view`
projects settled turns and `runningTurn` on the host, retiring those client-side
merge heuristics altogether.

## Host contract

Backend hosts expose three reads over a Session's persisted history and runtime
event stream:

- **`get_session_transcript_view`** (`src/apps/desktop/src/api/transcript_view_api.rs`,
  primary 2.0 read used by `src/nsh-ui`) — projects settled turns once on the
  host (supporting `tool_detail: "summary"` with `detailOmitted` expanded on
  demand by `src/nsh-ui/src/toolDetailStore.ts`, plus `cursor` / `before_turn_index`
  paging) and attaches `runningTurn` built from `SessionEventJournal` via
  `running_turn_event_snapshot`, which `src/nsh-ui` replays and deduplicates
  against live `agentic://*` events (`src/nsh-ui/src/textChunkCoalescer.ts`).
- **`restore_session_view`** (retained host read; not called by `src/nsh-ui`) —
  returns persisted turns together with a compacted runtime projection and
  mailbox ending at a position.
- **`load_session_event_backfill`** (retained host read; not called by
  `src/nsh-ui`) — returns the append-only suffix after a position, or
  `snapshotRequired` when contiguity cannot be proven.

`SessionEventJournal` backs the running-turn snapshot and backfill reads. The
compacted projection answers "what does this Turn look like now"; the
append-only tail answers "what came after position N". Neither is allowed to
answer the other's question — that conflation is what made a gap something to
infer.

Peer ownership is a cancellation and bookkeeping boundary and never filters
these reads. A Turn started in a Host's own TUI is part of the Session every
attached surface projects.
