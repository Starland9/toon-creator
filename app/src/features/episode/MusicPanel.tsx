import { Music2, Trash2 } from "lucide-react";
import { useId } from "react";
import { useTranslation } from "react-i18next";
import { commands, type EditPatch, type Episode } from "@/bindings";
import { AudioPlayer } from "@/components/AudioPlayer";
import { Button } from "@/components/ui/button";
import { Section } from "@/features/series/parts";
import { mediaFileOf, mediaLabel } from "./edit";
import { useEpisodeAssetUrl } from "./editHooks";
import { GenerateSound } from "./GenerateSound";
import { ImportSound } from "./ImportSound";

/** How long a generated music lasts at first, in seconds. */
const DEFAULT_MUSIC_SECONDS = 30;

interface MusicPanelProps {
  seriesId: string;
  episode: Episode;
  /** Saves a decision (`edit_update`). */
  onPatch: (patch: EditPatch) => void;
}

/**
 * The music of the episode (FR-031, FR-032a): the one it has (a music of the series is attached at
 * creation, for free), which can be listened to, kept or removed, then changed by importing a file
 * (the rights must be confirmed) or generating one (the cost is shown first). The music is lowered
 * under the voices by the render when « ducking » is on.
 */
export function MusicPanel({ seriesId, episode, onPatch }: MusicPanelProps) {
  const { t } = useTranslation();
  const duckingId = useId();
  const music = episode.edit?.music ?? null;
  const file = music ? mediaFileOf(episode, music.media) : undefined;
  const url = useEpisodeAssetUrl(seriesId, episode.id, file);

  return (
    <Section title={t("episode.edit.music.title")} description={t("episode.edit.music.intro")}>
      <div className="flex flex-col gap-3">
        <h4 className="text-sm font-medium">{t("episode.edit.music.current")}</h4>
        {music ? (
          <div className="flex flex-col gap-3 rounded-lg bg-muted/40 p-3">
            <p className="flex items-center gap-2 text-sm">
              <Music2 className="size-4 shrink-0" aria-hidden="true" />
              <span className="truncate font-medium">{mediaLabel(episode, music.media)}</span>
            </p>
            <AudioPlayer src={url} label={t("episode.edit.music.play")} />
            <div className="flex flex-wrap items-center justify-between gap-2">
              <label htmlFor={duckingId} className="flex items-center gap-2 text-sm">
                <input
                  id={duckingId}
                  type="checkbox"
                  checked={music.ducking ?? true}
                  onChange={(event) =>
                    onPatch({ music: { ...music, ducking: event.target.checked } })
                  }
                  className="size-4 accent-primary"
                />
                {t("episode.edit.music.ducking")}
              </label>
              <Button
                type="button"
                variant="ghost"
                size="sm"
                onClick={() => onPatch({ music: null })}
              >
                <Trash2 aria-hidden="true" />
                {t("episode.edit.music.remove")}
              </Button>
            </div>
          </div>
        ) : (
          <p className="text-sm text-muted-foreground">{t("episode.edit.music.none")}</p>
        )}
      </div>

      <div className="flex flex-col gap-3">
        <h4 className="text-sm font-medium">{t("episode.edit.music.importTitle")}</h4>
        <ImportSound seriesId={seriesId} episodeId={episode.id} kind="Music" />
      </div>

      <div className="flex flex-col gap-3">
        <h4 className="text-sm font-medium">{t("episode.edit.music.generateTitle")}</h4>
        <p className="text-xs text-muted-foreground">{t("episode.edit.music.replaces")}</p>
        <GenerateSound
          seriesId={seriesId}
          episodeId={episode.id}
          kind="Music"
          defaultDurationS={DEFAULT_MUSIC_SECONDS}
          run={({ prompt, durationS }) =>
            commands.musicGenerate(seriesId, episode.id, prompt, durationS)
          }
        />
      </div>
    </Section>
  );
}
