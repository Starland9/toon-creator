import { Loader2 } from "lucide-react";
import { useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { commands } from "@/bindings";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Field } from "@/features/series/parts";
import { useBudgetStore } from "@/lib/events";
import { queryKeys, useCommandMutation } from "@/lib/ipc";
import { MICROS_PER_USD, usdToMicros, useFormatUsd } from "@/lib/money";
import { StoryboardError } from "./StoryboardError";

interface BudgetBlockedDialogProps {
  seriesId: string;
  episodeId: string;
}

/**
 * « Plafond atteint » (FR-022): a generation was refused because it would go over the spending
 * cap of the episode (`budget://blocked`). Nothing was queued; the user either raises the cap
 * (`budget_raise`, the explicit action that unblocks it) or keeps it, then asks for the
 * generation again. The cap itself is the engine's: this only asks for the new amount.
 */
export function BudgetBlockedDialog({ seriesId, episodeId }: BudgetBlockedDialogProps) {
  const blocked = useBudgetStore((state) => state.blockedByEpisode[episodeId]);
  if (!blocked) return null;
  // Keyed by the refusal, so that the suggested amount follows the last one.
  return (
    <BlockedForm
      key={`${blocked.cap}:${blocked.spent}:${blocked.reserved}:${blocked.estimate}`}
      seriesId={seriesId}
      episodeId={episodeId}
      blocked={blocked}
    />
  );
}

function BlockedForm({
  seriesId,
  episodeId,
  blocked,
}: BudgetBlockedDialogProps & {
  blocked: { cap: number; spent: number; reserved: number; estimate: number };
}) {
  const { t } = useTranslation();
  const formatUsd = useFormatUsd();
  const inputId = useId();
  const dismiss = useBudgetStore((state) => state.dismiss);
  // Enough for what was refused, up to the next dollar.
  const suggested = Math.ceil(
    (blocked.spent + blocked.reserved + blocked.estimate) / MICROS_PER_USD,
  );
  const [amount, setAmount] = useState(String(suggested));
  const dollars = Number(amount);
  const valid =
    amount.trim() !== "" && Number.isFinite(dollars) && usdToMicros(dollars) > blocked.cap;

  const raise = useCommandMutation(
    () => commands.budgetRaise(seriesId, episodeId, usdToMicros(dollars)),
    {
      invalidates: [queryKeys.episode(episodeId)],
      onSuccess: () => dismiss(episodeId),
    },
  );

  return (
    <Dialog open onOpenChange={(open) => !open && !raise.isPending && dismiss(episodeId)}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>{t("budget.blocked.title")}</DialogTitle>
          <DialogDescription>
            {t("budget.blocked.body", {
              estimate: formatUsd(blocked.estimate),
              spent: formatUsd(blocked.spent),
              reserved: formatUsd(blocked.reserved),
              cap: formatUsd(blocked.cap),
            })}
          </DialogDescription>
        </DialogHeader>
        <Field
          label={t("budget.blocked.newCap")}
          htmlFor={inputId}
          hint={
            valid
              ? t("budget.blocked.hint")
              : t("budget.blocked.invalid", { cap: formatUsd(blocked.cap) })
          }
        >
          <Input
            id={inputId}
            type="number"
            inputMode="decimal"
            min={0}
            step={1}
            value={amount}
            aria-invalid={!valid}
            onChange={(event) => setAmount(event.target.value)}
          />
        </Field>
        <StoryboardError error={raise.error} seriesId={seriesId} />
        <DialogFooter>
          <Button variant="outline" disabled={raise.isPending} onClick={() => dismiss(episodeId)}>
            {t("common.cancel")}
          </Button>
          <Button disabled={!valid || raise.isPending} onClick={() => raise.mutate()}>
            {raise.isPending ? <Loader2 className="animate-spin" aria-hidden="true" /> : null}
            {t("budget.blocked.raise")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
