import { useSortable } from "@dnd-kit/sortable";
import { cn } from "cn";
import {
  ArrowDown,
  ArrowUp,
  Check,
  GripVertical,
  Plus,
  Scissors,
  Trash2,
  TriangleAlert,
  X,
} from "lucide-react";
import { useEffect, useId, useState } from "react";
import { useTranslation } from "react-i18next";
import type { Character, CharacterId, Framing, SetLocation, Shot } from "@/bindings";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { NativeSelect } from "@/components/ui/native-select";
import { Textarea } from "@/components/ui/textarea";
import { CharCount, Field } from "@/features/series/parts";
import { formatSeconds } from "@/features/series/violations";
import {
  DESCRIPTION_MAX,
  estimateLineSeconds,
  FRAMINGS,
  LINE_LIMIT_HINT_S,
  LINE_TEXT_MAX,
  SILENT_SHOT_DURATION_S,
  splitLine,
  staleKinds,
  withCharacter,
} from "./script";

export interface ShotCardProps {
  shot: Shot;
  /** Its position in the script, from 1. */
  number: number;
  /** How many shots the script has. */
  count: number;
  /** The characters of the episode (the only ones that can be on screen or speak). */
  cast: Character[];
  /** The sets of the series. */
  sets: SetLocation[];
  /** The engine found the line of this shot too long (and it was not edited since). */
  tooLong?: { estimatedDurationS: number };
  /** Changes the shot. */
  onChange: (change: (shot: Shot) => Shot) => void;
  /** Moves the shot one place up (`-1`) or down (`1`). */
  onMove: (delta: -1 | 1) => void;
  onDelete: () => void;
  /** Splits the line in two shots (FR-012). */
  onSplit: () => void;
}

/** The CSS of a transform (`CSS.Transform.toString` of `@dnd-kit/utilities`). */
function cssTransform(
  transform: { x: number; y: number; scaleX: number; scaleY: number } | null,
): string | undefined {
  if (!transform) return undefined;
  const { x, y, scaleX, scaleY } = transform;
  return `translate3d(${Math.round(x)}px, ${Math.round(y)}px, 0) scaleX(${scaleX}) scaleY(${scaleY})`;
}

/**
 * One shot of the script as a card (FR-011): what is seen, the framing, the camera, the set, who
 * is on screen, and the line. It is a sortable item: a handle drags it (with the pointer or the
 * keyboard), and buttons move it too. What it changes goes up through `onChange`; saving is the
 * editor's.
 */
export function ShotCard({
  shot,
  number,
  count,
  cast,
  sets,
  tooLong,
  onChange,
  onMove,
  onDelete,
  onSplit,
}: ShotCardProps) {
  const { t } = useTranslation();
  const ids = { description: useId(), framing: useId(), set: useId(), camera: useId() };
  const {
    attributes,
    listeners,
    setNodeRef,
    setActivatorNodeRef,
    transform,
    transition,
    isDragging,
  } = useSortable({ id: shot.id });
  const stale = staleKinds(shot);
  const present = shot.charactersPresent ?? [];
  const speakerOnScreen = shot.line && !shot.line.offScreen ? shot.line.speaker : null;

  function togglePresent(id: CharacterId) {
    onChange((current) => {
      const onScreen = current.charactersPresent ?? [];
      return {
        ...current,
        charactersPresent: onScreen.includes(id)
          ? onScreen.filter((other) => other !== id)
          : [...onScreen, id],
      };
    });
  }

  return (
    <article
      ref={setNodeRef}
      aria-label={t("episode.script.shot", { number })}
      style={{ transform: cssTransform(transform), transition }}
      className={cn(
        "flex flex-col gap-4 rounded-xl bg-card p-4 ring-1 ring-foreground/10",
        isDragging && "relative z-10 shadow-lg ring-primary/50",
      )}
    >
      <header className="flex flex-wrap items-center gap-2">
        <Button
          ref={setActivatorNodeRef}
          type="button"
          variant="ghost"
          size="icon-sm"
          aria-label={t("episode.script.drag")}
          className="cursor-grab touch-none"
          {...attributes}
          {...listeners}
        >
          <GripVertical aria-hidden="true" />
        </Button>
        <h3 className="text-sm font-semibold">{t("episode.script.shot", { number })}</h3>
        <div className="ml-auto flex items-center gap-1">
          <Button
            type="button"
            variant="ghost"
            size="icon-sm"
            aria-label={t("episode.script.moveUp")}
            disabled={number === 1}
            onClick={() => onMove(-1)}
          >
            <ArrowUp aria-hidden="true" />
          </Button>
          <Button
            type="button"
            variant="ghost"
            size="icon-sm"
            aria-label={t("episode.script.moveDown")}
            disabled={number === count}
            onClick={() => onMove(1)}
          >
            <ArrowDown aria-hidden="true" />
          </Button>
          <Button
            type="button"
            variant="ghost"
            size="icon-sm"
            aria-label={t("episode.script.deleteShot")}
            onClick={onDelete}
          >
            <Trash2 aria-hidden="true" />
          </Button>
        </div>
      </header>

      {stale.length > 0 ? (
        <p className="flex items-center gap-1.5 text-xs text-warning">
          <TriangleAlert className="size-3.5 shrink-0" aria-hidden="true" />
          {t("episode.script.stale", {
            kinds: stale.map((kind) => t(`episode.script.staleKind.${kind}`)).join(", "),
          })}
        </p>
      ) : null}

      <Field label={t("episode.script.description")} htmlFor={ids.description}>
        <Textarea
          id={ids.description}
          value={shot.visualDescription}
          rows={2}
          onChange={(event) =>
            onChange((current) => ({ ...current, visualDescription: event.target.value }))
          }
        />
        <CharCount value={shot.visualDescription} max={DESCRIPTION_MAX} />
      </Field>

      <div className="grid gap-3 sm:grid-cols-3">
        <Field label={t("episode.script.framing.label")} htmlFor={ids.framing}>
          <NativeSelect
            id={ids.framing}
            className="w-full"
            value={shot.framing}
            onChange={(event) =>
              onChange((current) => ({ ...current, framing: event.target.value as Framing }))
            }
          >
            {FRAMINGS.map((framing) => (
              <option key={framing} value={framing}>
                {t(`episode.script.framing.${framing}`)}
              </option>
            ))}
          </NativeSelect>
        </Field>
        <Field label={t("episode.script.set")} htmlFor={ids.set}>
          <NativeSelect
            id={ids.set}
            className="w-full"
            value={shot.setId ?? ""}
            onChange={(event) =>
              onChange((current) => ({ ...current, setId: event.target.value || null }))
            }
          >
            <option value="">{t("episode.script.noSet")}</option>
            {sets.map((set) => (
              <option key={set.id} value={set.id}>
                {set.name}
              </option>
            ))}
          </NativeSelect>
        </Field>
        <Field label={t("episode.script.camera")} htmlFor={ids.camera}>
          <Input
            id={ids.camera}
            value={shot.cameraMotion ?? ""}
            placeholder={t("episode.script.cameraPlaceholder")}
            autoComplete="off"
            onChange={(event) =>
              onChange((current) => ({ ...current, cameraMotion: event.target.value || null }))
            }
          />
        </Field>
      </div>

      <fieldset className="flex flex-col gap-1.5">
        <legend className="text-sm font-medium">{t("episode.script.present")}</legend>
        <div className="flex flex-wrap gap-1.5">
          {cast.map((character) => {
            const on = present.includes(character.id);
            return (
              <button
                key={character.id}
                type="button"
                aria-pressed={on}
                disabled={on && speakerOnScreen === character.id}
                onClick={() => togglePresent(character.id)}
                className={cn(
                  "inline-flex h-7 items-center gap-1 rounded-full border px-2.5 text-xs font-medium transition-colors",
                  "focus-visible:outline-2 focus-visible:outline-ring disabled:cursor-not-allowed",
                  on
                    ? "border-primary/40 bg-primary/15 text-foreground"
                    : "border-border text-muted-foreground hover:bg-muted",
                )}
              >
                {on ? <Check className="size-3" aria-hidden="true" /> : null}
                {character.name}
              </button>
            );
          })}
        </div>
      </fieldset>

      {shot.line ? (
        <LineFields
          line={shot.line}
          cast={cast}
          tooLong={tooLong}
          onChange={onChange}
          onSplit={onSplit}
        />
      ) : (
        <SilentFields shot={shot} cast={cast} onChange={onChange} />
      )}
    </article>
  );
}

// ------------------------------------------------------------------------------- a silent shot

function SilentFields({
  shot,
  cast,
  onChange,
}: {
  shot: Shot;
  cast: Character[];
  onChange: ShotCardProps["onChange"];
}) {
  const { t } = useTranslation();
  const durationId = useId();
  const [text, setText] = useState(String(shot.plannedDurationS));
  useEffect(() => setText(String(shot.plannedDurationS)), [shot.plannedDurationS]);

  function addLine() {
    const speaker = (shot.charactersPresent ?? []).find((id) => cast.some((c) => c.id === id));
    const first = speaker ?? cast[0]?.id;
    if (!first) return;
    onChange((current) => ({
      ...current,
      line: { speaker: first, text: "", emotion: "", offScreen: false },
      charactersPresent: withCharacter(current.charactersPresent ?? [], first),
      plannedDurationS: estimateLineSeconds(""),
    }));
  }

  return (
    <div className="flex flex-wrap items-end gap-3">
      <Field label={t("episode.script.duration")} htmlFor={durationId} className="w-40">
        <Input
          id={durationId}
          type="number"
          min={0.5}
          step={0.5}
          value={text}
          onChange={(event) => {
            setText(event.target.value);
            const seconds = Number(event.target.value);
            if (event.target.value !== "" && Number.isFinite(seconds) && seconds > 0) {
              onChange((current) => ({ ...current, plannedDurationS: seconds }));
            }
          }}
          onBlur={() => setText(String(shot.plannedDurationS))}
        />
      </Field>
      <Button type="button" variant="secondary" size="sm" onClick={addLine}>
        <Plus aria-hidden="true" />
        {t("episode.script.addLine")}
      </Button>
    </div>
  );
}

// ------------------------------------------------------------------------------- a line

function LineFields({
  line,
  cast,
  tooLong,
  onChange,
  onSplit,
}: {
  line: NonNullable<Shot["line"]>;
  cast: Character[];
  tooLong: ShotCardProps["tooLong"];
  onChange: ShotCardProps["onChange"];
  onSplit: () => void;
}) {
  const { t, i18n } = useTranslation();
  const ids = { speaker: useId(), text: useId(), emotion: useId(), offScreen: useId() };
  const seconds = formatSeconds(estimateLineSeconds(line.text), i18n.language);
  const canSplit = splitLine(line.text) !== null;

  const changeLine = (change: (line: NonNullable<Shot["line"]>) => NonNullable<Shot["line"]>) =>
    onChange((current) => (current.line ? { ...current, line: change(current.line) } : current));

  return (
    <div className="flex flex-col gap-3 rounded-lg border bg-muted/20 p-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h4 className="text-sm font-medium">{t("episode.script.line")}</h4>
        <Button
          type="button"
          variant="ghost"
          size="xs"
          onClick={() =>
            onChange((current) => ({
              ...current,
              line: null,
              plannedDurationS: SILENT_SHOT_DURATION_S,
            }))
          }
        >
          <X aria-hidden="true" />
          {t("episode.script.removeLine")}
        </Button>
      </div>

      {tooLong ? (
        <div className="flex flex-wrap items-center gap-2 rounded-md bg-warning/10 p-2 text-sm text-warning">
          <TriangleAlert className="size-4 shrink-0" aria-hidden="true" />
          <span className="min-w-0 flex-1">
            {tooLong.estimatedDurationS > LINE_LIMIT_HINT_S
              ? t("episode.script.lineTooLong", {
                  seconds: formatSeconds(tooLong.estimatedDurationS, i18n.language),
                  max: LINE_LIMIT_HINT_S,
                })
              : t("episode.script.lineTooLongShort", {
                  seconds: formatSeconds(tooLong.estimatedDurationS, i18n.language),
                })}
          </span>
          <Button type="button" variant="outline" size="sm" disabled={!canSplit} onClick={onSplit}>
            <Scissors aria-hidden="true" />
            {t("episode.script.split")}
          </Button>
        </div>
      ) : null}

      <div className="grid gap-3 sm:grid-cols-2">
        <Field label={t("episode.script.speaker")} htmlFor={ids.speaker}>
          <NativeSelect
            id={ids.speaker}
            className="w-full"
            value={line.speaker}
            onChange={(event) => {
              const speaker = event.target.value;
              onChange((current) =>
                current.line
                  ? {
                      ...current,
                      line: { ...current.line, speaker },
                      // Whoever speaks on screen is on screen.
                      charactersPresent: current.line.offScreen
                        ? current.charactersPresent
                        : withCharacter(current.charactersPresent ?? [], speaker),
                    }
                  : current,
              );
            }}
          >
            {cast.map((character) => (
              <option key={character.id} value={character.id}>
                {character.name}
              </option>
            ))}
          </NativeSelect>
        </Field>
        <Field label={t("episode.script.emotion")} htmlFor={ids.emotion}>
          <Input
            id={ids.emotion}
            value={line.emotion}
            placeholder={t("episode.script.emotionPlaceholder")}
            autoComplete="off"
            onChange={(event) =>
              changeLine((current) => ({ ...current, emotion: event.target.value }))
            }
          />
        </Field>
      </div>

      <Field label={t("episode.script.lineText")} htmlFor={ids.text}>
        <Textarea
          id={ids.text}
          value={line.text}
          rows={2}
          onChange={(event) => {
            const text = event.target.value;
            onChange((current) =>
              current.line
                ? {
                    ...current,
                    line: { ...current.line, text },
                    plannedDurationS: estimateLineSeconds(text),
                  }
                : current,
            );
          }}
        />
        <div className="flex flex-wrap items-center justify-between gap-2">
          <CharCount value={line.text} max={LINE_TEXT_MAX} />
          <span
            className="text-xs tabular-nums text-muted-foreground"
            title={t("episode.script.durationHint")}
          >
            {t("episode.script.seconds", { seconds })}
          </span>
        </div>
      </Field>

      <label htmlFor={ids.offScreen} className="flex w-fit items-center gap-2 text-sm">
        <input
          id={ids.offScreen}
          type="checkbox"
          checked={line.offScreen}
          className="size-4 accent-primary"
          onChange={(event) => {
            const offScreen = event.target.checked;
            onChange((current) =>
              current.line
                ? {
                    ...current,
                    line: { ...current.line, offScreen },
                    charactersPresent: offScreen
                      ? current.charactersPresent
                      : withCharacter(current.charactersPresent ?? [], current.line.speaker),
                  }
                : current,
            );
          }}
        />
        {t("episode.script.offScreen")}
      </label>
      <p className="-mt-2 text-xs text-muted-foreground">{t("episode.script.offScreenHint")}</p>
    </div>
  );
}
