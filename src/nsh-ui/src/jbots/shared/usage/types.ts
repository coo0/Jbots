export type UsageConfig = {
  enabled: boolean;
  template: string;
  code: string;
  timeout: number;
  interval: number;
  display: string; // auto | hide | zero-based item index
  threshold?: number | null;
  userId?: string;
  accessToken?: string; // write only
  hasToken?: boolean;
};
export type UsageItem = {
  planName?: string | null;
  remaining?: number | null;
  total?: number | null;
  used?: number | null;
  unit?: string | null;
  extra?: string | null;
  resetsAt?: number | null; // epoch ms
};
export type UsageRow = {
  sourceId: string;
  modelIds: string[];
  name: string;
  template: string;
  items: UsageItem[];
  primary?: number | null;
  interval: number;
  observedAt?: number | null;
  expiresAt?: number | null;
  state: string; // ready | stale | pending | failed | auth | unsupported | expired
  severity: 'normal' | 'warning' | 'critical';
};
export type UsageTemplate = { id: string; code: string; sample: string };
export type UsageEditor = { config: UsageConfig; templates: UsageTemplate[] };
export type UsageTrial = { items: UsageItem[]; raw: string };
