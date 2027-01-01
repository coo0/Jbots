import { formatCount, type ToolCallView } from "../../../format";
import { currentLocale } from "../../../i18n";
import { toolInputRecord } from "../../../toolPresentation";
import { teamMessages } from "./messages";

const kinds = {
  dispatch_team_task: "dispatch",
  review_team_task: "review",
  get_team_view: "view",
  report_team_task: "report",
} as const;
type TeamToolKind = typeof kinds[keyof typeof kinds];

export function teamToolKind(name: string): TeamToolKind | undefined {
  return Object.hasOwn(kinds, name) ? kinds[name as keyof typeof kinds] : undefined;
}

const labels = {
  "en-US": { dispatch: "Dispatch team tasks", review: "Review team deliveries", view: "Read team status", report: "Report team task", tasks: "Tasks", reviews: "Reviews", members: "Members", passed: "Technical review passed", returned: "Changes requested", progress: "Progress", blocked: "Blocker", delivery: "Delivery", failed: "Team tool failed", hiddenId: "[ID]" },
  "zh-CN": { dispatch: "派发团队任务", review: "技术验收团队交付", view: "查看团队状态", report: "汇报团队任务", tasks: "任务", reviews: "验收项", members: "成员", passed: "技术验收通过", returned: "退回修改", progress: "进度", blocked: "阻塞", delivery: "交付", failed: "团队工具执行失败", hiddenId: "[标识]" },
  "zh-TW": { dispatch: "派發團隊任務", review: "技術驗收團隊交付", view: "查看團隊狀態", report: "回報團隊任務", tasks: "任務", reviews: "驗收項目", members: "成員", passed: "技術驗收通過", returned: "退回修改", progress: "進度", blocked: "阻塞", delivery: "交付", failed: "團隊工具執行失敗", hiddenId: "[識別碼]" },
};

export function teamToolTitle(kind: TeamToolKind): string {
  return labels[currentLocale()][kind];
}

function record(value: unknown): Record<string, unknown> {
  return value && typeof value === "object" && !Array.isArray(value) ? value as Record<string, unknown> : {};
}

function text(value: unknown): string {
  if (typeof value !== "string") return "";
  const visible = value.trim();
  if (visible.startsWith("{") || visible.startsWith("[")) return "";
  return visible.replace(/[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}/gi, labels[currentLocale()].hiddenId);
}

function rows(value: unknown): Record<string, unknown>[] {
  return Array.isArray(value) ? value.map(record) : [];
}

export type TeamMemberName = (id: string) => string | undefined;

type TeamToolSummary = { target: string; lines: string[] };

export function teamToolSummary(call: ToolCallView, kind: TeamToolKind, memberName?: TeamMemberName, details = false): TeamToolSummary {
  const locale = currentLocale();
  const copy = labels[locale];
  const summary = (target = "", lines: string[] = []): TeamToolSummary => ({ target, lines: lines.filter(Boolean) });
  const count = (label: string, length: number) => `${label}: ${formatCount(length)}`;
  const join = (...parts: string[]) => parts.filter(Boolean).join(" · ");
  const member = (row: Record<string, unknown>) => text(row.memberName) ||
    (typeof row.memberId === "string" && memberName ? text(memberName(row.memberId)) : "");
  const status = call.status?.toLowerCase();
  if (call.error || call.success === false || status === "failed" || status === "error") {
    const result = toolInputRecord(call.result ?? call.resultForAssistant);
    const error = text(call.error) || text(result.error) || text(record(result.error).message) || text(result.message) ||
      text(call.result) || text(call.resultForAssistant) || copy.failed;
    return summary(error, [error]);
  }
  const input = toolInputRecord(call.input);
  switch (kind) {
    case "dispatch": {
      const tasks = Array.isArray(input.tasks) ? rows(input.tasks) : typeof input.objective === "string" ? [input] : [];
      const first = tasks[0];
      if (!first) return summary();
      return summary(tasks.length === 1 ? join(member(first), text(first.objective)) : join(count(copy.tasks, tasks.length), member(first)),
        details ? tasks.map(task => join(member(task), text(task.objective))) : []);
    }
    case "review": {
      const reviews = Array.isArray(input.reviews) ? rows(input.reviews) : typeof input.passed === "boolean" ? [input] : [];
      const completed = status === "completed" || (!status && call.success === true);
      const decision = (row: Record<string, unknown>) => completed && typeof row.passed === "boolean"
        ? (row.passed ? copy.passed : copy.returned) : "";
      const first = reviews[0];
      if (!first) return summary();
      return summary(reviews.length === 1 ? join(decision(first), text(first.note)) : count(copy.reviews, reviews.length),
        details ? reviews.map(review => join(decision(review), text(review.note))) : []);
    }
    case "view": {
      const result = toolInputRecord(call.result ?? call.resultForAssistant);
      if (!Array.isArray(result.members) || !Array.isArray(result.tasks)) return summary();
      const target = join(count(copy.members, result.members.length), count(copy.tasks, result.tasks.length));
      if (!details) return summary(target);
      const members = rows(result.members);
      const names = new Map(members.map(row => [row.memberId, text(row.name)] as const));
      return summary(target, [
        ...members.map(row => join(text(row.name), text(row.responsibility))),
        ...rows(result.tasks).map(row => {
          const spec = record(row.spec);
          const key = `jbots.team.state.${row.state}`;
          const state = Object.hasOwn(teamMessages[locale], key)
            ? teamMessages[locale][key as keyof typeof teamMessages[typeof locale]] : "";
          return join(names.get(spec.memberId) || member(spec), text(spec.objective), state, text(row.effectError));
        }),
      ]);
    }
    case "report": {
      const type = input.type;
      const label = type === "progress" || type === "blocked" || type === "delivery" ? copy[type] : "";
      const note = type === "delivery" ? text(input.summary) || text(input.note) : text(input.note) || text(input.summary);
      return summary(join(label, note), details ? [join(label, note)] : []);
    }
  }
}
