import { Clapperboard, Loader2, Play } from "lucide-react";
import { useEffect, useRef } from "react";
import { useTranslation } from "react-i18next";
import { commands } from "@/bindings";
import { Button } from "@/components/ui/button";
import { useRenderStore } from "@/lib/events";
import { useCommandMutation } from "@/lib/ipc";
import { useMediaUrl } from "@/lib/media";
import { EditError } from "./EditError";
import { useEditStore } from "./editStore";
import { RenderFailure, RenderProgress } from "./RenderStatus";

/** A request to move the playhead (a click on the ruler): `nonce` makes the same time count twice. */
export interface SeekRequest {
  time: number;
  nonce: number;
}

interface PreviewPlayerProps {
  seriesId: string;
  episodeId: string;
  /** When the episode was last written (ISO 8601): a preview older than that is out of date. */
  updatedAt: string;
  /** Where the user asked the video to go. */
  seek: SeekRequest | null;
  /** The playback position, as the video plays. */
  onTime: (seconds: number) => void;
}

/**
 * The preview (FR-030): a fast render of the episode (540 x 960), made on demand and played from
 * the local media server. It costs nothing. The playhead of the timeline follows the video, and
 * a click on the timeline moves it.
 */
export function PreviewPlayer({
  seriesId,
  episodeId,
  updatedAt,
  seek,
  onTime,
}: PreviewPlayerProps) {
  const { t } = useTranslation();
  const started = useEditStore((state) => state.previews[episodeId]);
  const remember = useEditStore((state) => state.rememberPreview);
  const render = useRenderStore((state) => (started ? state.renders[started.renderId] : undefined));
  const start = useCommandMutation(() => commands.previewRender(seriesId, episodeId), {
    onSuccess: (renderId) => remember(episodeId, renderId),
  });
  const cancel = useCommandMutation((renderId: string) => commands.renderCancel(renderId));
  const video = useRef<HTMLVideoElement>(null);

  // Between the answer of `preview_render` and its first `render://progress` there is no state
  // yet: the render is on its way all the same.
  const running =
    start.isPending || (started !== undefined && (!render || render.status === "running"));
  const finished = render?.status === "done" ? render : undefined;
  const file = useMediaUrl(finished?.outputPath);
  // The file is rewritten at each render: a new query string makes the browser read it again.
  const src = file && started ? `${file}?v=${started.startedAt}` : undefined;
  const outdated =
    src !== undefined && started !== undefined && Date.parse(updatedAt) > started.startedAt;

  useEffect(() => {
    if (seek && video.current) video.current.currentTime = seek.time;
  }, [seek]);

  return (
    <section aria-label={t("episode.edit.preview.title")} className="flex flex-col gap-3">
      <h3 className="text-base font-semibold tracking-tight">{t("episode.edit.preview.title")}</h3>
      {src ? (
        // biome-ignore lint/a11y/useMediaCaption: the subtitles are burned into the video
        <video
          ref={video}
          src={src}
          controls
          playsInline
          preload="metadata"
          aria-label={t("episode.edit.preview.video")}
          onTimeUpdate={(event) => onTime(event.currentTarget.currentTime)}
          className="aspect-[9/16] w-full rounded-lg bg-black"
        />
      ) : (
        <div className="flex aspect-[9/16] w-full flex-col items-center justify-center gap-2 rounded-lg border border-dashed bg-muted/40 p-4 text-center text-sm text-muted-foreground">
          <Clapperboard className="size-8" aria-hidden="true" />
          <p>{t("episode.edit.preview.empty")}</p>
        </div>
      )}
      {outdated ? (
        <p role="status" className="text-xs text-warning">
          {t("episode.edit.preview.outdated")}
        </p>
      ) : null}
      {running ? (
        <RenderProgress
          render={render}
          onCancel={() => started && cancel.mutate(started.renderId)}
          cancelling={cancel.isPending}
        />
      ) : (
        <>
          <Button type="button" variant="secondary" onClick={() => start.mutate()}>
            {start.isPending ? (
              <Loader2 className="animate-spin" aria-hidden="true" />
            ) : (
              <Play aria-hidden="true" />
            )}
            {t(src ? "episode.edit.preview.again" : "episode.edit.preview.generate")}
          </Button>
          <RenderFailure render={render} />
        </>
      )}
      <EditError error={start.error ?? cancel.error} />
      <p className="text-xs text-muted-foreground">{t("episode.edit.preview.free")}</p>
    </section>
  );
}
