import { Pause, Play } from "lucide-react";
import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";

/** The audio element that is playing: starting another one stops it. */
let playingNow: HTMLAudioElement | null = null;

/**
 * A button that plays an audio file of the media server and turns into « Pause » while it plays
 * (a sample of a designed voice, a music of the series). `label` names what is played, for the
 * screen readers (« Écouter l'échantillon 2 »); `url` is `undefined` until the server is known.
 */
export function AudioPlayButton({ url, label }: { url: string | undefined; label: string }) {
  const { t } = useTranslation();
  const audioRef = useRef<HTMLAudioElement>(null);
  const [playing, setPlaying] = useState(false);

  function toggle() {
    const audio = audioRef.current;
    if (!audio) return;
    if (playing) {
      audio.pause();
      return;
    }
    void audio.play()?.catch(() => setPlaying(false));
  }

  return (
    <>
      <Button
        type="button"
        size="sm"
        variant="outline"
        onClick={toggle}
        disabled={url === undefined}
        aria-label={playing ? t("series.audio.pause") : label}
      >
        {playing ? <Pause aria-hidden="true" /> : <Play aria-hidden="true" />}
        {playing ? t("series.audio.pause") : t("series.audio.play")}
      </Button>
      {/* biome-ignore lint/a11y/useMediaCaption: a voice sample or a music has nothing to caption */}
      <audio
        ref={audioRef}
        src={url}
        preload="none"
        className="hidden"
        onPlay={(event) => {
          if (playingNow && playingNow !== event.currentTarget) playingNow.pause();
          playingNow = event.currentTarget;
          setPlaying(true);
        }}
        onPause={() => setPlaying(false)}
        onEnded={() => setPlaying(false)}
      />
    </>
  );
}
