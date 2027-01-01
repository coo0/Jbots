export interface Candidate { name: string; responsibility: string }

// The session composer carries only resources. Keep the original name / role pairs intact.
export function memberResources(payload: Record<string, unknown>): string[] {
  const metadata = (payload.displayMetadata ?? payload.display_metadata) as { members?: unknown } | undefined;
  const members = metadata?.members;
  if (members !== undefined) {
    if (!Array.isArray(members) || !members.every(m => typeof m?.name === "string" && typeof m?.responsibility === "string")) return [];
    return members.flatMap(m => [m.name, m.responsibility]);
  }
  const values = payload.resources;
  return Array.isArray(values) && values.length % 2 === 0 && values.every(value => typeof value === "string") ? values : [];
}

export function validSelection(members: Candidate[]): boolean {
  const names = new Set<string>();
  for (const { name, responsibility } of members) {
    if (!name || !responsibility || [...name].length > 120 || [...responsibility].length > 600 ||
      /\p{Cc}/u.test(name + responsibility) || names.has(name.toLowerCase())) return false;
    names.add(name.toLowerCase());
  }
  return names.size > 0;
}
