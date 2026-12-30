import { designTokens } from "../../../generated/designTokens";
import { palette, resolvedScheme } from "../../../theme";
import type { numberFormatterAtLocale } from "../../../../../shared/i18n/formatNumber";
import type { UsageItem } from "./types";

const currencyDigits: Readonly<Record<string, number>> = { USD: 2, CNY: 2, EUR: 2, GBP: 2, JPY: 0 };

export function formatUsage(item: UsageItem, remaining: number, format: ReturnType<typeof numberFormatterAtLocale>, compact = false) {
  const unit = item.unit ?? "";
  const currency = Object.hasOwn(currencyDigits, unit) ? unit : undefined;
  const digits = currency ? currencyDigits[currency] : 2;
  const minor = 10 ** -digits;
  const tiny = remaining !== 0 && Math.abs(remaining) < minor;
  const print = (value: number, compact = false) => format(value, {
    ...(currency ? { style: "currency", currency, currencyDisplay: "narrowSymbol" } : {}),
    ...(compact ? { notation: "compact", maximumFractionDigits: 1 } : { minimumFractionDigits: currency ? digits : 0, maximumFractionDigits: digits }),
  }) + (currency || !unit ? "" : unit === "%" ? unit : ` ${unit}`);
  if (tiny) return `${remaining < 0 ? ">" : "<"}${print(Math.sign(remaining) * minor)}`;
  const label = print(remaining);
  return compact && label.length > 10 ? print(remaining, true) : label;
}

const BALANCE_LEVELS = [0, 50, 100, 200, 500, 1000, 10000];

export function balanceLayers(remaining: number) {
  const colors = designTokens[resolvedScheme()].skinPaintDefaults;
  const inks = [colors["color.status.danger.emphasis"], colors["color.identity.project.orange"],
    colors["color.identity.project.yellow"], colors["color.identity.project.green"],
    colors["color.identity.project.blue"], colors["color.identity.project.purple"], colors["color.identity.project.cyan"]];
  const amount = Math.max(0, remaining);
  const next = BALANCE_LEVELS.findIndex(limit => limit > amount);
  if (next < 0) return { fraction: 1, color: inks[inks.length - 1], base: palette().borderStrong };
  const low = BALANCE_LEVELS[next - 1];
  return {
    fraction: (amount - low) / (BALANCE_LEVELS[next] - low),
    color: inks[next - 1], base: inks[next - 2] ?? palette().borderStrong,
  };
}

export function balanceColor(item?: UsageItem) {
  const amount = item?.remaining;
  if (amount == null || !Number.isFinite(amount)) return palette().textMuted;
  const layers = balanceLayers(amount);
  // At a boundary the lower layer fills the entire ring. Zero still needs red text.
  return amount > 0 && layers.fraction === 0 ? layers.base : layers.color;
}
