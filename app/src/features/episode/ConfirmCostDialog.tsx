import { Loader2 } from "lucide-react";
import { useTranslation } from "react-i18next";
import type { AppError } from "@/bindings";
import { CostBadge } from "@/components/CostBadge";
import {
  AlertDialog,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { Button } from "@/components/ui/button";
import { errorMessage } from "@/lib/ipc";
import { useFormatUsd } from "@/lib/money";
import { StoryboardError } from "./StoryboardError";

/** What is spent and held against the cap of the episode, in micro-dollars. */
export interface BudgetFigures {
  spent: number;
  reserved: number;
  cap: number;
}

interface ConfirmCostDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  seriesId: string;
  /** The estimated cost of the video step (video and lip-sync), `undefined` until it is known. */
  estimate: number | undefined;
  /** The estimate is being (re)computed: it cannot be confirmed yet. */
  estimating: boolean;
  /** Why the estimate could not be computed. */
  estimateError: AppError | null;
  /** What the episode has spent against its cap, to say whether the estimate fits. */
  budget: BudgetFigures | undefined;
  /** The validation is being sent. */
  pending: boolean;
  /** What the engine refused when it was asked to validate. */
  error: AppError | null;
  /** The user confirmed **this** amount: it is what the engine is given (constitution III). */
  onConfirm: (estimate: number) => void;
}

/**
 * The second pause (US4 scenario 5): the estimated cost of the video step is shown, and nothing
 * starts until the user confirms that very amount. The engine checks it again and refuses a
 * confirmation below its own estimate.
 */
export function ConfirmCostDialog({
  open,
  onOpenChange,
  seriesId,
  estimate,
  estimating,
  estimateError,
  budget,
  pending,
  error,
  onConfirm,
}: ConfirmCostDialogProps) {
  const { t } = useTranslation();
  const formatUsd = useFormatUsd();
  const projected =
    budget && estimate !== undefined ? budget.spent + budget.reserved + estimate : 0;
  const overCap = budget !== undefined && estimate !== undefined && projected > budget.cap;
  const ready = estimate !== undefined && !estimating && !pending;

  return (
    <AlertDialog open={open} onOpenChange={(next) => !pending && onOpenChange(next)}>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>{t("episode.storyboard.confirm.title")}</AlertDialogTitle>
          <AlertDialogDescription>{t("episode.storyboard.confirm.body")}</AlertDialogDescription>
        </AlertDialogHeader>

        <div className="flex flex-col gap-2 rounded-lg bg-muted/40 p-3 text-sm">
          <p className="text-muted-foreground">{t("episode.storyboard.confirm.estimate")}</p>
          {estimate !== undefined ? (
            <p className="flex items-center gap-2">
              <CostBadge micros={estimate} className="text-base" />
              {estimating ? (
                <Loader2 className="size-4 animate-spin text-muted-foreground" aria-hidden="true" />
              ) : null}
            </p>
          ) : estimateError ? (
            <p role="alert" className="text-destructive">
              {t("episode.storyboard.confirm.failed")} {errorMessage(t, estimateError)}
            </p>
          ) : (
            <p className="flex items-center gap-2 text-muted-foreground">
              <Loader2 className="size-4 animate-spin" aria-hidden="true" />
              {t("episode.storyboard.confirm.loading")}
            </p>
          )}
          {estimate === 0 ? <p>{t("episode.storyboard.confirm.free")}</p> : null}
          {budget && estimate !== undefined ? (
            <p className={overCap ? "text-destructive" : "text-muted-foreground"}>
              {overCap
                ? t("episode.estimate.overCap")
                : t("episode.estimate.projected", {
                    projected: formatUsd(projected),
                    cap: formatUsd(budget.cap),
                  })}
            </p>
          ) : null}
        </div>

        <StoryboardError error={error} seriesId={seriesId} />
        <AlertDialogFooter>
          <AlertDialogCancel asChild>
            <Button variant="outline" disabled={pending}>
              {t("common.cancel")}
            </Button>
          </AlertDialogCancel>
          <Button
            disabled={!ready}
            onClick={() => {
              if (estimate !== undefined) onConfirm(estimate);
            }}
          >
            {pending ? <Loader2 className="animate-spin" aria-hidden="true" /> : null}
            {t("episode.storyboard.confirm.submit", { cost: formatUsd(estimate ?? 0) })}
          </Button>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}
