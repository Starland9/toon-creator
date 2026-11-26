import { Loader2 } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import type { Episode, Series } from "@/bindings";
import { errorMessage } from "@/lib/ipc";
import { ExportPanel } from "./ExportPanel";
import { shotsOf, ZOOM_BOUNDS } from "./edit";
import { useEditUpdate, useTimeline } from "./editHooks";
import { Inspector } from "./Inspector";
import { MusicPanel } from "./MusicPanel";
import { PreviewPlayer, type SeekRequest } from "./PreviewPlayer";
import { Timeline } from "./Timeline";

interface EditViewProps {
  series: Series;
  episode: Episode;
}

/**
 * The montage step (US6): the episode laid out on a timeline with its preview, the inspector of the
 * selected shot and of the whole episode, the music, and the export. Nothing here costs money
 * except generating a music or a sound effect, whose price is shown first (FR-035): editing,
 * previewing and exporting again are free.
 */
export function EditView({ series, episode }: EditViewProps) {
  const { t } = useTranslation();
  const timeline = useTimeline(series.id, episode.id);
  const edit = useEditUpdate(series.id, episode.id);
  const [zoom, setZoom] = useState<number>(ZOOM_BOUNDS.initial);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [playhead, setPlayhead] = useState(0);
  const [seek, setSeek] = useState<SeekRequest | null>(null);
  const selected = shotsOf(episode).find((shot) => shot.id === selectedId) ?? null;

  function moveTo(time: number) {
    const clamped = Math.max(0, time);
    setPlayhead(clamped);
    setSeek((previous) => ({ time: clamped, nonce: (previous?.nonce ?? 0) + 1 }));
  }

  return (
    <div className="flex flex-col gap-6">
      <header className="flex flex-col gap-1">
        <h2 className="text-lg font-semibold tracking-tight">{t("episode.edit.title")}</h2>
        <p className="max-w-3xl text-sm text-muted-foreground">{t("episode.edit.intro")}</p>
      </header>

      <div className="grid gap-6 lg:grid-cols-[16rem_minmax(0,1fr)]">
        <PreviewPlayer
          seriesId={series.id}
          episodeId={episode.id}
          updatedAt={episode.updatedAt}
          seek={seek}
          onTime={setPlayhead}
        />
        <div className="flex min-w-0 flex-col gap-3">
          {timeline.data ? (
            <Timeline
              seriesId={series.id}
              episode={episode}
              timeline={timeline.data}
              zoom={zoom}
              onZoom={setZoom}
              selectedShotId={selectedId}
              onSelectShot={setSelectedId}
              playhead={playhead}
              onSeek={moveTo}
            />
          ) : timeline.error ? (
            <p role="alert" className="text-sm text-destructive">
              {errorMessage(t, timeline.error)}
            </p>
          ) : (
            <p className="flex items-center gap-2 text-sm text-muted-foreground">
              <Loader2 className="size-4 animate-spin" aria-hidden="true" />
              {t("episode.edit.loading")}
            </p>
          )}
        </div>
      </div>

      <div className="grid items-start gap-6 xl:grid-cols-2">
        <Inspector
          seriesId={series.id}
          series={series}
          episode={episode}
          shot={selected}
          onPatch={(patch) => edit.mutate(patch)}
          error={edit.error}
        />
        <MusicPanel
          seriesId={series.id}
          episode={episode}
          onPatch={(patch) => edit.mutate(patch)}
        />
      </div>

      <ExportPanel seriesId={series.id} episode={episode} />
    </div>
  );
}
