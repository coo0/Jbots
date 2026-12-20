// Read at use time: the desktop shell can import stores before installing its policy.
type Link = "home" | "help" | "feedback" | "repo" | "releases" | "license" | "phone" | "atlas";
type Policy = Partial<Record<Link, string | null>> & { updates?: boolean };
let policy: Policy | undefined;

export function installProductLinks(raw?: string): boolean {
  if (!raw) {
    policy = undefined;
    return true;
  }
  policy = {};
  try {
    policy = JSON.parse(raw) ?? {};
  } catch { /* Invalid independent builds keep all links disabled. */ }
  return policy?.updates === true;
}

export function productLink(key: Link, upstream = ""): string {
  if (policy === undefined) return upstream;
  const value = policy[key];
  if (typeof value !== "string" || !value.trim()) return "";
  try {
    const url = new URL(value);
    if ((url.protocol === "https:" || url.protocol === "http:") && !url.username && !url.password) return value.trim();
  } catch { /* Never fall back to the upstream site. */ }
  return "";
}
