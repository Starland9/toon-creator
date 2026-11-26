import { Clapperboard, Loader2, Plus } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import type { EpisodeSummary, Series } from "@/bindings";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { errorMessage } from "@/lib/ipc";
import { useEpisodes } from "./hooks";
import { NewEpisodeDialog } from "./IdeaForm";

/**
 * « Épisodes »: the episodes of the series, the latest first, and the way to start a new one
 * (US3). An episode needs at least one character, so a series without one cannot start any.
 */
export function EpisodesTab({ series }: { series: Series }) {
  const { t } = useTranslation();
  const [creating, setCreating] = useState(false);
  const episodes = useEpisodes(series.id);
  const noCharacter = (series.characters ?? []).length === 0;
  const latestFirst = [...(episodes.data ?? [])].sort(
    (a, b) => Date.parse(b.createdAt) - Date.parse(a.createdAt),
  );

  return (
    <div className="flex flex-col gap-4">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h2 className="text-lg font-semibold tracking-tight">{t("episode.list.title")}</h2>
        <Button onClick={() => setCreating(true)} disabled={noCharacter}>
          <Plus aria-hidden="true" />
          {t("episode.list.new")}
        </Button>
      </div>
      {noCharacter ? (
        <p className="text-sm text-muted-foreground">{t("episode.list.needCharacter")}</p>
      ) : null}

      {episodes.data ? (
        latestFirst.length === 0 ? (
          <div className="flex flex-col items-start gap-3 rounded-xl border border-dashed p-8">
            <Clapperboard className="size-8 text-muted-foreground" aria-hidden="true" />
            <p className="text-muted-foreground">{t("episode.list.empty")}</p>
            <Button variant="secondary" onClick={() => setCreating(true)} disabled={noCharacter}>
              <Plus aria-hidden="true" />
              {t("episode.list.new")}
            </Button>
          </div>
        ) : (
          <ul className="flex flex-col gap-3">
            {latestFirst.map((episode) => (
              <li key={episode.id}>
                <EpisodeRow seriesId={series.id} episode={episode} />
              </li>
            ))}
          </ul>
        )
      ) : episodes.isError ? (
        <p role="alert" className="text-sm text-destructive">
          {errorMessage(t, episodes.error)}
        </p>
      ) : (
        <p className="flex items-center gap-2 text-sm text-muted-foreground">
          <Loader2 className="size-4 animate-spin" aria-hidden="true" />
          {t("common.loading")}
        </p>
      )}

      <NewEpisodeDialog series={series} open={creating} onOpenChange={setCreating} />
    </div>
  );
}

function EpisodeRow({ seriesId, episode }: { seriesId: string; episode: EpisodeSummary }) {
  const { t, i18n } = useTranslation();
  const created = new Intl.DateTimeFormat(i18n.language, { dateStyle: "medium" }).format(
    new Date(episode.createdAt),
  );
  return (
    <Link
      to={`/series/${seriesId}/episodes/${episode.id}`}
      className="flex flex-col gap-1.5 rounded-xl bg-card p-4 ring-1 ring-foreground/10 transition-colors hover:bg-accent/40 focus-visible:outline-2 focus-visible:outline-ring"
    >
      <span className="flex flex-wrap items-center gap-2">
        <span className="font-semibold tracking-tight">{episode.title}</span>
        <Badge variant="secondary">{t(`episode.stages.${episode.stage}`)}</Badge>
      </span>
      {episode.summary ? (
        <span className="line-clamp-2 text-sm text-muted-foreground">{episode.summary}</span>
      ) : null}
      <span className="text-xs text-muted-foreground">
        {t("episode.list.created", { date: created })}
      </span>
    </Link>
  );
}
