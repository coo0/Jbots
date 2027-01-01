import { currentLocale } from "../../../i18n";

const en = {
  single: "Add team member", batch: "Build team", selected: "Selected", edit: "Edit", done: "Done",
  name: "Member name", role: "Responsibility", add: "Add member", cancel: "Cancel", confirm: "Confirm addition",
  submit: "Add {{count}} members", one: "Add 1 member", local: "Review this request on the host desktop.",
  invalid: "Use unique names (1–120 characters) and responsibilities (1–600), without control characters.",
  incomplete: "Incomplete member list. Cancel and request a new proposal.",
};
const messages = {
  "en-US": en,
  "zh-CN": {
    single: "添加团队成员", batch: "组建团队", selected: "已选", edit: "编辑", done: "完成",
    name: "成员名称", role: "职责", add: "添加成员", cancel: "取消", confirm: "确认添加",
    submit: "添加 {{count}} 名成员", one: "添加 1 名成员", local: "请在发起请求的电脑上确认。",
    invalid: "名称须唯一（1–120 字），职责为 1–600 字，均不能含控制字符。",
    incomplete: "成员名单不完整，请取消并重新发起。",
  },
  "zh-TW": {
    single: "新增團隊成員", batch: "組建團隊", selected: "已選", edit: "編輯", done: "完成",
    name: "成員名稱", role: "職責", add: "新增成員", cancel: "取消", confirm: "確認新增",
    submit: "新增 {{count}} 名成員", one: "新增 1 名成員", local: "請在發起請求的電腦上確認。",
    invalid: "名稱須唯一（1–120 字），職責為 1–600 字，均不能含控制字元。",
    incomplete: "成員名單不完整，請取消並重新發起。",
  },
} satisfies Record<string, typeof en>;

export function approvalText(key: keyof typeof en, count = ""): string {
  return messages[currentLocale()][key].replace("{{count}}", count);
}
