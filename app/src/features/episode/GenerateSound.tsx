import { Loader2, Sparkles } from "lucide-react";
import { type ReactNode, useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { commands, type MediaGeneration } from "@/bindings";
import { CostBadge } from "@/components/CostBadge";
import { Button } from "@/components/ui/button";
import { Textarea } from "@/components/ui/textarea";
import { Field } from "@/features/series/parts";
import { useCommandMutation, useCommandQuery } from "@/lib/ipc";
import { CommitInput } from "./EditControls";
import { EditError } from "./EditError";
import { parseTypedSeconds, seconds } from "./edit";

/** The longest prompt the engine accepts for a generated sound, in characters (it checks it too). */
const PROMPT_MAX = 1000;

interface GenerateSoundProps {
  seriesId: string;
  episodeId: string;
  kind: "Music" | "Sfx";
  /** The length asked for at first, in seconds. */
  defaultDurationS: number;
  /** Launches the generation (`music_generate`, `sfx_generate`). */
  run: (request: { prompt: string; durationS: number }) => Promise<MediaGeneration>;
  /** More fields of the form (where a sound effect starts). */
  children?: ReactNode;
  /** The generation was queued (or served by the cache). */
  onLaunched?: (generation: MediaGeneration) => void;
}

/**
 * Asks the engine to generate a music or a sound effect. It is the one paid action of the editing
 * screen, so the cost comes first (constitution III): `media_estimate` prices the length typed,
 * the button shows it and stays off until it is known. Asking for the same sound again is free (the
 * cache), and the screen says so.
 */
export function GenerateSound({
  seriesId,
  episodeId,
  kind,
  defaultDurationS,
  run,
  children,
  onLaunched,
}: GenerateSoundProps) {
  const { t } = useTranslation();
  const ids = { prompt: useId(), duration: useId() };
  const [prompt, setPrompt] = useState("");
  const [durationText, setDurationText] = useState(seconds(defaultDurationS));
  const typed = parseTypedSeconds(durationText);
  const durationS = typed.kind === "value" && typed.value > 0 ? typed.value : null;

  const estimate = useCommandQuery(
    ["mediaEstimate", seriesId, episodeId, kind, durationS],
    () => commands.mediaEstimate(seriesId, episodeId, kind, durationS ?? 0),
    { enabled: durationS !== null, staleTime: Number.POSITIVE_INFINITY },
  );
  const generation = useCommandMutation(run, { onSuccess: (done) => onLaunched?.(done) });
  const ready = prompt.trim() !== "" && durationS !== null && estimate.data !== undefined;

  return (
    <div className="flex flex-col gap-3">
      <Field label={t("episode.edit.generate.prompt")} htmlFor={ids.prompt}>
        <Textarea
          id={ids.prompt}
          value={prompt}
          maxLength={PROMPT_MAX}
          rows={2}
          placeholder={t(
            kind === "Music"
              ? "episode.edit.generate.musicPlaceholder"
              : "episode.edit.generate.sfxPlaceholder",
          )}
          onChange={(event) => setPrompt(event.target.value)}
        />
      </Field>
      <div className="flex flex-wrap items-end gap-3">
        <Field label={t("episode.edit.generate.duration")} htmlFor={ids.duration}>
          <CommitInput
            id={ids.duration}
            saved={durationText}
            inputMode="decimal"
            autoComplete="off"
            aria-invalid={typed.kind === "invalid"}
            onCommit={setDurationText}
            className="w-24"
          />
        </Field>
        {children}
      </div>
      <div className="flex flex-wrap items-center gap-3">
        <Button
          type="button"
          size="sm"
          disabled={!ready || generation.isPending}
          onClick={() => {
            if (durationS !== null) generation.mutate({ prompt: prompt.trim(), durationS });
          }}
        >
          {generation.isPending ? (
            <Loader2 className="animate-spin" aria-hidden="true" />
          ) : (
            <Sparkles aria-hidden="true" />
          )}
          {t("episode.edit.generate.button")}
        </Button>
        {estimate.data !== undefined ? (
          <span className="flex items-center gap-2 text-sm text-muted-foreground">
            {t("episode.edit.generate.estimate")}
            <CostBadge micros={estimate.data} />
          </span>
        ) : estimate.isFetching ? (
          <Loader2 className="size-4 animate-spin text-muted-foreground" aria-hidden="true" />
        ) : null}
      </div>
      <EditError error={estimate.error ?? generation.error} />
      {generation.data ? (
        <p role="status" className="text-sm text-muted-foreground">
          {t(
            generation.data.jobId === null
              ? "episode.edit.generate.cached"
              : "episode.edit.generate.started",
          )}
        </p>
      ) : null}
    </div>
  );
}
