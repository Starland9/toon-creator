import { useQueryClient } from "@tanstack/react-query";
import { Loader2, Pause, Play } from "lucide-react";
import { useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { type AudioClip, commands } from "@/bindings";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { NativeSelect } from "@/components/ui/native-select";
import { errorMessage, useCommandQuery } from "@/lib/ipc";
import { useSeriesAssetUrl } from "./hooks";
import { formatSeconds, type Violation, violationMessage } from "./violations";

/** The default length of an excerpt (FR-008c: 4 s at most by default). */
export const DEFAULT_CLIP_SECONDS = 4;

/** An excerpt as it is typed: the points stay text so that a half-typed number is not lost. */
export interface ClipDraft {
  /** The branding audio file (`branding/audio-01.mp3`). */
  file: string;
  inS: string;
  outS: string;
  /** Kept as the engine has it: the screen does not edit the fade. */
  fadeOutS?: number;
}

export function clipDraftOf(clip: AudioClip | null | undefined): ClipDraft | null {
  if (!clip) return null;
  return {
    file: clip.file,
    inS: String(clip.inS),
    outS: String(clip.outS),
    fadeOutS: clip.fadeOutS,
  };
}

/** Whether two drafts are the same excerpt. */
export function sameClip(a: ClipDraft | null, b: ClipDraft | null): boolean {
  if (a === null || b === null) return a === b;
  return a.file === b.file && Number(a.inS) === Number(b.inS) && Number(a.outS) === Number(b.outS);
}

/** Seconds typed by the user (a comma is accepted), `null` when it is not a number of seconds. */
export function parseSeconds(text: string): number | null {
  const normalized = text.trim().replace(",", ".");
  if (normalized === "") return null;
  const value = Number(normalized);
  return Number.isFinite(value) && value >= 0 ? value : null;
}

/** The excerpt a draft describes, `null` when a point is missing or is not a number. */
export function clipOfDraft(draft: ClipDraft): AudioClip | null {
  const inS = parseSeconds(draft.inS);
  const outS = parseSeconds(draft.outS);
  if (inS === null || outS === null) return null;
  return {
    file: draft.file,
    inS,
    outS,
    ...(draft.fadeOutS === undefined ? {} : { fadeOutS: draft.fadeOutS }),
  };
}

/** The real length of an audio file of the branding (ffprobe), asked once per file. */
export function useAudioDuration(seriesId: string, file: string | undefined) {
  return useCommandQuery(
    audioDurationKey(seriesId, file ?? ""),
    () => commands.brandingAudioDuration(seriesId, file ?? ""),
    { enabled: file !== undefined, staleTime: Number.POSITIVE_INFINITY },
  );
}

function audioDurationKey(seriesId: string, file: string) {
  return ["brandingAudioDuration", seriesId, file] as const;
}

/** The name of a file without its folder (`branding/audio-01.mp3` becomes `audio-01.mp3`). */
export function fileName(path: string): string {
  return path.split("/").at(-1) ?? path;
}

/** The field of an excerpt a violation is about (`branding.intro.audio.outS` is `outS`). */
function fieldOf(violation: Violation): string {
  return violation.path.split(".").at(-1) ?? "";
}

/** Whether a violation is shown by the picker itself, next to one of its fields. */
export function isClipFieldViolation(violation: Violation): boolean {
  return (
    violation.path.includes(".audio.") &&
    ["file", "inS", "outS", "fadeOutS"].includes(fieldOf(violation))
  );
}

interface AudioClipPickerProps {
  seriesId: string;
  /** The audio files of the branding. */
  files: string[];
  /** The excerpt, `null` for no sound. */
  value: ClipDraft | null;
  onChange: (value: ClipDraft | null) => void;
  /** What the engine said is wrong with this excerpt. */
  violations: Violation[];
  /** `true` when a typed point is not a number (checked before asking the engine). */
  invalidNumber?: boolean;
}

/**
 * The excerpt of an audio file of the branding that an intro or an end card plays (FR-008c):
 * which file, where it starts and where it stops (steps of a tenth of a second), how long the
 * file and the excerpt are, and a button to hear exactly the excerpt. What the engine refuses is
 * shown next to the field that is wrong.
 */
export function AudioClipPicker({
  seriesId,
  files,
  value,
  onChange,
  violations,
  invalidNumber = false,
}: AudioClipPickerProps) {
  const { t, i18n } = useTranslation();
  const queryClient = useQueryClient();
  const ids = { file: useId(), inS: useId(), outS: useId() };
  const audioRef = useRef<HTMLAudioElement>(null);
  const [playing, setPlaying] = useState(false);

  const duration = useAudioDuration(seriesId, value?.file);
  const url = useSeriesAssetUrl(seriesId, value?.file);
  const inS = value ? parseSeconds(value.inS) : null;
  const outS = value ? parseSeconds(value.outS) : null;
  const length = inS !== null && outS !== null && outS > inS ? outS - inS : null;

  const errors = (field: string) => violations.filter((violation) => fieldOf(violation) === field);
  const fileErrors = errors("file");
  const inErrors = errors("inS");
  const outErrors = [...errors("outS"), ...errors("fadeOutS")];

  function chooseFile(file: string) {
    if (file === "") {
      onChange(null);
      return;
    }
    const known = queryClient.getQueryData<number>(audioDurationKey(seriesId, file));
    onChange({
      file,
      inS: "0",
      outS: String(Math.min(DEFAULT_CLIP_SECONDS, known ?? DEFAULT_CLIP_SECONDS)),
    });
  }

  function togglePlay() {
    const audio = audioRef.current;
    if (!audio || inS === null) return;
    if (playing) {
      audio.pause();
      return;
    }
    audio.currentTime = inS;
    void audio.play()?.catch(() => setPlaying(false));
  }

  /** Stops at the out point: the element plays the whole file, the screen cuts it. */
  function stopAtOutPoint() {
    const audio = audioRef.current;
    if (audio && outS !== null && audio.currentTime >= outS) audio.pause();
  }

  return (
    <div className="flex flex-col gap-3">
      <div className="flex flex-col gap-1.5">
        <label htmlFor={ids.file} className="text-sm font-medium">
          {t("series.branding.clip.file")}
        </label>
        <NativeSelect
          id={ids.file}
          value={value?.file ?? ""}
          onChange={(event) => chooseFile(event.target.value)}
          aria-invalid={fileErrors.length > 0}
          aria-describedby={fileErrors.length > 0 ? `${ids.file}-error` : undefined}
          disabled={files.length === 0}
        >
          <option value="">{t("series.branding.clip.noSound")}</option>
          {files.map((file) => (
            <option key={file} value={file}>
              {fileName(file)}
            </option>
          ))}
        </NativeSelect>
        {files.length === 0 ? (
          <p className="text-xs text-muted-foreground">{t("series.branding.clip.importFirst")}</p>
        ) : null}
        <FieldErrors violations={fileErrors} id={`${ids.file}-error`} />
      </div>

      {value ? (
        <>
          <p className="text-sm text-muted-foreground">
            {duration.isPending ? (
              <Loader2 className="inline size-3.5 animate-spin" aria-hidden="true" />
            ) : duration.isError ? (
              errorMessage(t, duration.error)
            ) : (
              t("series.branding.clip.fileDuration", {
                duration: formatSeconds(duration.data, i18n.language),
              })
            )}
          </p>
          <div className="flex flex-wrap items-start gap-4">
            <div className="flex flex-col gap-1.5">
              <label htmlFor={ids.inS} className="text-sm font-medium">
                {t("series.branding.clip.in")}
              </label>
              <Input
                id={ids.inS}
                type="number"
                inputMode="decimal"
                min={0}
                step={0.1}
                value={value.inS}
                onChange={(event) => onChange({ ...value, inS: event.target.value })}
                aria-invalid={inErrors.length > 0 || (invalidNumber && inS === null)}
                aria-describedby={inErrors.length > 0 ? `${ids.inS}-error` : undefined}
                className="w-32 font-mono"
              />
              <FieldErrors violations={inErrors} id={`${ids.inS}-error`} />
            </div>
            <div className="flex flex-col gap-1.5">
              <label htmlFor={ids.outS} className="text-sm font-medium">
                {t("series.branding.clip.out")}
              </label>
              <Input
                id={ids.outS}
                type="number"
                inputMode="decimal"
                min={0}
                step={0.1}
                value={value.outS}
                onChange={(event) => onChange({ ...value, outS: event.target.value })}
                aria-invalid={outErrors.length > 0 || (invalidNumber && outS === null)}
                aria-describedby={outErrors.length > 0 ? `${ids.outS}-error` : undefined}
                className="w-32 font-mono"
              />
              <FieldErrors violations={outErrors} id={`${ids.outS}-error`} />
            </div>
          </div>
          {invalidNumber && (inS === null || outS === null) ? (
            <p role="alert" className="text-sm text-destructive">
              {t("series.branding.clip.invalidNumber")}
            </p>
          ) : null}
          <div className="flex flex-wrap items-center gap-3">
            {length !== null ? (
              <span className="text-sm text-muted-foreground">
                {t("series.branding.clip.length", { length: formatSeconds(length, i18n.language) })}
              </span>
            ) : null}
            <Button
              type="button"
              size="sm"
              variant="outline"
              onClick={togglePlay}
              disabled={url === undefined || inS === null || outS === null}
            >
              {playing ? <Pause aria-hidden="true" /> : <Play aria-hidden="true" />}
              {playing ? t("series.branding.clip.stop") : t("series.branding.clip.play")}
            </Button>
          </div>
          {/* biome-ignore lint/a11y/useMediaCaption: an excerpt of a jingle has nothing to caption */}
          <audio
            ref={audioRef}
            src={url}
            preload="metadata"
            className="hidden"
            onPlay={() => setPlaying(true)}
            onPause={() => setPlaying(false)}
            onEnded={() => setPlaying(false)}
            onTimeUpdate={stopAtOutPoint}
          />
        </>
      ) : null}
    </div>
  );
}

/** The messages of the violations of one field, linked to it by `id` (`aria-describedby`). */
function FieldErrors({ violations, id }: { violations: Violation[]; id: string }) {
  const { t } = useTranslation();
  if (violations.length === 0) return null;
  return (
    <div id={id} className="flex flex-col gap-0.5 text-sm text-destructive">
      {violations.map((violation) => (
        <p key={`${violation.path}:${violation.code}`}>{violationMessage(t, violation)}</p>
      ))}
    </div>
  );
}
