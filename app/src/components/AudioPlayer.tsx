import { cn } from "cn";
import { Pause, Play } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { formatSeconds } from "@/features/series/violations";

interface AudioPlayerProps {
  /** The URL of the sound (the media server of the workspace), `undefined` while it is not known. */
  src: string | undefined;
  /** What the play button is called for assistive technology (`Écouter la voix`). */
  label: string;
  /** The length of the sound in seconds, when it is known before it is loaded. */
  durationS?: number | null;
  className?: string;
}

/**
 * A small player for a sound of the workspace: a play / pause button, a progress line and the
 * length. It plays one sound; the browser decodes it, nothing is sent anywhere.
 */
export function AudioPlayer({ src, label, durationS, className }: AudioPlayerProps) {
  const { t, i18n } = useTranslation();
  const audio = useRef<HTMLAudioElement>(null);
  const [playing, setPlaying] = useState(false);
  const [progress, setProgress] = useState(0);
  const [loaded, setLoaded] = useState<number | null>(null);

  // Another sound (a new take was chosen): start from the top.
  // biome-ignore lint/correctness/useExhaustiveDependencies: `src` is what resets the player
  useEffect(() => {
    setPlaying(false);
    setProgress(0);
    setLoaded(null);
  }, [src]);

  const length = durationS ?? loaded;

  function toggle() {
    const element = audio.current;
    if (!element) return;
    if (playing) {
      element.pause();
      return;
    }
    setPlaying(true);
    // `play()` answers with a promise that rejects when the browser refuses (or the file is gone).
    Promise.resolve(element.play()).catch(() => setPlaying(false));
  }

  return (
    <div className={cn("flex items-center gap-2", className)}>
      <Button
        type="button"
        variant="outline"
        size="icon-sm"
        disabled={!src}
        aria-label={playing ? t("common.pause") : label}
        onClick={toggle}
      >
        {playing ? <Pause aria-hidden="true" /> : <Play aria-hidden="true" />}
      </Button>
      <div className="h-1 min-w-0 flex-1 overflow-hidden rounded-full bg-muted" aria-hidden="true">
        <div className="h-full bg-primary transition-[width]" style={{ width: `${progress}%` }} />
      </div>
      {length ? (
        <span className="shrink-0 text-xs tabular-nums text-muted-foreground">
          {formatSeconds(length, i18n.language)} s
        </span>
      ) : null}
      {/* biome-ignore lint/a11y/useMediaCaption: a spoken line has its text next to it */}
      <audio
        ref={audio}
        src={src}
        preload="metadata"
        onPlay={() => setPlaying(true)}
        onPause={() => setPlaying(false)}
        onEnded={() => {
          setPlaying(false);
          setProgress(0);
        }}
        onLoadedMetadata={(event) => {
          const seconds = event.currentTarget.duration;
          setLoaded(Number.isFinite(seconds) ? seconds : null);
        }}
        onTimeUpdate={(event) => {
          const { currentTime, duration } = event.currentTarget;
          setProgress(
            Number.isFinite(duration) && duration > 0 ? (currentTime / duration) * 100 : 0,
          );
        }}
      />
    </div>
  );
}
