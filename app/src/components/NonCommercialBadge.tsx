import { cn } from "cn";
import { TriangleAlert } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Badge } from "@/components/ui/badge";

interface NonCommercialBadgeProps {
  /** The name of the licence of the model (`CC BY-NC 4.0`), given in the tooltip. */
  license: string;
  className?: string;
}

/**
 * « Usage non commercial » (FR-041): what the output of the model may not be used for, next to
 * every place a model or a voice of such a model is offered. The tooltip names the licence.
 */
export function NonCommercialBadge({ license, className }: NonCommercialBadgeProps) {
  const { t } = useTranslation();
  return (
    <Badge
      variant="outline"
      title={t("license.nonCommercialTitle", { license })}
      className={cn("border-warning/40 bg-warning/10 text-warning", className)}
    >
      <TriangleAlert aria-hidden="true" />
      {t("license.nonCommercial")}
    </Badge>
  );
}
