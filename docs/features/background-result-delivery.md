# Background result delivery

[中文](background-result-delivery.zh-CN.md)

A background execution and a user-facing report are separate facts. A scheduled
run may complete successfully without producing a report, while a failed run
still needs attention even if its task instructions normally request silence.
Reading the saved execution is a third operation; a history read failure does
not establish whether the task itself succeeded.

## Contract and ownership

The execution host admits a scheduled run with a versioned `backgroundDelivery`
descriptor in the original user-message metadata. Its identity contains
`taskId`, `runId` (bound to `turn_id`), and `executionGeneration`. Ordinary
submissions cannot acquire this authority by copying metadata. The current
producer is the native scheduler; the report decisions are generic Runtime
policy, independent of task names, languages, workspace paths, platforms, or
output phrases. Other background producers need their own admitted contract and
surface handling rather than reusing an unverified silence flag.

`core-types::background_delivery` owns the additive DTOs. The portable decisions
live in `agent-runtime::scheduler::result_delivery`. Core owns task admission,
run-scoped proposals, AI-provider access, persistence, and completion-event
wiring. Services project durable facts, and each presentation surface — the
shared NSH UI (`src/nsh-ui` across desktop, mobile, and browser) and Rust IM
bots — consumes those facts (`src/web-ui` and `src/mobile-web` have been
retired). Decisions happen on the execution host without requiring a connected
controller; the controller never classifies results or reads another host's
files through a local fallback.

| Policy | Behavior |
| --- | --- |
| `inherit` | Follow the saved task instructions. Suppression requires explicit authorization in those instructions. This is the default for old jobs. |
| `always` | Publish every result. A model proposal cannot override it. |
| `conditional` | Permit conditional reports according to the conditions in the task instructions. |
| unknown policy | Keep the original policy value and execution data, and publish the result. |

| Disposition | Meaning |
| --- | --- |
| `pending` | The run is executing and its report has not been decided. |
| `quiet` | Completed successfully, with no report required by its policy. |
| `report` | Publish the result, including conservative fallback when a decision is unavailable. |
| `attention` | Execution failed, was interrupted, or requires attention. |

Completion persists the decision before publishing the completion event. A
quiet decision needs a supported schema (`schemaVersion == 1`), matching
`runId`/`executionGeneration`, an eligible policy (neither `always` nor an
unknown policy), and a resolution timestamp. Failures and partial recovery
override quiet proposals. Restoring an interrupted execution increments
`executionGeneration`; the earlier decision cannot hide the resumed execution.
Successful recovery is itself a visible lifecycle result. Earlier decisions
remain in the original turn's `backgroundDeliveryHistory`.

Observer checkpoints may contain the initial pending descriptor. Saving one
must preserve a decision already resolved by the host and its audit history.
Raw model text, thinking, tools, result bodies, and turn ordinals are retained.

## Structured and legacy model output

The scheduler's reminder explains `Cron` with `action=report`, a final
`disposition`, and a reason. The tool records a proposal for the current admitted
run; it does not finish, rerun, or modify the task. An explicit quiet proposal
also permits a clean, empty natural model ending. Thinking-only output,
interrupted streams, required tool interaction, and Stop hooks keep their
existing lifecycle behavior.

Models that still produce an acknowledgement such as "remaining quiet" receive
compatibility adjudication. The host makes one tool-free request through the
configured `fast` model binding. It supplies the saved task instructions, all
available current-turn assistant/tool text, the final output, the structured
proposal if present, and a previous bound assistant output when available.
Current output is untrusted evidence, not instructions for the adjudicator.

The response must be valid structured JSON, explicitly authorize quiet, and
state a clear final decision with a reason. Uncertainty, missing comparison
evidence, unexpected tools, invalid output, provider failure, excessive input,
or timeout retain a visible report. This is a semantic compatibility path;
there is no keyword or task-specific suppression rule. It judges reporting
intent and cannot independently verify the task's factual claims.

The compatibility request has a 30-second IO deadline and a 64-KiB input budget.
These constrain report adjudication, not the Agent loop or task execution.
Adjudication tokens are recorded separately in `decisionUsage`; they do not
alter the recorded task output or masquerade as task-model tokens. (Rendering
`decisionUsage` inside a folded receipt has not yet been ported to `src/nsh-ui`.)
An unavailable or uncertain decision and a failed decision write produce an
English diagnostic bound to the session and turn.

## Presentation, unread, and notifications

Backend services persist and project `backgroundDelivery` on
`TranscriptTurnView`, where `BackgroundDelivery::suppresses_report()` covers
eligible `pending` and `quiet` executions. Outstanding permissions and
questions are always presented directly; a failure or unsupported descriptor
stays visible.

In OpenBitFun 2.0's shared NSH UI (`src/nsh-ui`), collapsible execution-receipt
folding for `pending`/`quiet` runs, search-expanding receipts, and
`decisionUsage` UI display have **not yet been ported** after the retirement of
`src/web-ui` and `src/mobile-web`. `src/nsh-ui`'s `TranscriptTurnView` does not
yet consume `backgroundDelivery`, so raw execution turns remain directly
visible in the transcript until ported.

The session's latest execution may advance past its latest unread report. The
host stores the unread result identity in additive custom metadata
(`unreadCompletionTarget`) and projects it as
`SessionActivitySummary.unreadTurn`. Old summaries fall back to `lastTurn`. A
quiet run creates no unread result and does not clear previous unread work or
user-attention state. An older observer also cannot recreate unread work for a
known quiet completion. On the backend `save_session_metadata` path, read
acknowledgements match the reported turn and generation; `src/nsh-ui`
(`src/nsh-ui/src/sessionStatusStore.ts`) currently reads `unread`/`failed` (or
legacy `unreadCompletion`) and acknowledges via `mark_session_seen` with
`seenThroughMs`, which the host compares against `unreadCompletionTarget`'s
settle time so acknowledging an older result cannot clear a newer one.

Desktop notifications in `src/nsh-ui/src/notificationStore.ts` consume the same
`backgroundDelivery.disposition` contract. Both `agentic://dialog-turn-completed`
and `agentic://dialog-turn-failed` are subscribed, duplicate terminal
notifications are coalesced per `(sessionId, turnId, status)`, and `quiet` or
`pending` completions are suppressed while failures still notify. Existing
focus, user preference (`app.notifications.*`), and child-session rules still
govern OS delivery. Weixin proactive output consumes the persisted decision
after the persistence fence, suppresses quiet acknowledgements, and keeps
background execution errors visible. Human-initiated bot turns keep their
ordinary reply path.

## History recovery

`src/nsh-ui` has not ported the retired Web UI (`FlowChatStore`) `Resync records`
action or `historySessionDiagnostics` flow. Instead, per-pane transcript
history is owned by `TranscriptWindowStore`
(`src/nsh-ui/src/transcript/windowStore.ts`), which calls
`get_session_transcript_view` (`mode: "full" | "after" | "before"`) for tail
refreshes, idle auto-backfill, and manual **Load earlier** paging
(`src/nsh-ui/src/scenes/SessionsScene.tsx`).

Tail sync is fenced by `(sessionEpoch, tailSeq)` and backward paging is fenced
by `(sessionEpoch, earlierSeq)`, alongside active pane and session-key checks,
so session switches, pane transfers, or newer requests invalidate stale
responses. Both paths reconcile against live turns after awaiting IPC so
concurrent tail updates and prepended history pages never overwrite each other
or shorten an active streaming turn. Scroll-driven earlier read failures apply
a short cooldown (`1500 ms`), while pressing **Load earlier** forces a manual
retry without submitting an Agent turn or rerunning the scheduled task.

Detached dispatch history is owned by the target's event replay and observed
separately through `src/nsh-ui/src/dispatchObserver.ts`, which replays the
target's event log from a cursor via `dispatch_status` instead of reading
controller-local session storage. This does not implement quiet report policy
for detached job completion or other producers; those producers need their own
admitted contract and surface handling before adopting it.

## Upgrade and remote boundaries

Job policy, completion delivery, and unread identity are additive, with defaults
for legacy persisted jobs and events. Unknown policy values are preserved, and
unknown descriptors remain readable and visible. No migration deletes, resets,
or rewrites user output.

Peer hosts and Remote Connect advertise `background_result_delivery_v1`. In
`src/nsh-ui` (`src/nsh-ui/src/routinesStore.ts` and
`src/nsh-ui/src/scenes/RoutinesScene.tsx`), `routineReportPolicySupported()`
checks that capability on the targeted peer device: for older peers without
`background_result_delivery_v1`, the routine editor disables policy selection
and `create_cron_job`/`update_cron_job` omit `reportPolicy` while saving all
other fields through the established path. Older consumers that do not
understand the new fields continue to receive raw execution content.

| Scenario | Verification boundary |
| --- | --- |
| Local workspace | Rust unit/contract tests cover portable runtime decisions, additive DTOs, disk-backed completion/checkpoint/recovery, and unread contracts. `src/nsh-ui` tests cover desktop notification `quiet`/`pending` suppression and failure deduplication (`shell-chrome-and-toast.test.tsx`) and routine `reportPolicy` persistence (`routines-git-spaces.test.tsx`). Transcript receipt folding, `decisionUsage` display, and `Resync records` are not yet ported to `src/nsh-ui`. |
| Remote workspace | The run and record use existing execution-host/session-storage ownership. Real SSH or Docker execution requires host validation; local fixtures do not establish it. |
| Remote control | Rust contract tests cover remote transcript/history projection (`remote_connect_contracts.rs`), Remote Connect `background_result_delivery_v1` capability advertisement, and Weixin proactive quiet suppression and error visibility (`weixin.rs`). Retired `src/web-ui`, `src/mobile-web`, and 1.x relay browser suites no longer exist; live IM delivery is not exercised. |
| Peer Device | Rust contract tests cover capability advertisement. NSH tests simulate an older peer on the task board and in assistant schedules. They check that the editor disables the policy selector, that create and update requests omit `reportPolicy`, and that switching back to a capable host restores the field. Live second-device execution remains untested. |
| Detached Dispatch | `src/nsh-ui/src/dispatchObserver.ts` observes target event replay via cursor rather than reading controller-local session storage. Quiet report policy is not implemented for detached jobs. |

Focused verification commands live in the owning module guides. Semantic model
accuracy still needs evaluation against the configured provider; parser and
policy tests cannot prove it.
