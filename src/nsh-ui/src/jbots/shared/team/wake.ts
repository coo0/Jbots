// Only the backend can mint this reserved, deterministic turn ID. Transcript
// summaries and live start events may omit the persisted jbotsTeamWakeReceipt.
const wakeTurn = /^jbots_lead_wake_[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/;

export function isTeamWakeTurn(turnId: string): boolean {
  return wakeTurn.test(turnId);
}
