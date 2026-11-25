import { cn } from "cn";
import { useTranslation } from "react-i18next";
import { Badge } from "@/components/ui/badge";
import { useFormatUsd } from "@/lib/money";

interface CostBadgeProps {
  /** The amount, in micro-dollars. */
  micros: number;
  /** An estimate (dashed, prefixed with `≈`) or a real cost (solid). Defaults to an estimate. */
  kind?: "estimated" | "actual";
  className?: string;
}

/** An amount of money, marked as an estimate or as what was really paid. */
export function CostBadge({ micros, kind = "estimated", className }: CostBadgeProps) {
  const { t } = useTranslation();
  const formatUsd = useFormatUsd();
  const estimated = kind === "estimated";

  return (
    <Badge
      variant={estimated ? "outline" : "secondary"}
      data-kind={kind}
      title={t(estimated ? "cost.estimated" : "cost.actual")}
      className={cn(
        "font-mono tabular-nums",
        estimated ? "border-dashed text-muted-foreground" : "font-medium",
        className,
      )}
    >
      {estimated ? `≈ ${formatUsd(micros)}` : formatUsd(micros)}
    </Badge>
  );
}
