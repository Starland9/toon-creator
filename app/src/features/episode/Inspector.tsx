import { useQueryClient } from "@tanstack/react-query";
import { RotateCcw } from "lucide-react";
import { useId, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  type AppError,
  commands,
  type EditPatch,
  type Episode,
  type MusicTrack,
  type Series,
  type Shot,
} from "@/bindings";
import { Button } from "@/components/ui/button";
import { NativeSelect } from "@/components/ui/native-select";
import { Textarea } from "@/components/ui/textarea";
import { Field, Section } from "@/features/series/parts";
import { violationsOf } from "@/features/series/violations";
import { useCommandMutation } from "@/lib/ipc";
import { CommitInput, DbSlider } from "./EditControls";
import { EditError } from "./EditError";
import {
  activeTake,
  clock,
  finalClipOf,
  isTrimViolation,
  parseTypedNumber,
  parseTypedSeconds,
  seconds,
  shotNumber,
  TAKE_KIND_OF,
  TAKE_SLOTS,
  type TakeSlot,
  takesOf,
} from "./edit";
import { storeEpisode, timelineKey } from "./editHooks";
import { SfxCues } from "./SfxCues";

/** The gains the engine accepts, in dB (it checks them too). */
const GAIN_RANGE = { min: -60, max: 12 } as const;
/** The loudness targets the engine accepts, in LUFS (TikTok asks for -14). */
const LOUDNESS_RANGE = { min: -30, max: -5 } as const;
/** The gain of a music the engine has just attached (`MusicTrack::new`). */
const DEFAULT_MUSIC_GAIN_DB = -14;
/** The defaults of `EditDecisions` for a document that does not say. */
const DEFAULT_SFX_GAIN_DB = -6;
const DEFAULT_LOUDNESS_LUFS = -14;
const DEFAULT_WORDS_PER_CHUNK = 3;

interface InspectorProps {
  seriesId: string;
  series: Series;
  episode: Episode;
  /** The shot selected in the timeline. */
  shot: Shot | null;
  /** Saves a decision (`edit_update`). */
  onPatch: (patch: EditPatch) => void;
  /** Why the last decision was refused, if it was. */
  error: AppError | null | undefined;
}

/**
 * Everything the user can change about the montage (FR-031): for the selected shot, where its clip
 * starts and ends, which take plays, the text of its subtitle and its sound effects; for the whole
 * episode, the volumes, the subtitles, the loudness and the branding. Each field saves when it is
 * left; the engine checks the whole decision and says what is wrong.
 */
export function Inspector({ seriesId, series, episode, shot, onPatch, error }: InspectorProps) {
  const { t } = useTranslation();
  return (
    <div className="flex min-w-0 flex-col gap-6">
      <Section title={t("episode.edit.inspector.title")}>
        {shot ? (
          <ShotInspector
            key={shot.id}
            seriesId={seriesId}
            episode={episode}
            shot={shot}
            onPatch={onPatch}
            error={error}
          />
        ) : (
          <p className="text-sm text-muted-foreground">{t("episode.edit.inspector.noSelection")}</p>
        )}
        <EditError error={error} hide={isTrimViolation} />
      </Section>
      <GlobalSettings series={series} episode={episode} onPatch={onPatch} />
    </div>
  );
}

// ------------------------------------------------------------------------------- one shot

interface ShotInspectorProps {
  seriesId: string;
  episode: Episode;
  shot: Shot;
  onPatch: (patch: EditPatch) => void;
  error: AppError | null | undefined;
}

function ShotInspector({ seriesId, episode, shot, onPatch, error }: ShotInspectorProps) {
  const { t } = useTranslation();
  const number = shotNumber(episode, shot.id);
  return (
    <div className="flex flex-col gap-5">
      <header className="flex flex-col gap-0.5">
        <h4 className="text-sm font-semibold">{t("episode.edit.inspector.shot", { number })}</h4>
        <p className="line-clamp-2 text-xs text-muted-foreground">{shot.visualDescription}</p>
      </header>
      <TrimFields shot={shot} onPatch={onPatch} error={error} />
      <TakeSwitch seriesId={seriesId} episodeId={episode.id} shot={shot} />
      <SubtitleText episode={episode} shot={shot} onPatch={onPatch} />
      <SfxCues seriesId={seriesId} episode={episode} shot={shot} onPatch={onPatch} />
    </div>
  );
}

// ------------------------------------------------------------------------------------ trim

function TrimFields({
  shot,
  onPatch,
  error,
}: {
  shot: Shot;
  onPatch: (patch: EditPatch) => void;
  error: AppError | null | undefined;
}) {
  const { t, i18n } = useTranslation();
  const ids = { in: useId(), out: useId() };
  const [typo, setTypo] = useState(false);
  const trim = shot.trim ?? {};
  const inS = trim.inS ?? 0;
  const outS = trim.outS ?? null;
  const clipS = finalClipOf(shot)?.media?.durationS ?? null;

  function save(next: { inS: number; outS: number | null }) {
    onPatch({ shotTrims: { [shot.id]: next } });
  }

  function commit(field: "inS" | "outS", text: string) {
    const typed = parseTypedSeconds(text);
    setTypo(typed.kind === "invalid");
    if (typed.kind === "invalid") return;
    if (field === "inS") save({ inS: typed.kind === "value" ? typed.value : 0, outS });
    else save({ inS, outS: typed.kind === "value" ? typed.value : null });
  }

  const trimFaults = violationsOf(error).some(isTrimViolation);
  return (
    <div className="flex flex-col gap-2">
      <h5 className="text-sm font-medium">{t("episode.edit.inspector.trim.title")}</h5>
      <div className="flex flex-wrap items-start gap-3">
        <Field label={t("episode.edit.inspector.trim.in")} htmlFor={ids.in} className="w-28">
          <CommitInput
            id={ids.in}
            saved={seconds(inS)}
            inputMode="decimal"
            autoComplete="off"
            aria-invalid={typo}
            onCommit={(text) => commit("inS", text)}
          />
        </Field>
        <Field
          label={t("episode.edit.inspector.trim.out")}
          htmlFor={ids.out}
          hint={t("episode.edit.inspector.trim.outHint")}
          className="w-44"
        >
          <CommitInput
            id={ids.out}
            saved={outS === null ? "" : seconds(outS)}
            inputMode="decimal"
            autoComplete="off"
            aria-invalid={typo}
            onCommit={(text) => commit("outS", text)}
          />
        </Field>
        <Button
          type="button"
          variant="ghost"
          size="sm"
          className="mt-6"
          disabled={inS === 0 && outS === null}
          onClick={() => save({ inS: 0, outS: null })}
        >
          <RotateCcw aria-hidden="true" />
          {t("episode.edit.inspector.trim.reset")}
        </Button>
      </div>
      {clipS !== null ? (
        <p className="text-xs text-muted-foreground">
          {t("episode.edit.inspector.trim.clip", { time: clock(t, i18n.language, clipS) })}
        </p>
      ) : null}
      {typo ? (
        <p role="alert" className="text-sm text-destructive">
          {t("episode.edit.inspector.trim.invalid")}
        </p>
      ) : null}
      {trimFaults ? (
        <EditError error={error} hide={(violation) => !isTrimViolation(violation)} />
      ) : null}
    </div>
  );
}

// ------------------------------------------------------------------------------------ takes

function TakeSwitch({
  seriesId,
  episodeId,
  shot,
}: {
  seriesId: string;
  episodeId: string;
  shot: Shot;
}) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const select = useCommandMutation(
    (choice: { slot: TakeSlot; takeId: string }) =>
      commands.takeSelect(seriesId, episodeId, shot.id, TAKE_KIND_OF[choice.slot], choice.takeId),
    {
      onSuccess: (episode) => storeEpisode(queryClient, episode),
      invalidates: [timelineKey(episodeId)],
    },
  );
  const slots = TAKE_SLOTS.filter((slot) => takesOf(shot, slot).length > 0);
  if (slots.length === 0) return null;

  return (
    <div className="flex flex-col gap-2">
      <h5 className="text-sm font-medium">{t("episode.edit.inspector.takes.title")}</h5>
      <ul className="flex flex-col gap-2">
        {slots.map((slot) => {
          const takes = takesOf(shot, slot);
          const active = activeTake(shot, slot);
          const label = t(`episode.edit.inspector.takes.${slot}`);
          return (
            <li key={slot} className="flex flex-wrap items-center justify-between gap-2 text-sm">
              <span>{label}</span>
              {takes.length > 1 ? (
                <NativeSelect
                  aria-label={t("episode.edit.inspector.takes.choose", { kind: label })}
                  value={active?.id ?? ""}
                  disabled={select.isPending}
                  onChange={(event) => select.mutate({ slot, takeId: event.target.value })}
                >
                  {takes.map((take, index) => (
                    <option key={take.id} value={take.id}>
                      {t("episode.edit.inspector.takes.take", { index: index + 1 })}
                      {take.origin.kind === "Imported"
                        ? ` ${t("episode.edit.inspector.takes.imported")}`
                        : ""}
                    </option>
                  ))}
                </NativeSelect>
              ) : (
                <span className="text-muted-foreground">
                  {t("episode.edit.inspector.takes.only")}
                </span>
              )}
            </li>
          );
        })}
      </ul>
      <EditError error={select.error} />
    </div>
  );
}

// -------------------------------------------------------------------------------- subtitle

function SubtitleText({
  episode,
  shot,
  onPatch,
}: {
  episode: Episode;
  shot: Shot;
  onPatch: (patch: EditPatch) => void;
}) {
  const { t } = useTranslation();
  const id = useId();
  const line = shot.line;
  const override = episode.edit?.subtitles?.overrides?.[shot.id] ?? null;
  const saved = override ?? line?.text ?? "";
  const [text, setText] = useState(saved);
  // The saved text changed under us (a reload, a reset): follow it.
  const [seen, setSeen] = useState(saved);
  if (seen !== saved) {
    setSeen(saved);
    setText(saved);
  }

  if (!line) {
    return (
      <div className="flex flex-col gap-1">
        <h5 className="text-sm font-medium">{t("episode.edit.inspector.subtitle.title")}</h5>
        <p className="text-sm text-muted-foreground">
          {t("episode.edit.inspector.subtitle.noLine")}
        </p>
      </div>
    );
  }

  function save(next: string | null) {
    onPatch({ subtitles: { overrides: { [shot.id]: next } } });
  }

  function commit() {
    const trimmed = text.trim();
    // The words of the voice are the default: typing them back is not a correction.
    const value = trimmed === "" || trimmed === line?.text ? null : trimmed;
    if (value !== override) save(value);
    else setText(saved);
  }

  return (
    <div className="flex flex-col gap-2">
      <h5 className="text-sm font-medium">{t("episode.edit.inspector.subtitle.title")}</h5>
      <Field
        label={t("episode.edit.inspector.subtitle.label")}
        htmlFor={id}
        hint={t("episode.edit.inspector.subtitle.hint")}
      >
        <Textarea
          id={id}
          value={text}
          rows={2}
          onChange={(event) => setText(event.target.value)}
          onBlur={commit}
        />
      </Field>
      {override !== null ? (
        <div className="flex">
          <Button type="button" variant="ghost" size="sm" onClick={() => save(null)}>
            <RotateCcw aria-hidden="true" />
            {t("episode.edit.inspector.subtitle.reset")}
          </Button>
        </div>
      ) : null}
    </div>
  );
}

// -------------------------------------------------------------------------------- the whole

function GlobalSettings({
  series,
  episode,
  onPatch,
}: {
  series: Series;
  episode: Episode;
  onPatch: (patch: EditPatch) => void;
}) {
  const { t } = useTranslation();
  const ids = { subtitles: useId(), words: useId(), loudness: useId() };
  const [typo, setTypo] = useState<"words" | "loudness" | null>(null);
  const edit = episode.edit ?? {};
  const music: MusicTrack | null = edit.music ?? null;
  const subtitles = edit.subtitles ?? {};
  const branding = series.branding;
  const enabled = { logo: true, intro: true, endCard: true, ...edit.brandingEnabled };
  const slots = [
    { key: "logo", present: Boolean(branding?.logo) },
    { key: "intro", present: Boolean(branding?.intro) },
    { key: "endCard", present: Boolean(branding?.endCard) },
  ] as const;

  function commitWords(text: string) {
    const typed = parseTypedNumber(text);
    if (typed.kind === "value" && Number.isInteger(typed.value) && typed.value >= 1) {
      setTypo(null);
      onPatch({ subtitles: { maxWordsPerChunk: typed.value } });
    } else {
      setTypo("words");
    }
  }

  function commitLoudness(text: string) {
    const typed = parseTypedNumber(text);
    if (typed.kind === "value") {
      setTypo(null);
      onPatch({ loudnessTargetLufs: typed.value });
    } else {
      setTypo("loudness");
    }
  }

  return (
    <Section title={t("episode.edit.mix.title")}>
      <div className="grid gap-4 sm:grid-cols-2">
        <DbSlider
          label={t("episode.edit.mix.voice")}
          value={edit.voiceVolumeDb ?? 0}
          min={GAIN_RANGE.min}
          max={GAIN_RANGE.max}
          onCommit={(value) => onPatch({ voiceVolumeDb: value })}
        />
        <DbSlider
          label={t("episode.edit.mix.music")}
          value={music?.volumeDb ?? DEFAULT_MUSIC_GAIN_DB}
          min={GAIN_RANGE.min}
          max={GAIN_RANGE.max}
          disabled={!music}
          onCommit={(value) => music && onPatch({ music: { ...music, volumeDb: value } })}
        />
        <DbSlider
          label={t("episode.edit.mix.sfx")}
          value={edit.sfxVolumeDb ?? DEFAULT_SFX_GAIN_DB}
          min={GAIN_RANGE.min}
          max={GAIN_RANGE.max}
          onCommit={(value) => onPatch({ sfxVolumeDb: value })}
        />
      </div>

      <div className="flex flex-wrap items-start gap-x-6 gap-y-3">
        <div className="flex items-center gap-2">
          <input
            id={ids.subtitles}
            type="checkbox"
            checked={subtitles.enabled ?? true}
            onChange={(event) => onPatch({ subtitles: { enabled: event.target.checked } })}
            className="size-4 accent-primary"
          />
          <label htmlFor={ids.subtitles} className="text-sm">
            {t("episode.edit.mix.subtitles")}
          </label>
        </div>
        <Field label={t("episode.edit.mix.words")} htmlFor={ids.words} className="w-32">
          <CommitInput
            id={ids.words}
            saved={String(subtitles.maxWordsPerChunk ?? DEFAULT_WORDS_PER_CHUNK)}
            inputMode="numeric"
            autoComplete="off"
            aria-invalid={typo === "words"}
            onCommit={commitWords}
          />
        </Field>
        <Field
          label={t("episode.edit.mix.loudness")}
          htmlFor={ids.loudness}
          hint={t("episode.edit.mix.loudnessHint", LOUDNESS_RANGE)}
          className="w-48"
        >
          <CommitInput
            id={ids.loudness}
            saved={String(edit.loudnessTargetLufs ?? DEFAULT_LOUDNESS_LUFS)}
            inputMode="decimal"
            autoComplete="off"
            aria-invalid={typo === "loudness"}
            onCommit={commitLoudness}
          />
        </Field>
      </div>
      {typo ? (
        <p role="alert" className="text-sm text-destructive">
          {t(
            typo === "words" ? "episode.edit.mix.wordsInvalid" : "episode.edit.mix.loudnessInvalid",
          )}
        </p>
      ) : null}

      <fieldset className="flex flex-col gap-2">
        <legend className="mb-1 text-sm font-medium">{t("episode.edit.mix.branding.title")}</legend>
        {slots.some((slot) => slot.present) ? (
          <div className="flex flex-wrap gap-x-6 gap-y-2">
            {slots
              .filter((slot) => slot.present)
              .map((slot) => (
                <label key={slot.key} className="flex items-center gap-2 text-sm">
                  <input
                    type="checkbox"
                    checked={enabled[slot.key]}
                    onChange={(event) =>
                      onPatch({ brandingEnabled: { ...enabled, [slot.key]: event.target.checked } })
                    }
                    className="size-4 accent-primary"
                  />
                  {t(`episode.edit.mix.branding.${slot.key}`)}
                </label>
              ))}
          </div>
        ) : (
          <p className="text-sm text-muted-foreground">{t("episode.edit.mix.branding.none")}</p>
        )}
      </fieldset>
    </Section>
  );
}
