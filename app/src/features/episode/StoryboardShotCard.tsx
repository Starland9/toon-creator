import { ImagePlus, Images, RefreshCw, Video } from "lucide-react";
import { type ReactNode, useState } from "react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { commands, type Episode, type JobDto, type Series, type Shot, type Take } from "@/bindings";
import { AudioPlayer } from "@/components/AudioPlayer";
import { JobStatus } from "@/components/JobStatus";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { pickFiles } from "@/features/series/files";
import { formatSeconds } from "@/features/series/violations";
import { errorMessage, queryKeys, useCommandMutation } from "@/lib/ipc";
import { RegenerateDialog } from "./RegenerateDialog";
import { StoryboardError } from "./StoryboardError";
import { staleKinds } from "./script";
import {
  activeTakeOf,
  type ElementKind,
  elementJob,
  hasOwnClip,
  isStale,
  takesOf,
} from "./storyboard";
import { TakeCarousel } from "./TakeCarousel";
import { TakeCostBadge } from "./TakeCostBadge";

interface StoryboardShotCardProps {
  series: Series;
  episode: Episode;
  shot: Shot;
  /** The position of the shot in the script, from 1. */
  number: number;
  /** The jobs of the episode: the ones of this shot say where its elements are. */
  jobs: readonly JobDto[];
  /** The URL the media server gives a take file (relative to the episode folder). */
  urlOf: (file: string | null | undefined) => string | undefined;
}

/** The stale flags that are not an element of this step: they are about the next one. */
const LATER_STALE = new Set(["video", "lipsync"]);

/**
 * One shot of the storyboard, vertical like the video: its key image, its line with who says it,
 * the voice to listen to, and for each element what it cost, where its job is, and what the user
 * can do (make it again, import their own, browse and choose between the takes).
 */
export function StoryboardShotCard({
  series,
  episode,
  shot,
  number,
  jobs,
  urlOf,
}: StoryboardShotCardProps) {
  const { t, i18n } = useTranslation();
  const [regenerating, setRegenerating] = useState<ElementKind | null>(null);
  const [browsing, setBrowsing] = useState<ElementKind | null>(null);

  const keyframe = activeTakeOf(shot, "Keyframe");
  const voice = activeTakeOf(shot, "Voice");
  const line = shot.line;
  const speaker = (series.characters ?? []).find((character) => character.id === line?.speaker);

  const refresh = { invalidates: [queryKeys.episode(episode.id)] };
  const importImage = useCommandMutation(
    (path: string) => commands.takeImport(series.id, episode.id, shot.id, "Keyframe", path),
    refresh,
  );
  const importClip = useCommandMutation(
    (path: string) => commands.takeImport(series.id, episode.id, shot.id, "Video", path),
    refresh,
  );
  const select = useCommandMutation(
    (variables: { kind: ElementKind; take: Take }) =>
      commands.takeSelect(series.id, episode.id, shot.id, variables.kind, variables.take.id),
    { ...refresh, onSuccess: () => setBrowsing(null) },
  );

  /** Asks for a file with the native dialog, then imports it: free, and at once the take in use. */
  async function importFile(kind: "image" | "video") {
    try {
      const [path] = await pickFiles(kind, false);
      if (!path) return;
      (kind === "image" ? importImage : importClip).mutate(path);
    } catch (error) {
      toast.error(errorMessage(t, error));
    }
  }

  const laterStale = staleKinds(shot).filter((kind) => LATER_STALE.has(kind));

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

      <section aria-label={t("episode.storyboard.card.keyframe")} className="flex flex-col gap-2">
        <div className="relative aspect-[9/16] w-full overflow-hidden rounded-lg bg-muted">
          {keyframe && urlOf(keyframe.file) ? (
            <img
              src={urlOf(keyframe.file)}
              alt={t("episode.storyboard.card.keyframeAlt", { number })}
              className="size-full object-cover"
            />
          ) : (
            <p className="flex size-full items-center justify-center p-3 text-center text-xs text-muted-foreground">
              {keyframe ? null : t("episode.storyboard.card.noKeyframe")}
            </p>
          )}
        </div>
        <ElementState
          shot={shot}
          kind="Keyframe"
          take={keyframe}
          jobs={jobs}
          onRegenerate={() => setRegenerating("Keyframe")}
          onBrowse={() => {
            select.reset();
            setBrowsing("Keyframe");
          }}
        >
          <Button
            size="sm"
            variant="outline"
            disabled={importImage.isPending}
            onClick={() => void importFile("image")}
          >
            <ImagePlus aria-hidden="true" />
            {t("episode.storyboard.card.importImage")}
          </Button>
          <Button
            size="sm"
            variant="outline"
            disabled={importClip.isPending}
            onClick={() => void importFile("video")}
          >
            <Video aria-hidden="true" />
            {t("episode.storyboard.card.importClip")}
          </Button>
        </ElementState>
        {hasOwnClip(shot) ? (
          <p className="text-xs text-muted-foreground">{t("episode.storyboard.card.ownClip")}</p>
        ) : null}
        <StoryboardError error={importImage.error ?? importClip.error} seriesId={series.id} />
      </section>

      {line ? (
        <>
          <p className="flex flex-wrap items-baseline gap-x-2 rounded-lg bg-muted/40 px-3 py-2 text-sm">
            <strong className="font-semibold">{speaker?.name ?? line.speaker}</strong>
            {line.emotion ? (
              <span className="text-xs text-muted-foreground">({line.emotion})</span>
            ) : null}
            {line.offScreen ? (
              <Badge variant="outline">{t("episode.script.offScreen")}</Badge>
            ) : null}
            <span>{line.text}</span>
          </p>
          <section aria-label={t("episode.storyboard.card.voice")} className="flex flex-col gap-2">
            {voice ? (
              <AudioPlayer
                src={urlOf(voice.file)}
                label={t("episode.storyboard.card.listen")}
                durationS={voice.media?.durationS}
              />
            ) : (
              <p className="text-xs text-muted-foreground">
                {t("episode.storyboard.card.noVoice")}
              </p>
            )}
            <ElementState
              shot={shot}
              kind="Voice"
              take={voice}
              jobs={jobs}
              onRegenerate={() => setRegenerating("Voice")}
              onBrowse={() => {
                select.reset();
                setBrowsing("Voice");
              }}
            />
          </section>
        </>
      ) : (
        <p className="text-xs text-muted-foreground">{t("episode.storyboard.card.silent")}</p>
      )}

      {laterStale.length > 0 ? (
        <p className="text-xs text-warning">
          {t("episode.script.stale", {
            kinds: laterStale.map((kind) => t(`episode.script.staleKind.${kind}`)).join(", "),
          })}
        </p>
      ) : null}

      {regenerating ? (
        <RegenerateDialog
          open
          onOpenChange={(open) => !open && setRegenerating(null)}
          seriesId={series.id}
          episodeId={episode.id}
          shot={shot}
          number={number}
          kind={regenerating}
          voiceProvider={speaker?.voice?.provider}
          voiceModel={speaker?.voice?.model}
        />
      ) : null}
      {browsing ? (
        <TakeCarousel
          open
          onOpenChange={(open) => !open && setBrowsing(null)}
          seriesId={series.id}
          kind={browsing}
          number={number}
          takes={takesOf(shot, browsing)}
          activeId={activeTakeOf(shot, browsing)?.id}
          urlOf={urlOf}
          onSelect={(take) => select.mutate({ kind: browsing, take })}
          selecting={select.isPending}
          error={select.error}
        />
      ) : null}
    </article>
  );
}

interface ElementStateProps {
  shot: Shot;
  kind: ElementKind;
  /** The take in use. */
  take: Take | undefined;
  jobs: readonly JobDto[];
  onRegenerate: () => void;
  onBrowse: () => void;
  /** More actions of the element (importing one's own). */
  children?: ReactNode;
}

/** What is known of one element of a shot, and what can be done with it. */
function ElementState({
  shot,
  kind,
  take,
  jobs,
  onRegenerate,
  onBrowse,
  children,
}: ElementStateProps) {
  const { t } = useTranslation();
  const job = elementJob(jobs, shot, kind);
  const working = job !== undefined && job.state !== "failed";
  const takes = takesOf(shot, kind);

  return (
    <>
      <div className="flex flex-wrap items-center gap-1.5">
        {take ? <TakeCostBadge take={take} /> : null}
        {take && isStale(shot, kind) ? (
          <Badge variant="outline" className="border-warning text-warning">
            {t("episode.storyboard.card.stale")}
          </Badge>
        ) : null}
      </div>
      {job ? <JobStatus job={job} /> : null}
      <div className="flex flex-wrap gap-1.5">
        <Button size="sm" variant="outline" disabled={working} onClick={onRegenerate}>
          <RefreshCw aria-hidden="true" />
          {t("episode.storyboard.card.regenerate")}
        </Button>
        {children}
        {takes.length > 1 ? (
          <Button size="sm" variant="ghost" onClick={onBrowse}>
            <Images aria-hidden="true" />
            {t("episode.storyboard.card.takes", { count: takes.length })}
          </Button>
        ) : null}
      </div>
    </>
  );
}
