import { useQueryClient } from "@tanstack/react-query";
import { FolderOpen, Loader2, Music, Sparkles, Trash2, Upload } from "lucide-react";
import { type FormEvent, useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { type BackgroundMusic, commands, type Series } from "@/bindings";
import {
  AlertDialog,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";
import { useCommandMutation, useCommandQuery } from "@/lib/ipc";
import { useFormatUsd } from "@/lib/money";
import { AudioPlayButton } from "./AudioPlayButton";
import { ErrorNotice } from "./ErrorNotice";
import { baseName, withoutExtension } from "./fileName";
import { pickFiles } from "./files";
import { storeSeries, useSeriesAssetUrl, useSeriesMutation } from "./hooks";
import { CharCount, Field, Section } from "./parts";
import { useDebounced } from "./useDebounced";

/** How many musics a series holds (data-model.md `Series.backgroundMusic`). */
const MUSIC_MAX = 5;
/** The lengths the screen offers for a generated music, in seconds (the model has its own limits). */
const DURATION_MIN_S = 30;
const DURATION_MAX_S = 120;
const DURATION_DEFAULT_S = 90;
const TITLE_MAX = 80;
const PROMPT_MAX = 1000;

/**
 * « Musiques » (FR-032a): the background musics of the series, one to five, imported (with the
 * rights confirmed) or generated once. Every new episode takes one of them in turn, at no cost.
 */
export function SeriesMusicTab({ series }: { series: Series }) {
  const { t } = useTranslation();
  const tracks = series.backgroundMusic ?? [];
  const full = tracks.length >= MUSIC_MAX;
  const [removing, setRemoving] = useState<number | null>(null);
  const remove = useSeriesMutation((index: number) => commands.seriesMusicRemove(series.id, index));
  const removed = removing === null ? undefined : tracks[removing];

  return (
    <div className="flex flex-col gap-6">
      <p className="text-sm text-muted-foreground">{t("series.music.overview")}</p>

      <Section
        title={t("series.music.title")}
        actions={
          <Badge variant="secondary">
            {t("series.music.count", { count: tracks.length, max: MUSIC_MAX })}
          </Badge>
        }
      >
        {tracks.length === 0 ? (
          <p className="text-sm text-muted-foreground">{t("series.music.empty")}</p>
        ) : (
          <ul aria-label={t("series.music.title")} className="flex flex-col gap-2">
            {tracks.map((track, index) => (
              <MusicRow
                key={track.file}
                seriesId={series.id}
                track={track}
                onRemove={() => {
                  remove.reset();
                  setRemoving(index);
                }}
              />
            ))}
          </ul>
        )}
      </Section>

      {full ? (
        <p role="status" className="text-sm text-muted-foreground">
          {t("series.music.full", { max: MUSIC_MAX })}
        </p>
      ) : null}

      <ImportSection series={series} disabled={full} />
      <GenerateSection series={series} disabled={full} />

      <AlertDialog
        open={removing !== null}
        onOpenChange={(open) => {
          if (!open) setRemoving(null);
        }}
      >
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>
              {t("series.music.removeTitle", { title: removed?.title ?? "" })}
            </AlertDialogTitle>
            <AlertDialogDescription>{t("series.music.removeBody")}</AlertDialogDescription>
          </AlertDialogHeader>
          <ErrorNotice error={remove.error} />
          <AlertDialogFooter>
            <AlertDialogCancel asChild>
              <Button variant="outline">{t("common.cancel")}</Button>
            </AlertDialogCancel>
            <Button
              variant="destructive"
              disabled={remove.isPending || removing === null}
              onClick={() => {
                if (removing !== null) {
                  remove.mutate(removing, { onSuccess: () => setRemoving(null) });
                }
              }}
            >
              {remove.isPending ? (
                <Loader2 className="animate-spin" aria-hidden="true" />
              ) : (
                <Trash2 aria-hidden="true" />
              )}
              {t("series.music.remove")}
            </Button>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  );
}

function MusicRow({
  seriesId,
  track,
  onRemove,
}: {
  seriesId: string;
  track: BackgroundMusic;
  onRemove: () => void;
}) {
  const { t } = useTranslation();
  const url = useSeriesAssetUrl(seriesId, track.file);
  return (
    <li className="flex flex-wrap items-center gap-3 rounded-lg bg-muted/40 p-3">
      <Music className="size-4 shrink-0 text-muted-foreground" aria-hidden="true" />
      <span className="font-medium">{track.title}</span>
      <Badge variant="outline">{t(`series.music.origin.${track.origin.kind}`)}</Badge>
      <div className="ml-auto flex flex-wrap items-center gap-2">
        <AudioPlayButton url={url} label={t("series.music.play", { title: track.title })} />
        <Button
          type="button"
          size="sm"
          variant="ghost"
          aria-label={t("series.music.removeLabel", { title: track.title })}
          onClick={onRemove}
        >
          <Trash2 aria-hidden="true" />
          {t("series.music.remove")}
        </Button>
      </div>
    </li>
  );
}

// -------------------------------------------------------------------------------------- import

/** A music file of the user, with its title, and the rights to use it ticked. */
function ImportSection({ series, disabled }: { series: Series; disabled: boolean }) {
  const { t } = useTranslation();
  const ids = { title: useId(), rights: useId() };
  const [path, setPath] = useState<string | null>(null);
  const [title, setTitle] = useState("");
  const [rights, setRights] = useState(false);

  const importMusic = useSeriesMutation(() =>
    commands.seriesMusicImport(series.id, path ?? "", title.trim(), rights),
  );

  async function pick() {
    const [picked] = await pickFiles("audio", false);
    if (!picked) return;
    setPath(picked);
    // The title starts as the name of the file, unless the user already wrote one.
    setTitle((current) => (current.trim() === "" ? withoutExtension(baseName(picked)) : current));
  }

  // Without the rights ticked nothing is imported (the engine refuses it too).
  const canImport = !disabled && path !== null && title.trim() !== "" && rights;

  function submit(event: FormEvent) {
    event.preventDefault();
    if (!canImport || importMusic.isPending) return;
    importMusic.mutate(undefined, {
      onSuccess: () => {
        setPath(null);
        setTitle("");
        setRights(false);
      },
    });
  }

  return (
    <Section
      title={t("series.music.import.title")}
      description={t("series.music.import.description")}
    >
      <form onSubmit={submit} className="flex flex-col gap-3">
        <div className="flex flex-wrap items-center gap-3">
          <Button
            type="button"
            size="sm"
            variant="outline"
            disabled={disabled}
            onClick={() => void pick()}
          >
            <FolderOpen aria-hidden="true" />
            {t("series.music.import.pick")}
          </Button>
          <span className="text-sm text-muted-foreground">
            {path === null ? t("series.music.import.noFile") : baseName(path)}
          </span>
        </div>
        <Field label={t("series.music.import.titleLabel")} htmlFor={ids.title}>
          <Input
            id={ids.title}
            value={title}
            maxLength={TITLE_MAX}
            disabled={disabled}
            onChange={(event) => setTitle(event.target.value)}
            autoComplete="off"
            className="max-w-md"
          />
        </Field>
        <div className="flex flex-col gap-1.5">
          <label
            htmlFor={ids.rights}
            className="flex w-fit cursor-pointer items-center gap-2 text-sm"
          >
            <input
              id={ids.rights}
              type="checkbox"
              checked={rights}
              disabled={disabled}
              onChange={(event) => setRights(event.target.checked)}
              className="size-4 accent-primary"
            />
            {t("series.music.import.rights")}
          </label>
          <p className="pl-6 text-xs text-muted-foreground">
            {t("series.music.import.rightsHint")}
          </p>
        </div>
        <ErrorNotice error={importMusic.error} />
        <div className="flex">
          <Button type="submit" disabled={!canImport || importMusic.isPending}>
            {importMusic.isPending ? (
              <Loader2 className="animate-spin" aria-hidden="true" />
            ) : (
              <Upload aria-hidden="true" />
            )}
            {t("series.music.import.submit")}
          </Button>
        </div>
      </form>
    </Section>
  );
}

// ------------------------------------------------------------------------------------ generate

/** The seconds typed, `null` when it is not a number of seconds the screen offers. */
function secondsOf(text: string): number | null {
  const value = Number(text.trim().replace(",", "."));
  if (text.trim() === "" || !Number.isFinite(value)) return null;
  return value >= DURATION_MIN_S && value <= DURATION_MAX_S ? value : null;
}

/** A music made by the music service from a description: paid, so its cost is shown first. */
function GenerateSection({ series, disabled }: { series: Series; disabled: boolean }) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const formatUsd = useFormatUsd();
  const ids = { prompt: useId(), duration: useId(), title: useId() };
  const [prompt, setPrompt] = useState("");
  const [duration, setDuration] = useState(String(DURATION_DEFAULT_S));
  const [title, setTitle] = useState("");

  const seconds = secondsOf(duration);
  // The cost comes first (constitution III): free to ask, asked again when the length changes.
  const askedSeconds = useDebounced(seconds);
  const estimate = useCommandQuery(
    ["seriesMusicEstimate", askedSeconds],
    () => commands.seriesMusicEstimate(askedSeconds ?? 0),
    { enabled: askedSeconds !== null, staleTime: Number.POSITIVE_INFINITY },
  );
  const costKnown = seconds !== null && askedSeconds === seconds && estimate.data !== undefined;

  const generate = useCommandMutation(
    (length: number) =>
      commands.seriesMusicGenerate(series.id, prompt.trim(), length, title.trim()),
    {
      onSuccess: ({ series: updated }) => {
        storeSeries(queryClient, updated);
        setPrompt("");
        setTitle("");
      },
    },
  );

  const canGenerate = !disabled && prompt.trim() !== "" && title.trim() !== "" && costKnown;

  function submit(event: FormEvent) {
    event.preventDefault();
    if (canGenerate && seconds !== null && !generate.isPending) generate.mutate(seconds);
  }

  return (
    <Section
      title={t("series.music.generate.title")}
      description={t("series.music.generate.description")}
    >
      <form onSubmit={submit} className="flex flex-col gap-3">
        <Field label={t("series.music.generate.prompt")} htmlFor={ids.prompt}>
          <Textarea
            id={ids.prompt}
            value={prompt}
            maxLength={PROMPT_MAX}
            disabled={disabled}
            onChange={(event) => setPrompt(event.target.value)}
            placeholder={t("series.music.generate.promptPlaceholder")}
            rows={2}
          />
          <CharCount value={prompt} max={PROMPT_MAX} />
        </Field>
        <div className="flex flex-wrap items-start gap-4">
          <Field
            label={t("series.music.generate.duration")}
            htmlFor={ids.duration}
            hint={t("series.music.generate.durationHint", {
              min: DURATION_MIN_S,
              max: DURATION_MAX_S,
              default: DURATION_DEFAULT_S,
            })}
          >
            <Input
              id={ids.duration}
              type="number"
              inputMode="numeric"
              min={DURATION_MIN_S}
              max={DURATION_MAX_S}
              step={5}
              value={duration}
              disabled={disabled}
              onChange={(event) => setDuration(event.target.value)}
              aria-invalid={seconds === null}
              className="w-32 font-mono"
            />
          </Field>
          <Field label={t("series.music.generate.titleLabel")} htmlFor={ids.title}>
            <Input
              id={ids.title}
              value={title}
              maxLength={TITLE_MAX}
              disabled={disabled}
              onChange={(event) => setTitle(event.target.value)}
              autoComplete="off"
              className="w-64"
            />
          </Field>
        </div>
        <ErrorNotice error={estimate.error} />
        <div className="flex flex-wrap items-center gap-3">
          {seconds === null ? null : (
            <p className="text-sm font-medium">
              {costKnown
                ? t("series.music.generate.cost", { cost: formatUsd(estimate.data ?? 0) })
                : t("series.music.generate.costPending")}
            </p>
          )}
          <Button type="submit" className="ml-auto" disabled={!canGenerate || generate.isPending}>
            {generate.isPending ? (
              <Loader2 className="animate-spin" aria-hidden="true" />
            ) : (
              <Sparkles aria-hidden="true" />
            )}
            {t("series.music.generate.submit")}
          </Button>
        </div>
        <ErrorNotice error={generate.error} />
        {generate.data ? (
          <p role="status" className="text-sm text-muted-foreground">
            {t("series.music.generate.done", { cost: formatUsd(generate.data.cost) })}
          </p>
        ) : null}
      </form>
    </Section>
  );
}
