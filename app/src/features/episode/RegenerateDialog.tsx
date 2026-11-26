import { Loader2 } from "lucide-react";
import { useEffect, useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { commands, type ModelRef, type ModelSpec, type Shot } from "@/bindings";
import { CostBadge } from "@/components/CostBadge";
import { NonCommercialBadge } from "@/components/NonCommercialBadge";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { NativeSelect } from "@/components/ui/native-select";
import { Textarea } from "@/components/ui/textarea";
import { Field } from "@/features/series/parts";
import { errorMessage, queryKeys, useCommandMutation, useCommandQuery } from "@/lib/ipc";
import { nonCommercialLicense } from "@/lib/license";
import { useFormatUsd } from "@/lib/money";
import { StoryboardError } from "./StoryboardError";
import { capabilityOf, type ElementKind, type VideoElementKind } from "./storyboard";
import { needsLipSync } from "./video";

/** How long the user stops typing before the estimate is asked again. */
const ESTIMATE_DEBOUNCE_MS = 300;

/** `value`, once it has stopped changing for `delayMs`. */
function useDebounced<T>(value: T, delayMs: number): T {
  const [settled, setSettled] = useState(value);
  useEffect(() => {
    const timer = setTimeout(() => setSettled(value), delayMs);
    return () => clearTimeout(timer);
  }, [value, delayMs]);
  return settled;
}

/** The value of an option of the model list: the provider and the model, which may hold `/`. */
function modelKey(spec: ModelSpec): string {
  return `${spec.provider}\u0000${spec.modelId}`;
}

interface RegenerateDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  seriesId: string;
  episodeId: string;
  shot: Shot;
  /** The position of the shot in the script, from 1. */
  number: number;
  /**
   * The element to make again: a voice or a key image (storyboard), a clip or a lip-sync (video).
   * A new clip or lip-sync **replaces** the one in use (the old one stays among the takes).
   */
  kind: ElementKind | VideoElementKind;
  /** For a voice: the service the voice of the speaker belongs to (a model must be one of it). */
  voiceProvider?: string | null;
  /**
   * For a voice: the model of that service the voice is bound to (the engines of the local voice
   * service are not interchangeable), when it is. Only that model can say it.
   */
  voiceModel?: string | null;
}

/**
 * Makes a new take of one element of a shot (FR-019): the user may write another instruction (or
 * another text to say) and pick another model, sees **what it will cost before confirming**
 * (FR-021, `element_estimate`), then confirms. The previous takes stay. If the identical request
 * was already paid for, the cache serves it and the dialog says so.
 */
export function RegenerateDialog({
  open,
  onOpenChange,
  seriesId,
  episodeId,
  shot,
  number,
  kind,
  voiceProvider,
  voiceModel,
}: RegenerateDialogProps) {
  const { t } = useTranslation();
  const formatUsd = useFormatUsd();
  const promptId = useId();
  const modelId = useId();
  const [prompt, setPrompt] = useState("");
  const [chosenModel, setChosenModel] = useState("");

  const capability = capabilityOf(kind);
  const models = useCommandQuery(
    queryKeys.catalog(capability),
    () => commands.catalogList(capability),
    { enabled: open },
  );
  const offered = (models.data ?? []).filter(
    (spec) =>
      kind !== "Voice" ||
      ((!voiceProvider || spec.provider === voiceProvider) &&
        (!voiceModel || spec.modelId === voiceModel)),
  );
  const chosen = offered.find((spec) => modelKey(spec) === chosenModel);
  // What will make the take: the model chosen, else the one the voice is bound to. Its licence
  // is said before the user confirms (FR-041).
  const license = nonCommercialLicense(
    chosen ?? (voiceModel && kind === "Voice" ? offered[0] : null),
  );
  const modelOverride: ModelRef | null = chosen
    ? { provider: chosen.provider, model: chosen.modelId }
    : null;

  // Only the text of a voice changes what it costs (a key image costs the same whatever the
  // instruction): the estimate follows it once the user pauses.
  const typed = kind === "Voice" ? prompt.trim() : "";
  const settledText = useDebounced(typed, ESTIMATE_DEBOUNCE_MS);
  const estimateText = settledText === "" ? null : settledText;
  const estimate = useCommandQuery(
    ["elementEstimate", episodeId, shot.id, kind, estimateText, modelOverride],
    () => commands.elementEstimate(seriesId, episodeId, shot.id, kind, estimateText, modelOverride),
    { enabled: open, staleTime: 0 },
  );
  const estimateIsCurrent = settledText === typed;
  // A new clip brings the lip-sync of its shot back with it: it is made again from the new clip
  // and billed in addition, so its price is shown with the clip's (FR-021).
  const lipsyncFollows = kind === "Video" && needsLipSync(shot);
  const lipsyncEstimate = useCommandQuery(
    ["elementEstimate", episodeId, shot.id, "LipSync", null, null],
    () => commands.elementEstimate(seriesId, episodeId, shot.id, "LipSync", null, null),
    { enabled: open && lipsyncFollows, staleTime: 0 },
  );
  const isClip = kind === "Video" || kind === "LipSync";

  const regenerate = useCommandMutation(
    () =>
      commands.elementRegenerate(
        seriesId,
        episodeId,
        shot.id,
        kind,
        prompt.trim() === "" ? null : prompt.trim(),
        modelOverride,
      ),
    { invalidates: [queryKeys.episode(episodeId), ["jobs"]] },
  );
  const outcome = regenerate.data;
  const canConfirm =
    estimate.data !== undefined && estimateIsCurrent && !regenerate.isPending && !outcome;

  return (
    <Dialog open={open} onOpenChange={(next) => !regenerate.isPending && onOpenChange(next)}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>{t(`episode.storyboard.regenerate.title.${kind}`)}</DialogTitle>
          <DialogDescription>
            {t("episode.script.shot", { number })} ·{" "}
            {t(
              isClip
                ? "episode.storyboard.regenerate.descriptionClip"
                : "episode.storyboard.regenerate.description",
            )}
          </DialogDescription>
        </DialogHeader>

        {outcome ? (
          <p role="status" className="rounded-lg bg-muted/40 p-3 text-sm">
            {outcome.cacheHitTake
              ? t(
                  isClip
                    ? "episode.storyboard.regenerate.cacheHitClip"
                    : "episode.storyboard.regenerate.cacheHit",
                )
              : t(
                  isClip
                    ? "episode.storyboard.regenerate.launchedClip"
                    : "episode.storyboard.regenerate.launched",
                  { cost: formatUsd(outcome.estimate) },
                )}
          </p>
        ) : (
          <>
            {kind === "LipSync" ? (
              <p className="text-sm text-muted-foreground">
                {t("episode.storyboard.regenerate.lipsyncHint")}
              </p>
            ) : (
              <Field
                label={t(`episode.storyboard.regenerate.prompt.${kind}`)}
                htmlFor={promptId}
                hint={t("episode.storyboard.regenerate.promptHint")}
              >
                <Textarea
                  id={promptId}
                  value={prompt}
                  rows={3}
                  onChange={(event) => setPrompt(event.target.value)}
                />
              </Field>
            )}
            <Field label={t("episode.storyboard.regenerate.model")} htmlFor={modelId}>
              <NativeSelect
                id={modelId}
                value={chosenModel}
                onChange={(event) => setChosenModel(event.target.value)}
              >
                <option value="">{t("episode.storyboard.regenerate.defaultModel")}</option>
                {offered.map((spec) => (
                  <option key={modelKey(spec)} value={modelKey(spec)}>
                    {nonCommercialLicense(spec)
                      ? `${spec.displayName} · ${t("license.nonCommercial")}`
                      : spec.displayName}
                  </option>
                ))}
              </NativeSelect>
              {license ? <NonCommercialBadge license={license} className="self-start" /> : null}
            </Field>

            <div className="flex flex-wrap items-center gap-2 text-sm">
              <span className="text-muted-foreground">
                {t("episode.storyboard.regenerate.estimate")}
              </span>
              {estimate.data !== undefined ? (
                <CostBadge micros={estimate.data} />
              ) : estimate.error ? (
                <span role="alert" className="text-destructive">
                  {errorMessage(t, estimate.error)}
                </span>
              ) : (
                <span className="flex items-center gap-1.5 text-muted-foreground">
                  <Loader2 className="size-4 animate-spin" aria-hidden="true" />
                  {t("episode.storyboard.regenerate.estimating")}
                </span>
              )}
            </div>
            {lipsyncFollows ? (
              <div className="flex flex-wrap items-center gap-2 text-sm">
                <span className="text-muted-foreground">
                  {t("episode.storyboard.regenerate.lipsyncFollows")}
                </span>
                {lipsyncEstimate.data !== undefined ? (
                  <CostBadge micros={lipsyncEstimate.data} />
                ) : lipsyncEstimate.error ? null : (
                  <Loader2
                    className="size-4 animate-spin text-muted-foreground"
                    aria-hidden="true"
                  />
                )}
              </div>
            ) : null}
            <StoryboardError error={regenerate.error} seriesId={seriesId} />
          </>
        )}

        <DialogFooter>
          {outcome ? (
            <Button onClick={() => onOpenChange(false)}>{t("common.close")}</Button>
          ) : (
            <>
              <Button
                variant="outline"
                disabled={regenerate.isPending}
                onClick={() => onOpenChange(false)}
              >
                {t("common.cancel")}
              </Button>
              <Button disabled={!canConfirm} onClick={() => regenerate.mutate()}>
                {regenerate.isPending ? (
                  <Loader2 className="animate-spin" aria-hidden="true" />
                ) : null}
                {t("episode.storyboard.regenerate.confirm", {
                  cost: estimate.data === undefined ? "…" : `≈ ${formatUsd(estimate.data)}`,
                })}
              </Button>
            </>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
