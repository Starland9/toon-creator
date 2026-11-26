import { CircleCheck, Loader2, Play } from "lucide-react";
import { useTranslation } from "react-i18next";
import { commands, type Episode, type Series } from "@/bindings";
import { CostBadge } from "@/components/CostBadge";
import { Button } from "@/components/ui/button";
import { Progress } from "@/components/ui/progress";
import { useBudgetStore } from "@/lib/events";
import { queryKeys, useCommandMutation } from "@/lib/ipc";
import { BudgetBlockedDialog } from "./BudgetBlockedDialog";
import { useEpisodeEstimate, useEpisodeJobs, useTakeUrl } from "./hooks";
import { StoryboardError } from "./StoryboardError";
import { type StepId, stageIndex } from "./script";
import { VideoShotCard } from "./VideoShotCard";
import { budgetBlockedFrom, committedCost, videoProgress } from "./video";

interface VideoViewProps {
  series: Series;
  /** An episode whose storyboard is validated (or further along). */
  episode: Episode;
  /** Goes to another step of the episode (the montage, once every shot is ready). */
  onOpenStep?: (step: StepId) => void;
}

/**
 * The video step (US5, FR-017, FR-018, FR-019, FR-022, FR-025): the clip of every shot and, for a
 * line spoken on screen, its lip-sync, with where each one is (the jobs run in the background and
 * survive a restart: the screen only shows them, `job://updated` keeps it live), what has been
 * committed so far against what the step was estimated at, and what the user can do with a shot.
 *
 * The step starts by itself when the storyboard is validated (FR-014); « Continuer / relancer »
 * is `video_generate` again, which makes only what is missing (after the cap was raised, an
 * account topped up, a service connected). The cap is the engine's: when it refuses a job, the
 * dialog offers to raise it. Nothing is billed twice: what is already made is never asked again.
 */
export function VideoView({ series, episode, onOpenStep }: VideoViewProps) {
  const { t } = useTranslation();
  const shots = episode.script?.shots ?? [];
  const jobs = useEpisodeJobs(episode.id);
  const urlOf = useTakeUrl(series.id, episode.id);
  const budget = useEpisodeEstimate(series.id, episode.id).data;

  const progress = videoProgress(shots);
  const total = progress.videos.total + progress.lipsyncs.total;
  const done = progress.videos.done + progress.lipsyncs.done;
  const committed = committedCost(shots, jobs);
  // What the step is worth: what has been committed, plus what the engine still counts for it.
  const remaining = budget
    ? (budget.byCapability.Video ?? 0) + (budget.byCapability.LipSync ?? 0)
    : undefined;
  const reachedAssembly = stageIndex(episode.stage) >= stageIndex("Assembly");

  const generate = useCommandMutation(() => commands.videoGenerate(series.id, episode.id), {
    invalidates: [queryKeys.episode(episode.id), ["jobs"]],
    // The engine announces the cap (`budget://blocked`) before it answers; if that event did
    // not get here, the answer carries the same figures.
    onError: (error) => {
      const blocked = budgetBlockedFrom(episode.id, error);
      const store = useBudgetStore.getState();
      if (blocked && !store.blockedByEpisode[episode.id]) store.block(blocked);
    },
  });

  return (
    <section aria-label={t("episode.video.label")} className="flex flex-col gap-4">
      <header className="flex flex-col gap-4 rounded-xl bg-card p-4 ring-1 ring-foreground/10 lg:flex-row lg:items-start lg:justify-between">
        <div className="flex min-w-0 flex-1 flex-col gap-2">
          <h2 className="text-lg font-semibold tracking-tight">{t("episode.video.title")}</h2>
          <p className="text-sm text-muted-foreground">{t("episode.video.intro")}</p>
          <fieldset className="m-0 min-w-0 border-0 p-0">
            <legend className="sr-only">{t("episode.video.progress.label")}</legend>
            <div className="flex flex-wrap gap-x-4 gap-y-1 text-sm tabular-nums">
              <span>{t("episode.video.progress.videos", { ...progress.videos })}</span>
              <span>{t("episode.video.progress.lipsyncs", { ...progress.lipsyncs })}</span>
            </div>
          </fieldset>
          {total > 0 ? (
            <Progress
              value={(done / total) * 100}
              aria-label={t("episode.video.progress.label")}
              className="max-w-sm"
            />
          ) : null}
          <fieldset className="m-0 min-w-0 border-0 p-0">
            <legend className="sr-only">{t("episode.video.cost.label")}</legend>
            <div className="flex flex-wrap items-center gap-x-4 gap-y-1 text-sm">
              <span className="flex items-center gap-1.5">
                <span className="text-muted-foreground">{t("episode.video.cost.committed")}</span>
                <CostBadge micros={committed} kind="actual" />
              </span>
              {remaining !== undefined ? (
                <span className="flex items-center gap-1.5">
                  <span className="text-muted-foreground">{t("episode.video.cost.estimate")}</span>
                  <CostBadge micros={committed + remaining} kind="estimated" />
                </span>
              ) : null}
            </div>
          </fieldset>
        </div>

        {progress.missing > 0 ? (
          <div className="flex flex-col gap-2 lg:max-w-xs lg:items-end">
            <Button
              type="button"
              variant="outline"
              disabled={generate.isPending}
              onClick={() => generate.mutate()}
            >
              {generate.isPending ? (
                <Loader2 className="animate-spin" aria-hidden="true" />
              ) : (
                <Play aria-hidden="true" />
              )}
              {t("episode.video.continue.button")}
            </Button>
            {remaining !== undefined && remaining > 0 ? (
              <p className="flex items-center gap-1.5 text-xs text-muted-foreground">
                {t("episode.video.continue.remaining")}
                <CostBadge micros={remaining} />
              </p>
            ) : null}
            <p className="text-xs text-muted-foreground lg:text-right">
              {t("episode.video.continue.hint")}
            </p>
          </div>
        ) : null}
      </header>

      <StoryboardError error={generate.error} seriesId={series.id} />

      {reachedAssembly && progress.complete ? (
        <div
          role="status"
          aria-label={t("episode.video.ready.title")}
          className="flex flex-wrap items-center gap-3 rounded-xl border border-success/40 bg-success/10 p-4 text-sm"
        >
          <CircleCheck className="size-5 shrink-0 text-success" aria-hidden="true" />
          <p className="min-w-0 flex-1 font-medium">{t("episode.video.ready.message")}</p>
          {onOpenStep ? (
            <Button type="button" onClick={() => onOpenStep("montage")}>
              {t("episode.video.ready.open")}
            </Button>
          ) : null}
        </div>
      ) : null}

      {shots.length === 0 ? (
        <p className="text-sm text-muted-foreground">{t("episode.video.noShots")}</p>
      ) : (
        <div className="grid gap-4 sm:grid-cols-2 lg:grid-cols-3 xl:grid-cols-4">
          {shots.map((shot, index) => (
            <VideoShotCard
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

      <BudgetBlockedDialog seriesId={series.id} episodeId={episode.id} />
    </section>
  );
}
