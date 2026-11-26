import { CircleCheck, Loader2, Play, RotateCw } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { commands, type Episode, type Series, type StoryboardValidation } from "@/bindings";
import { Button } from "@/components/ui/button";
import { Progress } from "@/components/ui/progress";
import { queryKeys, useCommandMutation, useCommandQuery } from "@/lib/ipc";
import { isActiveJob } from "@/lib/jobs";
import { BudgetBlockedDialog } from "./BudgetBlockedDialog";
import { ConfirmCostDialog } from "./ConfirmCostDialog";
import { useEpisodeEstimate, useEpisodeJobs, useTakeUrl } from "./hooks";
import { StoryboardError } from "./StoryboardError";
import { StoryboardShotCard } from "./StoryboardShotCard";
import { stageIndex } from "./script";
import { storyboardProgress, takesOf } from "./storyboard";

interface StoryboardViewProps {
  series: Series;
  /** An episode whose script is validated (or further along). */
  episode: Episode;
  /**
   * The storyboard was validated. `nextStep` tells why the video step could not start, `null`
   * when it did: the page keeps it, since it moves on to the next step.
   */
  onValidated?: (validation: StoryboardValidation) => void;
}

/**
 * The storyboard (US4, FR-015, FR-016, FR-019, FR-021): the voice and the key image of every
 * shot, with where each one is (the jobs run in the background, FR-025) and what the user can do
 * with it, then the second pause: validating asks to confirm the estimated cost of the video
 * step, the most expensive one. Everything that costs money is estimated before it starts, and
 * the spending cap is the engine's: when it refuses a generation, the dialog offers to raise it.
 */
export function StoryboardView({ series, episode, onValidated }: StoryboardViewProps) {
  const { t } = useTranslation();
  const shots = episode.script?.shots ?? [];
  const jobs = useEpisodeJobs(episode.id);
  const urlOf = useTakeUrl(series.id, episode.id);
  const budget = useEpisodeEstimate(series.id, episode.id).data;
  const [confirming, setConfirming] = useState(false);

  const progress = storyboardProgress(shots);
  const validated = stageIndex(episode.stage) > stageIndex("ScriptValidated");
  // Money is held by a job in progress, or by one that waits for the user's decision.
  const generating = jobs.some((job) => isActiveJob(job) || job.state === "needs_attention");
  const started =
    jobs.length > 0 ||
    shots.some((shot) => takesOf(shot, "Voice").length > 0 || takesOf(shot, "Keyframe").length > 0);
  const elements = progress.voices.total + progress.keyframes.total;
  const done = progress.voices.done + progress.keyframes.done;

  const generate = useCommandMutation(() => commands.storyboardGenerate(series.id, episode.id), {
    invalidates: [queryKeys.episode(episode.id), ["jobs"]],
  });

  // The video cost is asked each time the pause opens, so that what is confirmed is current.
  const videoEstimate = useCommandQuery(
    ["storyboardEstimate", episode.id],
    () => commands.storyboardEstimate(series.id, episode.id),
    { enabled: confirming, staleTime: 0, gcTime: 0 },
  );
  const validate = useCommandMutation(
    (confirmed: number) => commands.storyboardValidate(series.id, episode.id, confirmed),
    {
      invalidates: [queryKeys.episode(episode.id)],
      onSuccess: (validation) => {
        setConfirming(false);
        onValidated?.(validation);
      },
      // The estimate may have moved since it was shown: show the current one.
      onError: () => void videoEstimate.refetch(),
    },
  );

  return (
    <section aria-label={t("episode.storyboard.title")} className="flex flex-col gap-4">
      <header className="flex flex-col gap-4 rounded-xl bg-card p-4 ring-1 ring-foreground/10 lg:flex-row lg:items-start lg:justify-between">
        <div className="flex min-w-0 flex-1 flex-col gap-2">
          <h2 className="text-lg font-semibold tracking-tight">{t("episode.storyboard.title")}</h2>
          <p className="text-sm text-muted-foreground">{t("episode.storyboard.intro")}</p>
          <fieldset className="m-0 min-w-0 border-0 p-0">
            <legend className="sr-only">{t("episode.storyboard.progress.label")}</legend>
            <div className="flex flex-wrap gap-x-4 gap-y-1 text-sm tabular-nums">
              <span>{t("episode.storyboard.progress.voices", { ...progress.voices })}</span>
              <span>{t("episode.storyboard.progress.keyframes", { ...progress.keyframes })}</span>
            </div>
          </fieldset>
          {elements > 0 ? (
            <Progress
              value={(done / elements) * 100}
              aria-label={t("episode.storyboard.progress.label")}
              className="max-w-sm"
            />
          ) : null}
        </div>

        <div className="flex flex-col gap-2 lg:max-w-xs lg:items-end">
          <div className="flex flex-wrap gap-2 lg:justify-end">
            <Button
              type="button"
              variant="outline"
              disabled={progress.missing === 0 || generate.isPending}
              onClick={() => generate.mutate()}
            >
              {generate.isPending ? (
                <Loader2 className="animate-spin" aria-hidden="true" />
              ) : started ? (
                <RotateCw aria-hidden="true" />
              ) : (
                <Play aria-hidden="true" />
              )}
              {t(
                started
                  ? "episode.storyboard.generate.restart"
                  : "episode.storyboard.generate.start",
              )}
            </Button>
            {validated ? (
              <p className="flex items-center gap-1.5 text-sm font-medium text-success">
                <CircleCheck className="size-4" aria-hidden="true" />
                {t("episode.storyboard.validate.done")}
              </p>
            ) : (
              <Button
                type="button"
                disabled={!progress.complete || generating}
                onClick={() => {
                  validate.reset();
                  setConfirming(true);
                }}
              >
                {t("episode.storyboard.validate.button")}
              </Button>
            )}
          </div>
          <p className="text-xs text-muted-foreground lg:text-right">
            {validated
              ? null
              : !progress.complete
                ? t("episode.storyboard.validate.incomplete")
                : generating
                  ? t("episode.storyboard.validate.busy")
                  : null}
          </p>
        </div>
      </header>

      <StoryboardError error={generate.error} seriesId={series.id} />

      {shots.length === 0 ? (
        <p className="text-sm text-muted-foreground">{t("episode.storyboard.noShots")}</p>
      ) : (
        <div className="grid gap-4 sm:grid-cols-2 lg:grid-cols-3 xl:grid-cols-4">
          {shots.map((shot, index) => (
            <StoryboardShotCard
              key={shot.id}
              series={series}
              episode={episode}
              shot={shot}
              number={index + 1}
              jobs={jobs}
              urlOf={urlOf}
            />
          ))}
        </div>
      )}

      <ConfirmCostDialog
        open={confirming}
        onOpenChange={setConfirming}
        seriesId={series.id}
        estimate={videoEstimate.data}
        estimating={videoEstimate.isFetching}
        estimateError={videoEstimate.error}
        budget={budget}
        pending={validate.isPending}
        error={validate.error}
        onConfirm={(confirmed) => validate.mutate(confirmed)}
      />
      <BudgetBlockedDialog seriesId={series.id} episodeId={episode.id} />
    </section>
  );
}
