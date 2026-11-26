import { cn } from "cn";
import { CircleCheck, Columns2, RefreshCw, Video } from "lucide-react";
import { type ReactNode, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { commands, type Episode, type JobDto, type Series, type Shot, type Take } from "@/bindings";
import { JobStatus } from "@/components/JobStatus";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { pickFiles } from "@/features/series/files";
import { formatSeconds } from "@/features/series/violations";
import { errorMessage, queryKeys, useCommandMutation } from "@/lib/ipc";
import { ClipPlayer } from "./ClipPlayer";
import { CompareTakesDialog } from "./CompareTakesDialog";
import { RegenerateDialog } from "./RegenerateDialog";
import { StoryboardError } from "./StoryboardError";
import { activeTakeOf, hasOwnClip, takesOf, type VideoElementKind } from "./storyboard";
import { TakeCostBadge } from "./TakeCostBadge";
import { finalTakeOf, formatElapsed, needsLipSync, secondsSince, stepState } from "./video";

interface VideoShotCardProps {
  series: Series;
  episode: Episode;
  shot: Shot;
  /** The position of the shot in the script, from 1. */
  number: number;
  /** The jobs of the episode: the ones of this shot say where its clip and lip-sync are. */
  jobs: readonly JobDto[];
  /** The URL the media server gives a take file (relative to the episode folder). */
  urlOf: (file: string | null | undefined) => string | undefined;
}

/**
 * One shot of the video step, vertical like the video: the clip to watch (the lip-synced version
 * when there is one), then a line for the clip and, when its line is spoken on screen, a line
 * for the lip-sync. Each line says where the element is (live, from the job events), what it
 * cost, and what the user can do: make it again, compare the takes, bring their own clip.
 */
export function VideoShotCard({ series, episode, shot, number, jobs, urlOf }: VideoShotCardProps) {
  const { t, i18n } = useTranslation();
  const [regenerating, setRegenerating] = useState<VideoElementKind | null>(null);
  const [comparing, setComparing] = useState<VideoElementKind | null>(null);

  const keyframe = activeTakeOf(shot, "Keyframe");
  const final = finalTakeOf(shot);
  const poster = urlOf(keyframe?.file);
  const line = shot.line;
  const speaker = (series.characters ?? []).find((character) => character.id === line?.speaker);

  const refresh = { invalidates: [queryKeys.episode(episode.id), ["jobs"]] };
  const importClip = useCommandMutation(
    (path: string) => commands.takeImport(series.id, episode.id, shot.id, "Video", path),
    refresh,
  );
  const select = useCommandMutation(
    (variables: { kind: VideoElementKind; take: Take }) =>
      commands.takeSelect(series.id, episode.id, shot.id, variables.kind, variables.take.id),
    { ...refresh, onSuccess: () => setComparing(null) },
  );

  /** Asks for a file with the native dialog, then imports it: free, and at once the take in use. */
  async function importFile() {
    try {
      const [path] = await pickFiles("video", false);
      if (path) importClip.mutate(path);
    } catch (error) {
      toast.error(errorMessage(t, error));
    }
  }

  const clipState = stepState(shot, "Video", jobs);
  const lipsyncState = stepState(shot, "LipSync", jobs);
  const isWorking = (phase: string) =>
    phase === "waiting" || phase === "running" || phase === "attention";

  return (
    <article
      aria-label={t("episode.script.shot", { number })}
      className="flex flex-col gap-3 rounded-xl bg-card p-3 ring-1 ring-foreground/10"
    >
      <header className="flex flex-wrap items-center gap-2">
        <h3 className="text-sm font-semibold">{t("episode.script.shot", { number })}</h3>
        <Badge variant="outline">{t(`episode.script.framing.${shot.framing}`)}</Badge>
        <span className="ml-auto text-xs tabular-nums text-muted-foreground">
          {t("episode.script.seconds", {
            seconds: formatSeconds(shot.plannedDurationS, i18n.language),
          })}
        </span>
      </header>

      <div className="flex flex-col gap-2">
        {final ? (
          <ClipPlayer
            src={urlOf(final.file)}
            poster={poster}
            label={t("episode.video.card.player", { number })}
          />
        ) : (
          <div className="relative aspect-[9/16] w-full overflow-hidden rounded-lg bg-muted">
            {poster ? (
              <img
                src={poster}
                alt={t("episode.storyboard.card.keyframeAlt", { number })}
                className="size-full object-cover opacity-60"
              />
            ) : null}
            <p className="absolute inset-0 flex items-center justify-center p-3 text-center text-xs text-muted-foreground">
              {t("episode.video.card.noClip")}
            </p>
          </div>
        )}
        <div className="flex flex-wrap items-center gap-1.5">
          {final ? (
            <Badge variant="secondary">
              {t(
                final.kind === "LipSync"
                  ? "episode.video.card.final.lipsync"
                  : "episode.video.card.final.video",
              )}
            </Badge>
          ) : null}
          {hasOwnClip(shot) ? (
            <Badge variant="outline">{t("episode.video.card.ownClip")}</Badge>
          ) : null}
          {line?.offScreen ? (
            <Badge variant="outline">{t("episode.video.card.offScreen")}</Badge>
          ) : null}
        </div>
      </div>

      {line ? (
        <p className="flex flex-wrap items-baseline gap-x-2 rounded-lg bg-muted/40 px-3 py-2 text-sm">
          <strong className="font-semibold">{speaker?.name ?? line.speaker}</strong>
          <span>{line.text}</span>
        </p>
      ) : null}

      <StepLine
        kind="Video"
        state={clipState}
        takeCount={takesOf(shot, "Video").length}
        regenerateDisabled={isWorking(clipState.phase) || !keyframe}
        onRegenerate={() => setRegenerating("Video")}
        onCompare={() => {
          select.reset();
          setComparing("Video");
        }}
      >
        <Button
          size="sm"
          variant="outline"
          disabled={importClip.isPending}
          onClick={() => void importFile()}
        >
          <Video aria-hidden="true" />
          {t("episode.video.card.importClip")}
        </Button>
      </StepLine>
      {needsLipSync(shot) ? (
        <StepLine
          kind="LipSync"
          state={lipsyncState}
          takeCount={takesOf(shot, "LipSync").length}
          regenerateDisabled={isWorking(lipsyncState.phase) || !activeTakeOf(shot, "Video")}
          onRegenerate={() => setRegenerating("LipSync")}
          onCompare={() => {
            select.reset();
            setComparing("LipSync");
          }}
        />
      ) : null}
      <StoryboardError error={importClip.error} seriesId={series.id} />

      {regenerating ? (
        <RegenerateDialog
          open
          onOpenChange={(open) => !open && setRegenerating(null)}
          seriesId={series.id}
          episodeId={episode.id}
          shot={shot}
          number={number}
          kind={regenerating}
        />
      ) : null}
      {comparing ? (
        <CompareTakesDialog
          open
          onOpenChange={(open) => !open && setComparing(null)}
          seriesId={series.id}
          number={number}
          kind={comparing}
          takes={takesOf(shot, comparing)}
          activeId={activeTakeOf(shot, comparing)?.id}
          urlOf={urlOf}
          poster={poster}
          onSelect={(take) => select.mutate({ kind: comparing, take })}
          selecting={select.isPending}
          error={select.error}
        />
      ) : null}
    </article>
  );
}

interface StepLineProps {
  kind: VideoElementKind;
  state: ReturnType<typeof stepState>;
  /** How many takes the element has: two or more can be compared. */
  takeCount: number;
  regenerateDisabled: boolean;
  onRegenerate: () => void;
  onCompare: () => void;
  /** More actions of the element (bringing one's own clip). */
  children?: ReactNode;
}

/** One element of a shot (its clip, its lip-sync): where it is, what it cost, what can be done. */
function StepLine({
  kind,
  state,
  takeCount,
  regenerateDisabled,
  onRegenerate,
  onCompare,
  children,
}: StepLineProps) {
  const { t } = useTranslation();
  const label = t(`episode.video.card.line.${kind}`);

  return (
    <section aria-label={label} className="flex flex-col gap-1.5">
      <div className="flex items-center justify-between gap-2">
        <h4 className="text-xs font-semibold uppercase tracking-wide text-muted-foreground">
          {label}
        </h4>
        {state.take ? <TakeCostBadge take={state.take} /> : null}
      </div>
      <StepStatus state={state} />
      <div className="flex flex-wrap gap-1.5">
        <Button size="sm" variant="outline" disabled={regenerateDisabled} onClick={onRegenerate}>
          <RefreshCw aria-hidden="true" />
          {t(`episode.video.card.regenerate.${kind}`)}
        </Button>
        {children}
        {takeCount > 1 ? (
          <Button size="sm" variant="ghost" onClick={onCompare}>
            <Columns2 aria-hidden="true" />
            {t("episode.video.card.compare", { count: takeCount })}
          </Button>
        ) : null}
      </div>
    </section>
  );
}

/** The seconds since the job was created, counting on (a job that is going). */
function Elapsed({ since }: { since: string }) {
  const { t } = useTranslation();
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, []);
  return (
    <p className="text-xs tabular-nums text-muted-foreground">
      {t("episode.video.card.elapsed", { time: formatElapsed(secondsSince(since, now)) })}
    </p>
  );
}

/** The state of one element, in words: the job when there is one, else what the shot holds. */
function StepStatus({ state }: { state: ReturnType<typeof stepState> }) {
  const { t } = useTranslation();
  const { phase, job } = state;
  if (job) {
    return (
      <>
        <JobStatus job={job} />
        {phase === "running" ? <Elapsed since={job.createdAt} /> : null}
      </>
    );
  }
  const quiet = "text-xs text-muted-foreground";
  switch (phase) {
    case "done":
      return (
        <p className={cn("flex items-center gap-1.5 text-xs font-medium text-success")}>
          <CircleCheck className="size-3.5 shrink-0" aria-hidden="true" />
          <span>{t("episode.video.card.state.done")}</span>
        </p>
      );
    case "stale":
      return (
        <p className="text-xs font-medium text-warning">{t("episode.video.card.state.stale")}</p>
      );
    case "afterClip":
      return <p className={quiet}>{t("episode.video.card.state.afterClip")}</p>;
    default:
      return <p className={quiet}>{t("episode.video.card.state.todo")}</p>;
  }
}
