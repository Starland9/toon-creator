import { cn } from "cn";
import { Clapperboard, Mic, Volume2 } from "lucide-react";
import { useEffect, useRef } from "react";
import { useTranslation } from "react-i18next";
import type { Episode, Segment, Shot, Timeline as TimelineData } from "@/bindings";
import { useSeriesAssetUrl } from "@/features/series/hooks";
import { clock, keyframeOf, shotNumber, shotsOf, tickStepS, ZOOM_BOUNDS } from "./edit";
import { useEpisodeAssetUrl } from "./editHooks";
import { span, TimelineTrack } from "./TimelineTrack";

interface TimelineProps {
  seriesId: string;
  episode: Episode;
  timeline: TimelineData;
  /** Pixels per second. */
  zoom: number;
  onZoom: (zoom: number) => void;
  /** The shot being edited. */
  selectedShotId: string | null;
  onSelectShot: (shotId: string) => void;
  /** Where the video is, in seconds. */
  playhead: number;
  /** The user moved the playhead. */
  onSeek: (seconds: number) => void;
}

/** How far a nudge of the keyboard moves the playhead, in seconds (a key of the slider). */
const SEEK_STEP_S = 0.1;

/**
 * The episode laid out in time (FR-029): the video segments (a thumbnail for each shot, the intro
 * and the end card marked apart), the voices, the music with the ranges where it is silent, the
 * sound effects and the subtitles. A click on a shot selects it; the ruler moves the playhead,
 * which follows the preview.
 */
export function Timeline({
  seriesId,
  episode,
  timeline,
  zoom,
  onZoom,
  selectedShotId,
  onSelectShot,
  playhead,
  onSeek,
}: TimelineProps) {
  const { t, i18n } = useTranslation();
  const scroller = useRef<HTMLDivElement>(null);
  const width = Math.max(1, Math.ceil(timeline.totalDurationS * zoom));
  const shots = shotsOf(episode);
  const shotOf = (shotId: string): Shot | undefined => shots.find((shot) => shot.id === shotId);
  const numberOf = (shotId: string) => shotNumber(episode, shotId);

  // The playhead stays in view while the video plays.
  useEffect(() => {
    const element = scroller.current;
    if (!element) return;
    const x = playhead * zoom;
    if (x < element.scrollLeft || x > element.scrollLeft + element.clientWidth - 24) {
      element.scrollLeft = Math.max(0, x - element.clientWidth / 3);
    }
  }, [playhead, zoom]);

  const ticks: number[] = [];
  const step = tickStepS(zoom);
  for (let at = 0; at <= timeline.totalDurationS; at += step) ticks.push(at);

  return (
    <section aria-label={t("episode.edit.timeline.label")} className="flex min-w-0 flex-col gap-2">
      <header className="flex flex-wrap items-center justify-between gap-3">
        <h3 className="text-base font-semibold tracking-tight">
          {t("episode.edit.timeline.title")}
        </h3>
        <span className="text-sm text-muted-foreground">
          {t("episode.edit.timeline.total", {
            time: clock(t, i18n.language, timeline.totalDurationS),
          })}
        </span>
        <label className="flex items-center gap-2 text-sm">
          {t("episode.edit.timeline.zoom")}
          <input
            type="range"
            min={ZOOM_BOUNDS.min}
            max={ZOOM_BOUNDS.max}
            step={ZOOM_BOUNDS.step}
            value={zoom}
            onChange={(event) => onZoom(Number(event.target.value))}
            className="w-32 accent-primary"
          />
        </label>
      </header>

      <div ref={scroller} className="overflow-x-auto pb-2">
        <div className="relative flex flex-col gap-1.5" style={{ width }}>
          <div className="relative h-6 border-b text-[10px] text-muted-foreground">
            {ticks.map((at) => (
              <span
                key={at}
                aria-hidden="true"
                className="pointer-events-none absolute top-0 h-full border-l pl-1"
                style={{ left: at * zoom }}
              >
                {t("episode.edit.tick", { value: at })}
              </span>
            ))}
            <input
              type="range"
              min={0}
              max={timeline.totalDurationS}
              step={SEEK_STEP_S}
              value={Math.min(playhead, timeline.totalDurationS)}
              aria-label={t("episode.edit.timeline.position")}
              aria-valuetext={t("episode.edit.timeline.playhead", {
                time: clock(t, i18n.language, playhead),
              })}
              onChange={(event) => onSeek(Number(event.target.value))}
              className={SCRUBBER}
            />
          </div>

          <TimelineTrack label={t("episode.edit.timeline.tracks.video")} width={width} height={64}>
            {timeline.segments.map((segment) => (
              <VideoSegment
                key={`${segment.startS}:${segment.kind.kind}`}
                seriesId={seriesId}
                episode={episode}
                segment={segment}
                shot={segment.kind.kind === "Shot" ? shotOf(segment.kind.shotId) : undefined}
                number={segment.kind.kind === "Shot" ? numberOf(segment.kind.shotId) : 0}
                zoom={zoom}
                selected={segment.kind.kind === "Shot" && segment.kind.shotId === selectedShotId}
                onSelect={() => {
                  if (segment.kind.kind !== "Shot") return;
                  onSelectShot(segment.kind.shotId);
                  onSeek(segment.startS);
                }}
              />
            ))}
          </TimelineTrack>

          <TimelineTrack label={t("episode.edit.timeline.tracks.voice")} width={width}>
            {timeline.voiceEvents.map((voice) => (
              <figure
                key={`${voice.shotId}:${voice.atS}`}
                aria-label={t("episode.edit.timeline.voiceOf", { number: numberOf(voice.shotId) })}
                title={shotOf(voice.shotId)?.line?.text}
                className="absolute top-5 bottom-2 flex items-center gap-1 overflow-hidden rounded bg-chart-2/25 px-1 text-[10px]"
                style={span(voice.atS, voice.durationS, zoom)}
              >
                <Mic className="size-3 shrink-0" aria-hidden="true" />
                <span className="truncate">{shotOf(voice.shotId)?.line?.text}</span>
              </figure>
            ))}
          </TimelineTrack>

          <TimelineTrack
            label={t("episode.edit.timeline.tracks.music")}
            width={width}
            empty={timeline.music ? undefined : t("episode.edit.timeline.noMusic")}
          >
            {timeline.music ? (
              <figure
                aria-label={t("episode.edit.timeline.musicOf", {
                  name: timeline.music.file.split("/").at(-1) ?? "",
                })}
                className="absolute top-5 bottom-2 left-0 flex items-center gap-1 overflow-hidden rounded bg-chart-4/25 px-1 text-[10px]"
                style={{ width }}
              >
                <Volume2 className="size-3 shrink-0" aria-hidden="true" />
                <span className="truncate">{timeline.music.file.split("/").at(-1)}</span>
                {timeline.music.muteRanges.map(([from, to]) => (
                  <span key={`${from}:${to}`} className={MUTED} style={span(from, to - from, zoom)}>
                    <span className="sr-only">
                      {t("episode.edit.timeline.muted", {
                        from: clock(t, i18n.language, from),
                        to: clock(t, i18n.language, to),
                      })}
                    </span>
                  </span>
                ))}
              </figure>
            ) : null}
          </TimelineTrack>

          <TimelineTrack
            label={t("episode.edit.timeline.tracks.sfx")}
            width={width}
            empty={timeline.sfxEvents.length === 0 ? t("episode.edit.timeline.noSfx") : undefined}
          >
            {timeline.sfxEvents.map((sfx) => (
              <button
                key={sfx.cueId}
                type="button"
                aria-label={t("episode.edit.timeline.sfxOf", { number: numberOf(sfx.shotId) })}
                title={sfx.file.split("/").at(-1)}
                onClick={() => onSelectShot(sfx.shotId)}
                className="absolute top-5 bottom-2 w-3 rounded-sm bg-chart-3 hover:bg-chart-3/80 focus-visible:outline-2 focus-visible:outline-ring"
                style={{ left: sfx.atS * zoom }}
              />
            ))}
          </TimelineTrack>

          <TimelineTrack
            label={t("episode.edit.timeline.tracks.subtitles")}
            width={width}
            empty={
              timeline.subtitles.length === 0 ? t("episode.edit.timeline.subtitlesOff") : undefined
            }
          >
            {timeline.subtitles.map((chunk) => (
              <button
                key={`${chunk.shotId}:${chunk.startS}`}
                type="button"
                onClick={() => onSelectShot(chunk.shotId)}
                className="absolute top-5 bottom-2 truncate rounded bg-warning/30 px-1 text-left text-[10px] hover:bg-warning/40 focus-visible:outline-2 focus-visible:outline-ring"
                style={span(chunk.startS, chunk.endS - chunk.startS, zoom)}
              >
                {chunk.words.map((word) => word.text).join(" ")}
              </button>
            ))}
          </TimelineTrack>

          <div
            aria-hidden="true"
            data-testid="playhead"
            className="pointer-events-none absolute inset-y-0 z-20 w-0.5 bg-primary"
            style={{ left: playhead * zoom }}
          />
        </div>
      </div>
      <p className="text-xs text-muted-foreground">{t("episode.edit.timeline.selectHint")}</p>
    </section>
  );
}

/** The scrubber over the ruler: a range input whose thumb is the thin line of the playhead. */
const SCRUBBER =
  "absolute inset-0 m-0 h-full w-full cursor-pointer appearance-none bg-transparent " +
  "[&::-moz-range-thumb]:h-6 [&::-moz-range-thumb]:w-1 [&::-moz-range-thumb]:rounded-none [&::-moz-range-thumb]:border-0 [&::-moz-range-thumb]:bg-primary " +
  "[&::-webkit-slider-thumb]:h-6 [&::-webkit-slider-thumb]:w-1 [&::-webkit-slider-thumb]:appearance-none [&::-webkit-slider-thumb]:rounded-none [&::-webkit-slider-thumb]:bg-primary";

/** The stripes over the part of the music bed that is silent (the intro and the end card). */
const MUTED =
  "absolute inset-y-0 bg-background/70 [background-image:repeating-linear-gradient(135deg,transparent_0_4px,var(--color-border)_4px_6px)]";

interface VideoSegmentProps {
  seriesId: string;
  episode: Episode;
  segment: Segment;
  shot: Shot | undefined;
  /** Its position in the script, from 1 (0 for the intro and the end card). */
  number: number;
  zoom: number;
  selected: boolean;
  onSelect: () => void;
}

/** One block of the video track: a shot (a button that selects it), the intro or the end card. */
function VideoSegment({
  seriesId,
  episode,
  segment,
  shot,
  number,
  zoom,
  selected,
  onSelect,
}: VideoSegmentProps) {
  const { t } = useTranslation();
  const kind = segment.kind;
  const keyframe = useEpisodeAssetUrl(
    seriesId,
    episode.id,
    shot ? keyframeOf(shot)?.file : undefined,
  );
  const brandingMedia = useSeriesAssetUrl(seriesId, kind.kind === "Shot" ? undefined : kind.media);
  const style = span(segment.startS, segment.durationS, zoom);

  if (kind.kind !== "Shot") {
    const name = t(
      kind.kind === "Intro" ? "episode.edit.timeline.intro" : "episode.edit.timeline.endCard",
    );
    return (
      <figure
        aria-label={name}
        data-kind={kind.kind === "Intro" ? "intro" : "endCard"}
        className="absolute top-5 bottom-1 overflow-hidden rounded-md border border-dashed border-primary/70 bg-primary/10"
        style={style}
      >
        {brandingMedia && kind.video ? (
          // A video intro or end card: its first frame, as a thumbnail.
          <video
            src={brandingMedia}
            preload="metadata"
            muted
            playsInline
            className="h-full w-auto max-w-none object-cover opacity-70"
          />
        ) : brandingMedia ? (
          <img
            src={brandingMedia}
            alt=""
            draggable={false}
            className="h-full w-auto max-w-none object-cover opacity-70"
          />
        ) : null}
        <span className="absolute inset-x-0 bottom-0 truncate bg-background/80 px-1 text-[10px] font-medium">
          <Clapperboard className="mr-1 inline size-3" aria-hidden="true" />
          {name}
        </span>
      </figure>
    );
  }

  return (
    <button
      type="button"
      aria-pressed={selected}
      aria-label={t("episode.edit.timeline.shot", { number })}
      data-kind="shot"
      onClick={onSelect}
      className={cn(
        "absolute top-5 bottom-1 overflow-hidden rounded-md border bg-card text-left",
        "focus-visible:outline-2 focus-visible:outline-ring hover:border-primary/60",
        selected && "border-primary ring-2 ring-primary",
      )}
      style={style}
    >
      {keyframe ? (
        <img
          src={keyframe}
          alt=""
          draggable={false}
          className="h-full w-auto max-w-none object-cover"
        />
      ) : null}
      <span className="absolute left-1 top-0.5 rounded bg-background/85 px-1 text-[10px] font-semibold">
        {number}
      </span>
    </button>
  );
}
