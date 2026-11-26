import { useTranslation } from "react-i18next";
import type { Take } from "@/bindings";
import { CostBadge } from "@/components/CostBadge";
import { Badge } from "@/components/ui/badge";
import { takeCost } from "./storyboard";

/** What a take cost: the amount (what was paid, or the estimate), or that it was free and why. */
export function TakeCostBadge({ take }: { take: Take }) {
  const { t } = useTranslation();
  const cost = takeCost(take);
  if ("free" in cost) {
    return <Badge variant="secondary">{t(`episode.storyboard.card.origin.${cost.free}`)}</Badge>;
  }
  return <CostBadge micros={cost.micros} kind={cost.kind} />;
}
