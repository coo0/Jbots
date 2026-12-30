import type { UsageTemplate } from "../../shared/usage/types";

export type ScriptDrafts = Record<string, { code: string; beforeRestore?: string }>;

export function scriptCode(drafts: ScriptDrafts, template: UsageTemplate): string {
  return drafts[template.id]?.code ?? template.code;
}

export function restoreScript(drafts: ScriptDrafts, template: UsageTemplate): ScriptDrafts {
  const current = scriptCode(drafts, template);
  const undo = drafts[template.id]?.beforeRestore;
  return { ...drafts, [template.id]: undo === undefined
    ? { code: template.code, beforeRestore: current }
    : { code: undo } };
}

/** Adjust margins only; never parse as a program or rewrite whitespace inside literals. */
export function formatUsageCode(code: string): string {
  if (/[`\\]|\/\*/.test(code)) return code.trim();
  const lines = code.trimEnd().replace(/\r\n/g, "\n").split("\n").map(line => line.trimEnd());
  const first = lines.findIndex(Boolean);
  if (first < 0) return "";
  const content = lines.slice(first);
  const indent = content[0].match(/^[\t ]*/)?.[0] ?? "";
  let width = indent.length;
  for (const line of content) {
    if (!line) continue;
    let matches = 0;
    while (matches < width && line[matches] === indent[matches]) matches++;
    width = matches;
  }
  return content.map(line => line.slice(width)).join("\n");
}

// Arbitrary JavaScript can conceal credentials in strings, comments or fragments.
// Only host-provided public code may leave the editor. Re-emit its canonical bytes.
export function publicUsageTemplate(templates: UsageTemplate[], id: string, code: string): UsageTemplate | undefined {
  if (!["sub2api", "newapi", "general", "custom", "official"].includes(id)) return undefined;
  const candidate = templates.find(template => template.id === id && template.code.trim() !== "");
  return candidate && (candidate.code === code || formatUsageCode(candidate.code) === code) ? candidate : undefined;
}

export function exportUsageTemplate(templates: UsageTemplate[], id: string, code: string): string | undefined {
  const template = publicUsageTemplate(templates, id, code);
  return template && JSON.stringify({ version: 1, template: template.id, code: template.code }, null, 2);
}

export function importUsageTemplate(templates: UsageTemplate[], text: string): UsageTemplate | undefined {
  if (text.length > 64 * 1024) return undefined;
  try {
    const data = JSON.parse(text);
    if (!data || typeof data !== "object" || Object.keys(data).length !== 3 || data.version !== 1
      || typeof data.template !== "string" || typeof data.code !== "string") return undefined;
    return publicUsageTemplate(templates, data.template, data.code);
  } catch {
    return undefined;
  }
}

export function usageNumber(text: string): number | undefined {
  if (!/^\d+(?:\.\d+)?$/.test(text.trim())) return undefined;
  const value = Number(text);
  return Number.isFinite(value) ? value : undefined;
}
