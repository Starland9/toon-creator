import { cn } from "cn";
import { useTranslation } from "react-i18next";
import { useFormatUsd } from "@/lib/money";

/** From this share of the cap on, the meter warns. */
const WARNING_RATIO = 0.8;
/** From this share of the cap on, no more generation fits. */
const EXCEEDED_RATIO = 1;

export type BudgetLevel = "ok" | "warning" | "exceeded";

interface BudgetFigures {
  /** Already paid, in micro-dollars. */
  spent: number;
  /** Committed to jobs in progress, in micro-dollars. */
  reserved: number;
  /** The spending cap of the episode, in micro-dollars. */
  cap: number;
}

/**
 * How close the committed money (spent + reserved) is to the cap. Display only: the cap itself
 * is enforced by the engine (constitution III), never by the UI.
 */
export function budgetLevel({ spent, reserved, cap }: BudgetFigures): BudgetLevel {
  const committed = spent + reserved;
  if (cap <= 0) return committed > 0 ? "exceeded" : "ok";
  const ratio = committed / cap;
  if (ratio >= EXCEEDED_RATIO) return "exceeded";
  if (ratio >= WARNING_RATIO) return "warning";
  return "ok";
}

const LEVEL_COLORS: Record<BudgetLevel, { spent: string; reserved: string; text: string }> = {
  ok: { spent: "bg-primary", reserved: "bg-primary/40", text: "text-muted-foreground" },
  warning: { spent: "bg-warning", reserved: "bg-warning/40", text: "text-warning" },
  exceeded: { spent: "bg-destructive", reserved: "bg-destructive/40", text: "text-destructive" },
};

function percentOf(part: number, cap: number): number {
  if (cap <= 0) return part > 0 ? 100 : 0;
  return Math.min(100, Math.max(0, (part / cap) * 100));
}

interface BudgetMeterProps extends BudgetFigures {
  className?: string;
}

/** The spending of an episode against its cap: a bar (spent, then reserved) and the figures. */
export function BudgetMeter({ spent, reserved, cap, className }: BudgetMeterProps) {
  const { t } = useTranslation();
  const formatUsd = useFormatUsd();
  const level = budgetLevel({ spent, reserved, cap });
  const colors = LEVEL_COLORS[level];
  const spentPercent = percentOf(spent, cap);
  const reservedPercent = Math.min(100 - spentPercent, percentOf(reserved, cap));

  return (
    <div className={cn("flex flex-col gap-1.5", className)}>
      {/* biome-ignore lint/a11y/useSemanticElements: a two-segment bar (spent + reserved) cannot be a native <meter> */}
      <div
        role="meter"
        aria-label={t("budget.meterLabel")}
        aria-valuemin={0}
        aria-valuemax={cap}
        aria-valuenow={spent + reserved}
        aria-valuetext={`${formatUsd(spent + reserved)} / ${formatUsd(cap)}`}
        data-level={level}
        className="flex h-2 w-full overflow-hidden rounded-full bg-muted"
      >
        <div
          data-testid="budget-spent"
          className={cn("h-full transition-all", colors.spent)}
          style={{ width: `${spentPercent}%` }}
        />
        <div
          data-testid="budget-reserved"
          className={cn("h-full transition-all", colors.reserved)}
          style={{ width: `${reservedPercent}%` }}
        />
      </div>
      <div className="flex flex-wrap items-baseline justify-between gap-x-3 text-xs text-muted-foreground">
        <span className="tabular-nums">
          {t("budget.spent")} {formatUsd(spent)}
          {reserved > 0 ? ` · ${t("budget.reserved")} ${formatUsd(reserved)}` : null}
        </span>
        <span className="tabular-nums">
          {t("budget.cap")} {formatUsd(cap)}
        </span>
      </div>
      {level === "ok" ? null : (
        <p className={cn("text-xs font-medium", colors.text)}>{t(`budget.level.${level}`)}</p>
      )}
    </div>
  );
}
