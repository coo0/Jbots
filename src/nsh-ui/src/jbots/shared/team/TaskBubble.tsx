import { Text, View } from "nsh";
import type { TranscriptToolView } from "../../../api";
import { teamText } from "./messages";
import { currentLocale } from "../../../i18n";
import { palette, radii, space, textStyle } from "../../../theme";

const labels = {
  "zh-CN": { lead: "主管派发", analysis: "只读", code: "代码", scope: "范围", checks: "验收要求", progress: "已汇报进度", blocked: "已汇报阻塞", delivery: "已提交交付物", reported: "已汇报", failed: "汇报失败" },
  "zh-TW": { lead: "主管派發", analysis: "唯讀", code: "程式碼", scope: "範圍", checks: "驗收要求", progress: "已回報進度", blocked: "已回報阻塞", delivery: "已提交交付物", reported: "已回報", failed: "回報失敗" },
  "en-US": { lead: "Assigned by supervisor", analysis: "Read only", code: "Code", scope: "Scope", checks: "Acceptance criteria", progress: "Progress reported", blocked: "Blocker reported", delivery: "Delivery submitted", reported: "Reported", failed: "Report failed" },
};

type ReportTool = Pick<TranscriptToolView, "name" | "input" | "success" | "error"> & { status?: string };
export interface Assignment {
  title: string;
  objective: string;
  kind?: "analysis" | "code";
  scope: string[];
  checks: string[];
  revision?: { version: number; source: "lead" | "user"; feedback: string };
  report?: "progress" | "blocked" | "delivery" | "reported" | "failed";
}

const uuid = "[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}";
const member = new RegExp(`(?:^|/)jbots-team-member-${uuid}$`);
const attempt = new RegExp(`^jbots_team_(${uuid})_([1-9][0-9]*)$`);
const strings = (value: unknown): value is string[] => Array.isArray(value) && value.every(item => typeof item === "string");

export function assignmentOf(session: string | null, id: string, text: string, metadata?: unknown): Assignment | undefined {
  if (!id.startsWith("jbots_team_") || !session || !member.test(session)) return;
  const key = attempt.exec(id);
  if (!key) return;
  const card = (metadata as { jbotsTeamTask?: Partial<Assignment> } | undefined)?.jbotsTeamTask;
  if (card && typeof card.title === "string" && typeof card.objective === "string" &&
    (card.kind === "analysis" || card.kind === "code") && strings(card.scope) && strings(card.checks)) {
    const { title, objective, kind, scope, checks, revision } = card;
    if (revision && (revision.source === "lead" || revision.source === "user") && Number.isSafeInteger(revision.version) &&
      revision.version > 0 && typeof revision.feedback === "string" && revision.feedback.trim()) {
      return { title, objective, kind, scope, checks, revision };
    }
    // Transitional hosts may attach a revision receipt but still send the original task card.
    const receipt = (metadata as { jbotsTeamTurnReceipt?: { revision?: unknown } })?.jbotsTeamTurnReceipt;
    if (receipt?.revision && text.startsWith("**")) {
      const readable = assignmentOf(session, id, text);
      if (readable) return { ...readable, kind };
    }
    return { title, objective, kind, scope, checks };
  }
  // Summary reads can omit metadata. The readable fallback does not encode permissions.
  const heading = /^\*\*([\s\S]+?)\*\*\n\n([\s\S]+)$/.exec(text);
  if (heading) {
    const [body, checks] = heading[2].split("\n\n验收要求：\n- ");
    const [objective, scope] = body.split("\n\n范围：");
    return { title: heading[1], objective, scope: scope ? [scope] : [], checks: checks?.split("\n- ") ?? [] };
  }
  const prefix = `Team task ${key[1]} (attempt ${key[2]}). Objective: `;
  if (!text.startsWith(prefix)) return;
  const legacy = /^([\s\S]+?)\nRequest: ([\s\S]+?)\nWrite scope: (\[.*\])\nChecks: (\[.*\])\nUse relative paths in the Team workspace\. (This is a read-only task\.|Only scoped file edits are permitted; shell and Git tools are disabled\.) Report through the structured Team report channel; final text alone does not deliver the task\.$/.exec(text.slice(prefix.length));
  if (!legacy) return;
  try {
    const scope: unknown = JSON.parse(legacy[3]);
    const checks: unknown = JSON.parse(legacy[4]);
    if (strings(scope) && strings(checks)) return { title: legacy[2], objective: legacy[1], scope, checks,
      kind: legacy[5].startsWith("This") ? "analysis" : "code" };
  } catch { /* Preserve malformed historical messages in the original bubble. */ }
}

export function recordReport(task: Assignment, tool: ReportTool, live = false) {
  if (tool.name !== "report_team_task") return;
  if (tool.error || tool.success === false || tool.status === "error" || tool.status === "failed") task.report = "failed";
  else if ((live || tool.success === true) && tool.status === "completed") {
    const type = (tool.input as { type?: unknown } | undefined)?.type;
    task.report = type === "progress" || type === "delivery" || type === "blocked" ? type : "reported";
  }
}

export function TaskBubble(props: { task: Assignment }) {
  const copy = () => labels[currentLocale()];
  return <View testID="jbots-team-assignment" style={{ padding: space.md, gap: space.xs, borderRadius: radii.md,
    borderWidth: 1, borderColor: palette().borderSubtle, backgroundColor: palette().surfaceSubtle }}>
    <View style={{ flexDirection: "row", alignItems: "center", gap: space.sm }}>
      <Text style={textStyle("caption", { color: palette().accent })}>{copy().lead}</Text>
      <If when={props.task.kind}>{kind => <View style={{ borderRadius: radii.sm, backgroundColor: palette().accentSoft, paddingHorizontal: space.xs }}>
        <Text style={textStyle("micro", { color: palette().accent })}>{copy()[kind()]}</Text>
      </View>}</If>
    </View>
    <Text style={textStyle("label")}>{props.task.title}</Text>
    <Text style={textStyle("body")}>{props.task.objective}</Text>
    <If when={props.task.revision}>{revision => <>
      <Text style={textStyle("caption", { color: palette().accent })}>{teamText("received")}</Text>
      <If when={!props.task.objective.includes(revision().feedback)}>
        <Text style={textStyle("caption")}>{`${teamText(revision().source === "user" ? "returnedUser" : "returnedLead")} · v${revision().version}\n${revision().feedback}`}</Text>
      </If>
    </>}</If>
    <If when={props.task.scope.length > 0}><Text style={textStyle("caption")}>{`${copy().scope} · ${props.task.scope.join(", ")}`}</Text></If>
    <If when={props.task.checks.length > 0}><Text style={textStyle("caption")}>{`${copy().checks}\n• ${props.task.checks.join("\n• ")}`}</Text></If>
    <If when={props.task.report}>{report => <Text style={textStyle("caption", { color: report() === "failed" ? palette().danger : palette().textSecondary })}>{copy()[report()]}</Text>}</If>
  </View>;
}
