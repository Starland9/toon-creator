import { Plus, Trash2, Volume2 } from "lucide-react";
import { useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { commands, type EditPatch, type Episode, type SfxCue, type Shot } from "@/bindings";
import { Button } from "@/components/ui/button";
import { Field } from "@/features/series/parts";
import { CommitInput } from "./EditControls";
import { mediaLabel, parseTypedNumber, parseTypedSeconds, seconds } from "./edit";
import { GenerateSound } from "./GenerateSound";
import { ImportSound } from "./ImportSound";

/** Gain of a new cue, relative to the global volume of the effects (dB). */
const NEW_CUE_GAIN_DB = 0;
/** How long a generated sound effect lasts at first, in seconds. */
const DEFAULT_SFX_SECONDS = 2;

interface SfxCuesProps {
  seriesId: string;
  episode: Episode;
  shot: Shot;
  onPatch: (patch: EditPatch) => void;
}

type AddMode = "import" | "generate" | null;

/**
 * The sound effects of a shot (FR-031): each one starts at a moment of the shot with its own gain,
 * and can be removed. New ones are imported (with the rights confirmed) or generated (with the
 * cost shown first). A change replaces all the cues of the shot at once, as `edit_update` wants.
 */
export function SfxCues({ seriesId, episode, shot, onPatch }: SfxCuesProps) {
  const { t } = useTranslation();
  const atId = useId();
  const [mode, setMode] = useState<AddMode>(null);
  const [atText, setAtText] = useState("0");
  const cues = shot.sfx ?? [];
  const at = parseTypedSeconds(atText);
  const atS = at.kind === "value" ? at.value : 0;

  function replace(next: SfxCue[]) {
    onPatch({ sfxCues: { [shot.id]: next } });
  }

  function change(cue: SfxCue, changes: Partial<SfxCue>) {
    replace(cues.map((other) => (other.id === cue.id ? { ...other, ...changes } : other)));
  }

  return (
    <div className="flex flex-col gap-3">
      <h5 className="text-sm font-medium">{t("episode.edit.inspector.sfx.title")}</h5>
      {cues.length === 0 ? (
        <p className="text-sm text-muted-foreground">{t("episode.edit.inspector.sfx.empty")}</p>
      ) : (
        <ul className="flex flex-col gap-2">
          {cues.map((cue) => (
            <li key={cue.id} className="flex flex-wrap items-end gap-2 rounded-lg bg-muted/40 p-2">
              <span className="flex min-w-0 flex-1 items-center gap-1.5 text-sm">
                <Volume2 className="size-4 shrink-0" aria-hidden="true" />
                <span className="truncate">{mediaLabel(episode, cue.asset)}</span>
              </span>
              <CueNumber
                label={t("episode.edit.inspector.sfx.at")}
                saved={seconds(cue.atS)}
                onNumber={(value) => change(cue, { atS: value })}
                nonNegative
              />
              <CueNumber
                label={t("episode.edit.inspector.sfx.volume")}
                saved={String(cue.volumeDb ?? NEW_CUE_GAIN_DB)}
                onNumber={(value) => change(cue, { volumeDb: value })}
              />
              <Button
                type="button"
                variant="ghost"
                size="icon-sm"
                aria-label={t("episode.edit.inspector.sfx.remove", {
                  name: mediaLabel(episode, cue.asset),
                })}
                onClick={() => replace(cues.filter((other) => other.id !== cue.id))}
              >
                <Trash2 aria-hidden="true" />
              </Button>
            </li>
          ))}
        </ul>
      )}

      <div className="flex flex-wrap gap-2">
        <Button
          type="button"
          variant={mode === "import" ? "secondary" : "outline"}
          size="sm"
          aria-pressed={mode === "import"}
          onClick={() => setMode(mode === "import" ? null : "import")}
        >
          <Plus aria-hidden="true" />
          {t("episode.edit.inspector.sfx.addImport")}
        </Button>
        <Button
          type="button"
          variant={mode === "generate" ? "secondary" : "outline"}
          size="sm"
          aria-pressed={mode === "generate"}
          onClick={() => setMode(mode === "generate" ? null : "generate")}
        >
          <Plus aria-hidden="true" />
          {t("episode.edit.inspector.sfx.addGenerate")}
        </Button>
      </div>

      {mode ? (
        <div className="flex flex-col gap-3 rounded-lg border p-3">
          <Field label={t("episode.edit.inspector.sfx.startsAt")} htmlFor={atId}>
            <CommitInput
              id={atId}
              saved={atText}
              inputMode="decimal"
              autoComplete="off"
              aria-invalid={at.kind === "invalid"}
              onCommit={setAtText}
              className="w-24"
            />
          </Field>
          {mode === "import" ? (
            <ImportSound
              seriesId={seriesId}
              episodeId={episode.id}
              kind="Sfx"
              onImported={({ asset }) => {
                // The import only copies the file: the cue that plays it is placed here.
                replace([
                  ...cues,
                  {
                    id: crypto.randomUUID(),
                    asset: { kind: "Asset", path: asset },
                    atS,
                    volumeDb: NEW_CUE_GAIN_DB,
                  },
                ]);
                setMode(null);
              }}
            />
          ) : (
            <GenerateSound
              seriesId={seriesId}
              episodeId={episode.id}
              kind="Sfx"
              defaultDurationS={DEFAULT_SFX_SECONDS}
              run={({ prompt, durationS }) =>
                commands.sfxGenerate(seriesId, episode.id, shot.id, prompt, durationS, atS)
              }
            />
          )}
        </div>
      ) : null}
    </div>
  );
}

interface CueNumberProps {
  label: string;
  saved: string;
  nonNegative?: boolean;
  onNumber: (value: number) => void;
}

/** A number of a cue (its position, its gain), saved when the field is left. */
function CueNumber({ label, saved, nonNegative, onNumber }: CueNumberProps) {
  const id = useId();
  return (
    <Field label={label} htmlFor={id} className="w-24">
      <CommitInput
        id={id}
        saved={saved}
        inputMode="decimal"
        autoComplete="off"
        onCommit={(text) => {
          const typed = nonNegative ? parseTypedSeconds(text) : parseTypedNumber(text);
          if (typed.kind === "value") onNumber(typed.value);
        }}
      />
    </Field>
  );
}
