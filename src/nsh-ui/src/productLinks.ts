// Read at use time: the desktop shell can import stores before installing its policy.
type Link = "home" | "help" | "feedback" | "repo" | "releases" | "license" | "phone" | "atlas";
type Service = "account" | "remote" | "market" | "skills" | "updates";
type Policy = Partial<Record<Link, string | null> & Record<Service, boolean>>;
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

export function hasProductPolicy(): boolean { return policy !== undefined; }

export function productService(key: Service): boolean {
  return policy === undefined || (policy[key] === true && (key !== "remote" || policy.account === true));
}

export function productLink(key: Link, upstream = ""): string {
  if (policy === undefined) return upstream;
  if (key === "phone" && !productService("remote")) return "";
  const value = policy[key];
  if (typeof value !== "string" || !value.trim()) return "";
  try {
    const url = new URL(value);
    if (value.toLowerCase().startsWith("https://") && url.protocol === "https:" && !url.username && !url.password && !/[\\\s?#]/.test(value)) return value.trim();
  } catch { /* Never fall back to the upstream site. */ }
  return "";
}
