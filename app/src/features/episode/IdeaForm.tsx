import { Loader2, UserRound } from "lucide-react";
import { type FormEvent, useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link, useNavigate } from "react-router";
import { type Character, commands, type Series } from "@/bindings";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";
import { ErrorNotice } from "@/features/series/ErrorNotice";
import { useSeriesAssetUrl } from "@/features/series/hooks";
import { Field } from "@/features/series/parts";
import { queryKeys, useCommandMutation } from "@/lib/ipc";
import { DEFAULT_TARGET_DURATION, TARGET_DURATION_BOUNDS } from "./script";

interface IdeaFormProps {
  series: Series;
  /** The episode was created (the form is about to leave for its page). */
  onCreated?: () => void;
}

/** A whole number of seconds typed in a field; what is not a number is `0`, which the engine refuses. */
function seconds(text: string): number {
  const value = Math.round(Number(text));
  return Number.isFinite(value) ? value : 0;
}

/**
 * The idea of a new episode (US3): an optional title, the idea, the tone, the target duration
 * and the characters that are in it. Creating the episode launches the writing of its script
 * (FR-014) and opens its page; if the script could not be queued the page says why.
 */
export function IdeaForm({ series, onCreated }: IdeaFormProps) {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const ids = {
    title: useId(),
    idea: useId(),
    tone: useId(),
    min: useId(),
    max: useId(),
  };
  const characters = series.characters ?? [];
  const [title, setTitle] = useState("");
  const [idea, setIdea] = useState("");
  const [tone, setTone] = useState("");
  const [minS, setMinS] = useState(String(DEFAULT_TARGET_DURATION.minS));
  const [maxS, setMaxS] = useState(String(DEFAULT_TARGET_DURATION.maxS));
  // Most episodes have the whole cast: everyone is in, and the user takes out who is not.
  const [cast, setCast] = useState<string[]>(() => characters.map((character) => character.id));

  const create = useCommandMutation(
    () =>
      commands.episodeCreate(
        series.id,
        title,
        idea,
        tone,
        { minS: seconds(minS), maxS: seconds(maxS) },
        cast,
      ),
    {
      invalidates: [queryKeys.seriesDetail(series.id), queryKeys.series()],
      onSuccess: (created) => {
        onCreated?.();
        navigate(`/series/${series.id}/episodes/${created.episode.id}`, {
          state: created.scriptError ? { scriptError: created.scriptError } : null,
        });
      },
    },
  );

  const withoutVoice = characters.filter(
    (character) => cast.includes(character.id) && !character.voice,
  );

  function submit(event: FormEvent) {
    event.preventDefault();
    create.mutate();
  }

  return (
    <form onSubmit={submit} className="flex flex-col gap-4">
      <Field label={t("episode.form.title")} htmlFor={ids.title} hint={t("episode.form.titleHint")}>
        <Input
          id={ids.title}
          value={title}
          onChange={(event) => setTitle(event.target.value)}
          autoComplete="off"
        />
      </Field>

      <Field label={t("episode.form.idea")} htmlFor={ids.idea} hint={t("episode.form.ideaHint")}>
        <Textarea
          id={ids.idea}
          value={idea}
          rows={4}
          onChange={(event) => setIdea(event.target.value)}
        />
      </Field>

      <Field label={t("episode.form.tone")} htmlFor={ids.tone} hint={t("episode.form.toneHint")}>
        <Input
          id={ids.tone}
          value={tone}
          placeholder={t("episode.form.tonePlaceholder")}
          onChange={(event) => setTone(event.target.value)}
          autoComplete="off"
        />
      </Field>

      <fieldset className="flex flex-col gap-2">
        <legend className="text-sm font-medium">{t("episode.form.duration")}</legend>
        <div className="flex flex-wrap gap-3">
          <Field label={t("episode.form.min")} htmlFor={ids.min} className="w-44">
            <Input
              id={ids.min}
              type="number"
              min={TARGET_DURATION_BOUNDS.min}
              max={TARGET_DURATION_BOUNDS.max}
              value={minS}
              onChange={(event) => setMinS(event.target.value)}
            />
          </Field>
          <Field label={t("episode.form.max")} htmlFor={ids.max} className="w-44">
            <Input
              id={ids.max}
              type="number"
              min={TARGET_DURATION_BOUNDS.min}
              max={TARGET_DURATION_BOUNDS.max}
              value={maxS}
              onChange={(event) => setMaxS(event.target.value)}
            />
          </Field>
        </div>
      </fieldset>

      <fieldset className="flex flex-col gap-2">
        <legend className="text-sm font-medium">{t("episode.form.cast")}</legend>
        <ul className="grid gap-2 sm:grid-cols-2">
          {characters.map((character) => (
            <li key={character.id}>
              <CastOption
                seriesId={series.id}
                character={character}
                checked={cast.includes(character.id)}
                onChange={(checked) =>
                  setCast((current) =>
                    checked
                      ? [...current, character.id]
                      : current.filter((id) => id !== character.id),
                  )
                }
              />
            </li>
          ))}
        </ul>
        {withoutVoice.length > 0 ? (
          <p className="text-sm text-warning">
            {t("episode.form.noVoice", {
              count: withoutVoice.length,
              names: withoutVoice.map((character) => character.name).join(", "),
            })}{" "}
            <Link
              to={`/series/${series.id}?tab=characters`}
              className="text-foreground underline underline-offset-4"
            >
              {t("episode.nextStep.chooseVoices")}
            </Link>
          </p>
        ) : null}
      </fieldset>

      <p className="text-xs text-muted-foreground">{t("episode.form.autoScript")}</p>
      <ErrorNotice error={create.error} />
      <div className="flex justify-end">
        <Button type="submit" disabled={create.isPending}>
          {create.isPending ? <Loader2 className="animate-spin" aria-hidden="true" /> : null}
          {t("episode.form.submit")}
        </Button>
      </div>
    </form>
  );
}

/** One character of the series: a checkbox with its picture, and a note if it has no voice. */
function CastOption({
  seriesId,
  character,
  checked,
  onChange,
}: {
  seriesId: string;
  character: Character;
  checked: boolean;
  onChange: (checked: boolean) => void;
}) {
  const { t } = useTranslation();
  const picture = useSeriesAssetUrl(seriesId, character.referenceImages?.[0]);
  return (
    <label className="flex cursor-pointer items-center gap-3 rounded-lg border p-2 has-[:checked]:border-primary/50 has-[:checked]:bg-primary/5">
      <input
        type="checkbox"
        checked={checked}
        className="size-4 accent-primary"
        onChange={(event) => onChange(event.target.checked)}
      />
      {picture ? (
        <img src={picture} alt="" className="size-10 shrink-0 rounded-md bg-muted object-cover" />
      ) : (
        <span className="flex size-10 shrink-0 items-center justify-center rounded-md bg-muted text-muted-foreground">
          <UserRound className="size-5" aria-hidden="true" />
        </span>
      )}
      <span className="min-w-0 flex-1 truncate text-sm font-medium">{character.name}</span>
      {character.voice ? null : (
        <Badge variant="outline" className="border-warning/40 text-warning">
          {t("series.voice.none")}
        </Badge>
      )}
    </label>
  );
}

/** The dialog that holds the form of a new episode. */
export function NewEpisodeDialog({
  series,
  open,
  onOpenChange,
}: {
  series: Series;
  open: boolean;
  onOpenChange: (open: boolean) => void;
}) {
  const { t } = useTranslation();
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="max-h-[90vh] overflow-y-auto sm:max-w-2xl">
        <DialogHeader>
          <DialogTitle>{t("episode.form.dialogTitle")}</DialogTitle>
          <DialogDescription>{t("episode.form.dialogDescription")}</DialogDescription>
        </DialogHeader>
        <IdeaForm series={series} onCreated={() => onOpenChange(false)} />
      </DialogContent>
    </Dialog>
  );
}
