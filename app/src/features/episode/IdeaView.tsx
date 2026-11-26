import { useTranslation } from "react-i18next";
import type { AppError, Episode, Series } from "@/bindings";
import { EstimatePanel } from "./EstimatePanel";
import { ScriptJobStatus } from "./ScriptJobStatus";

interface IdeaViewProps {
  series: Series;
  episode: Episode;
  /** Why the script did not start when the episode was created, if it did not. */
  startError?: AppError | null;
}

/**
 * The first step: the idea the episode was created with, and, while the episode has no script,
 * where the writing of it is.
 */
export function IdeaView({ series, episode, startError }: IdeaViewProps) {
  const { t } = useTranslation();
  const names = episode.cast.map(
    (id) => (series.characters ?? []).find((character) => character.id === id)?.name ?? id,
  );
  const target = episode.targetDuration;

  return (
    <section
      aria-label={t("episode.steps.idea")}
      className="flex flex-col gap-4 rounded-xl bg-card p-4 ring-1 ring-foreground/10"
    >
      <h2 className="text-lg font-semibold tracking-tight">{t("episode.idea.title")}</h2>
      <dl className="grid gap-x-6 gap-y-3 text-sm sm:grid-cols-[10rem_minmax(0,1fr)]">
        <dt className="text-muted-foreground">{t("episode.idea.idea")}</dt>
        <dd className="whitespace-pre-wrap">{episode.idea}</dd>
        {episode.tone ? (
          <>
            <dt className="text-muted-foreground">{t("episode.idea.tone")}</dt>
            <dd>{episode.tone}</dd>
          </>
        ) : null}
        {target ? (
          <>
            <dt className="text-muted-foreground">{t("episode.idea.duration")}</dt>
            <dd>{t("episode.idea.durationValue", { min: target.minS, max: target.maxS })}</dd>
          </>
        ) : null}
        <dt className="text-muted-foreground">{t("episode.idea.cast")}</dt>
        <dd>{names.join(", ")}</dd>
      </dl>
      {episode.stage === "Idea" ? (
        <div className="flex flex-col gap-4 border-t pt-4">
          <ScriptJobStatus seriesId={series.id} episode={episode} startError={startError} />
          {/* What the script costs is shown before it is asked for again (FR-021). */}
          <EstimatePanel seriesId={series.id} episodeId={episode.id} className="max-w-sm" />
        </div>
      ) : null}
    </section>
  );
}
