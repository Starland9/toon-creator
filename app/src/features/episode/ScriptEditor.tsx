import {
  type Announcements,
  closestCenter,
  DndContext,
  type DragEndEvent,
  KeyboardSensor,
  PointerSensor,
  useSensor,
  useSensors,
} from "@dnd-kit/core";
import {
  SortableContext,
  sortableKeyboardCoordinates,
  verticalListSortingStrategy,
} from "@dnd-kit/sortable";
import { CircleCheck, CircleDashed, CircleX, Loader2, Plus, TriangleAlert } from "lucide-react";
import { useId, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  type AppError,
  commands,
  type Episode,
  type ScriptValidation,
  type ScriptWarning,
  type Series,
} from "@/bindings";
import {
  AlertDialog,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { Button } from "@/components/ui/button";
import { ErrorNotice } from "@/features/series/ErrorNotice";
import { violationsOf } from "@/features/series/violations";
import { errorMessage, queryKeys, useCommandMutation } from "@/lib/ipc";
import { useFormatUsd } from "@/lib/money";
import { EstimatePanel } from "./EstimatePanel";
import { useEpisodeEstimate } from "./hooks";
import { PublicationEditor } from "./PublicationEditor";
import { ShotCard } from "./ShotCard";
import { lineTooLongByShot, moveShot, newShot, reorderOnDragEnd, splitShot } from "./script";
import { type SaveStatus, useScriptDraft } from "./useScriptDraft";
import { episodeViolationMessage } from "./violations";

interface ScriptEditorProps {
  series: Series;
  /** An episode at the stage `ScriptDraft`. */
  episode: Episode;
  /** What the engine says about the saved script (the lines too long). */
  warnings: readonly ScriptWarning[];
  /** The script was validated; `nextStep` tells why the storyboard could not start, if so. */
  onValidated: (validation: ScriptValidation) => void;
}

const STATUS_ICON: Record<SaveStatus, typeof CircleCheck> = {
  saved: CircleCheck,
  pending: CircleDashed,
  saving: Loader2,
  incomplete: TriangleAlert,
  error: CircleX,
};

/**
 * The script of an episode, editable until it is validated (US3, FR-011..FR-013): the shots as
 * cards that can be reordered, added, deleted and split, the publication text, the cost estimate
 * of the whole episode, and the button of the first pause. Edits are saved by themselves a moment
 * after the last one (`useScriptDraft`); the estimate and the warnings are reloaded after each
 * save.
 */
export function ScriptEditor({ series, episode, warnings, onValidated }: ScriptEditorProps) {
  const { t } = useTranslation();
  const formatUsd = useFormatUsd();
  const { draft, edit, editShot, flush, status, error } = useScriptDraft(series.id, episode);
  const [confirming, setConfirming] = useState(false);
  const estimate = useEpisodeEstimate(series.id, episode.id);
  const dndId = useId();

  const cast = (series.characters ?? []).filter((character) => episode.cast.includes(character.id));
  const sets = series.sets ?? [];

  // The engine measured the saved script: a warning is valid while the line is the one it measured.
  const measured = useMemo(() => {
    const saved = new Map(episode.script?.shots.map((shot) => [shot.id, shot.line?.text]) ?? []);
    const tooLong = lineTooLongByShot(warnings);
    return (shotId: string, text: string | undefined) =>
      saved.get(shotId) === text ? tooLong.get(shotId) : undefined;
  }, [episode.script, warnings]);

  const sensors = useSensors(
    useSensor(PointerSensor, { activationConstraint: { distance: 5 } }),
    useSensor(KeyboardSensor, { coordinateGetter: sortableKeyboardCoordinates }),
  );

  const numberOf = (id: string | number) => draft.shots.findIndex((shot) => shot.id === id) + 1;
  const announcements: Announcements = {
    onDragStart: ({ active }) => t("episode.script.dnd.start", { number: numberOf(active.id) }),
    onDragOver: ({ over }) =>
      over ? t("episode.script.dnd.over", { number: numberOf(over.id) }) : undefined,
    onDragEnd: ({ over }) =>
      over ? t("episode.script.dnd.end", { number: numberOf(over.id) }) : undefined,
    onDragCancel: () => t("episode.script.dnd.cancel"),
  };

  function onDragEnd(event: DragEndEvent) {
    edit((current) => {
      const shots = reorderOnDragEnd(current.shots, event);
      return shots === current.shots ? current : { ...current, shots };
    });
  }

  const validate = useCommandMutation(() => commands.scriptValidate(series.id, episode.id), {
    invalidates: [queryKeys.episode(episode.id)],
    onSuccess: (validation) => {
      setConfirming(false);
      onValidated(validation);
    },
  });

  /** Saves what is pending first: the script that is validated is the one on screen. */
  async function confirm() {
    const saved = await flush();
    if (!saved) {
      setConfirming(false);
      return;
    }
    validate.mutate();
  }

  const StatusIcon = STATUS_ICON[status];
  const canValidate = status !== "incomplete" && draft.shots.length > 0;

  return (
    <div className="grid gap-6 lg:grid-cols-[minmax(0,1fr)_20rem]">
      <div className="flex min-w-0 flex-col gap-4">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <h2 className="text-lg font-semibold tracking-tight">{t("episode.script.title")}</h2>
          <p
            role="status"
            data-status={status}
            className="flex items-center gap-1.5 text-sm text-muted-foreground"
          >
            <StatusIcon
              className={status === "saving" ? "size-4 animate-spin" : "size-4"}
              aria-hidden="true"
            />
            {t(`episode.script.save.${status}`)}
          </p>
        </div>
        <p className="text-sm text-muted-foreground">{t("episode.script.intro")}</p>
        <SaveErrors error={error} />

        <DndContext
          id={dndId}
          sensors={sensors}
          collisionDetection={closestCenter}
          onDragEnd={onDragEnd}
          accessibility={{
            announcements,
            screenReaderInstructions: { draggable: t("episode.script.dnd.instructions") },
          }}
        >
          <SortableContext
            items={draft.shots.map((shot) => shot.id)}
            strategy={verticalListSortingStrategy}
          >
            <div className="flex flex-col gap-4">
              {draft.shots.map((shot, index) => (
                <ShotCard
                  key={shot.id}
                  shot={shot}
                  number={index + 1}
                  count={draft.shots.length}
                  cast={cast}
                  sets={sets}
                  tooLong={measured(shot.id, shot.line?.text)}
                  onChange={(change) => editShot(shot.id, change)}
                  onMove={(delta) =>
                    edit((current) => {
                      const shots = moveShot(current.shots, index, index + delta);
                      return shots === current.shots ? current : { ...current, shots };
                    })
                  }
                  onDelete={() =>
                    edit((current) => ({
                      ...current,
                      shots: current.shots.filter((other) => other.id !== shot.id),
                    }))
                  }
                  onSplit={() =>
                    edit((current) => {
                      const shots = splitShot(current.shots, index);
                      return shots === current.shots ? current : { ...current, shots };
                    })
                  }
                />
              ))}
            </div>
          </SortableContext>
        </DndContext>

        <div>
          <Button
            type="button"
            variant="secondary"
            onClick={() =>
              edit((current) => ({
                ...current,
                shots: [...current.shots, newShot(current.shots.at(-1))],
              }))
            }
          >
            <Plus aria-hidden="true" />
            {t("episode.script.addShot")}
          </Button>
        </div>

        <PublicationEditor
          publication={draft.publication}
          summary={draft.summary}
          onCaption={(caption) =>
            edit((current) => ({
              ...current,
              publication: { ...current.publication, caption },
            }))
          }
          onHashtags={(hashtags) =>
            edit((current) => ({
              ...current,
              publication: { ...current.publication, hashtags },
            }))
          }
          onSummary={(summary) => edit((current) => ({ ...current, summary }))}
        />
      </div>

      <aside className="flex flex-col gap-4 lg:sticky lg:top-6 lg:self-start">
        <EstimatePanel seriesId={series.id} episodeId={episode.id} />
        <div className="flex flex-col gap-2 rounded-xl bg-card p-4 ring-1 ring-foreground/10">
          <p className="text-sm text-muted-foreground">{t("episode.validate.intro")}</p>
          <Button
            type="button"
            disabled={!canValidate}
            onClick={() => {
              validate.reset();
              setConfirming(true);
            }}
          >
            {t("episode.validate.button")}
          </Button>
        </div>
      </aside>

      <AlertDialog
        open={confirming}
        onOpenChange={(open) => !validate.isPending && setConfirming(open)}
      >
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t("episode.validate.title")}</AlertDialogTitle>
            <AlertDialogDescription>{t("episode.validate.body")}</AlertDialogDescription>
          </AlertDialogHeader>
          {estimate.data ? (
            <p className="text-sm">
              {t("episode.validate.cost", {
                total: formatUsd(estimate.data.total),
                cap: formatUsd(estimate.data.cap),
              })}
            </p>
          ) : null}
          <ErrorNotice error={validate.error} />
          <AlertDialogFooter>
            <AlertDialogCancel asChild>
              <Button variant="outline" disabled={validate.isPending}>
                {t("common.cancel")}
              </Button>
            </AlertDialogCancel>
            <Button onClick={() => void confirm()} disabled={validate.isPending}>
              {validate.isPending ? <Loader2 className="animate-spin" aria-hidden="true" /> : null}
              {t("episode.validate.confirm")}
            </Button>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  );
}

/**
 * Why the engine refused the script: one line per rule broken, with the shot it is about; or the
 * message of the error when it is not a validation.
 */
function SaveErrors({ error }: { error: AppError | null }) {
  const { t } = useTranslation();
  if (!error) return null;
  const violations = violationsOf(error);
  return (
    <div role="alert" className="flex flex-col gap-1 text-sm text-destructive">
      {violations.length > 0 ? (
        violations.map((violation) => {
          const shot = /^script\.shots\[(\d+)\]/.exec(violation.path)?.[1];
          return (
            <p key={`${violation.path}:${violation.code}`} className="flex items-start gap-2">
              <TriangleAlert className="mt-0.5 size-4 shrink-0" aria-hidden="true" />
              <span>
                {shot === undefined
                  ? null
                  : `${t("episode.script.shot", { number: Number(shot) + 1 })} : `}
                {episodeViolationMessage(t, violation)}
              </span>
            </p>
          );
        })
      ) : (
        <p className="flex items-start gap-2">
          <TriangleAlert className="mt-0.5 size-4 shrink-0" aria-hidden="true" />
          <span>{errorMessage(t, error)}</span>
        </p>
      )}
    </div>
  );
}
