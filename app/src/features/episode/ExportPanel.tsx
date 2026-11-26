import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { Check, Clipboard, FolderOpen, Loader2, PackageCheck, TriangleAlert } from "lucide-react";
import { useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { commands, type Episode, type NonCommercialUse } from "@/bindings";
import { Button } from "@/components/ui/button";
import { NativeSelect } from "@/components/ui/native-select";
import { Field, Section } from "@/features/series/parts";
import { useRenderStore } from "@/lib/events";
import { useCommandMutation, useCommandQuery } from "@/lib/ipc";
import { useMediaUrl } from "@/lib/media";
import { CommitInput } from "./EditControls";
import { EditError } from "./EditError";
import { keyframeOf, shotNumber, shotsOf } from "./edit";
import { useEditUpdate, useWorkspacePath } from "./editHooks";
import { useEditStore } from "./editStore";
import { NoncommercialExportDialog, noncommercialUsesOf } from "./NoncommercialExportDialog";
import { RenderFailure, RenderProgress } from "./RenderStatus";

/** The longest cover title the engine accepts, in characters (it checks it too). */
const COVER_TITLE_MAX = 60;

interface ExportPanelProps {
  seriesId: string;
  episode: Episode;
}

/**
 * The end of the line (FR-034, FR-034a, FR-035): the cover (the key image of a shot with a big
 * title, drawn for free so that it can be judged before exporting), then the export itself, which
 * makes the 1080 x 1920 video, the cover and the text of the publication in a new folder. It costs
 * nothing, so an edited episode is exported again as often as needed.
 *
 * An episode that uses the output of a model whose licence forbids commercial use (Voxtral) is not
 * exported before the user confirmed (FR-041): the engine says which models and which shots, the
 * dialog asks, and only a confirmation sends the export with `acknowledgeNoncommercial`.
 */
export function ExportPanel({ seriesId, episode }: ExportPanelProps) {
  const { t } = useTranslation();
  const ids = { shot: useId(), title: useId() };
  const saved = episode.edit?.cover ?? {};
  const [shotId, setShotId] = useState(saved.shotId ?? "");
  const [title, setTitle] = useState(saved.title ?? "");
  const [copied, setCopied] = useState(false);
  const [openFailed, setOpenFailed] = useState(false);
  /** The models the user is asked to confirm, `null` while nothing is asked. */
  const [asking, setAsking] = useState<NonCommercialUse[] | null>(null);
  const workspace = useWorkspacePath();

  const shots = shotsOf(episode).filter((shot) => keyframeOf(shot));
  const chosen = shotId || null;
  const chosenTitle = title.trim() || null;
  const dirty = chosen !== (saved.shotId ?? null) || chosenTitle !== (saved.title ?? null);

  const cover = useCommandQuery(
    ["coverPreview", seriesId, episode.id, chosen, chosenTitle],
    () => commands.coverPreview(seriesId, episode.id, chosen, chosenTitle),
    // The file is rewritten at each drawing: what was drawn once is not drawn again.
    { staleTime: Number.POSITIVE_INFINITY, enabled: shots.length > 0 },
  );
  const coverFile = useMediaUrl(cover.data?.imagePath);
  const coverSrc = coverFile ? `${coverFile}?v=${cover.dataUpdatedAt}` : undefined;

  const saveCover = useEditUpdate(seriesId, episode.id);
  const started = useEditStore((state) => state.exports[episode.id]);
  const remember = useEditStore((state) => state.rememberExport);
  const render = useRenderStore((state) => (started ? state.renders[started.renderId] : undefined));
  // What the engine says about the licences of the models the episode uses, asked before every
  // export: free, and read from the takes as they are now.
  const licenses = useCommandMutation(() =>
    commands.episodeNoncommercialModels(seriesId, episode.id),
  );
  const start = useCommandMutation(
    (acknowledgeNoncommercial: boolean) =>
      commands.exportRender(seriesId, episode.id, acknowledgeNoncommercial),
    {
      onSuccess: (renderId) => remember(episode.id, renderId),
      // The list was empty a moment ago but the engine knows better (a voice changed since): the
      // refusal is the same question, not an error.
      onError: (error) => {
        const uses = noncommercialUsesOf(error);
        if (uses.length > 0) setAsking(uses);
      },
    },
  );
  const cancel = useCommandMutation((renderId: string) => commands.renderCancel(renderId));

  // Between the answer of `export_render` and its first `render://progress` there is no state
  // yet: the render is on its way all the same.
  const running =
    start.isPending ||
    saveCover.isPending ||
    (started !== undefined && (!render || render.status === "running"));
  const result = render?.status === "done" ? render : undefined;
  const exported = episode.stage === "Exported";

  async function exportNow() {
    if (dirty) {
      // What is exported is what the preview shows: the cover is saved first.
      try {
        await saveCover.mutateAsync({ cover: { shotId: chosen, title: chosenTitle } });
      } catch {
        return; // the error is shown under the button
      }
    }
    let uses: NonCommercialUse[];
    try {
      uses = await licenses.mutateAsync();
    } catch {
      return; // the error is shown under the button
    }
    if (uses.length > 0) setAsking(uses);
    else start.mutate(false);
  }

  function confirmNoncommercial() {
    setAsking(null);
    start.mutate(true);
  }

  // A refusal that lists the models is the question of the dialog, not an error.
  const startError = noncommercialUsesOf(start.error).length > 0 ? null : start.error;
  const caption = captionOf(episode);
  async function copyCaption() {
    try {
      await navigator.clipboard.writeText(caption);
      setCopied(true);
    } catch {
      setCopied(false);
    }
  }

  async function openFolder(video: string) {
    setOpenFailed(false);
    try {
      await revealItemInDir(absolute(workspace, video));
    } catch {
      setOpenFailed(true);
    }
  }

  return (
    <Section title={t("episode.edit.export.title")} description={t("episode.edit.export.intro")}>
      <div className="grid gap-6 sm:grid-cols-[11rem_minmax(0,1fr)]">
        <div className="flex flex-col gap-2">
          <h4 className="text-sm font-medium">{t("episode.edit.export.cover")}</h4>
          {coverSrc ? (
            <img
              src={coverSrc}
              alt={t("episode.edit.export.coverAlt")}
              className="aspect-[9/16] w-full rounded-lg bg-muted object-cover"
            />
          ) : (
            <div className="flex aspect-[9/16] w-full items-center justify-center rounded-lg border border-dashed bg-muted/40 p-2 text-center text-xs text-muted-foreground">
              {cover.isFetching ? (
                <Loader2 className="size-5 animate-spin" aria-hidden="true" />
              ) : (
                t("episode.edit.export.noCover")
              )}
            </div>
          )}
        </div>

        <div className="flex min-w-0 flex-col gap-4">
          <div className="flex flex-wrap items-start gap-3">
            <Field label={t("episode.edit.export.coverShot")} htmlFor={ids.shot}>
              <NativeSelect
                id={ids.shot}
                value={shotId}
                disabled={shots.length === 0}
                onChange={(event) => setShotId(event.target.value)}
              >
                <option value="">{t("episode.edit.export.firstShot")}</option>
                {shots.map((shot) => (
                  <option key={shot.id} value={shot.id}>
                    {t("episode.edit.timeline.shot", { number: shotNumber(episode, shot.id) })}
                  </option>
                ))}
              </NativeSelect>
            </Field>
            <Field
              label={t("episode.edit.export.coverTitle")}
              htmlFor={ids.title}
              className="min-w-48 flex-1"
            >
              <CommitInput
                id={ids.title}
                saved={title}
                maxLength={COVER_TITLE_MAX}
                autoComplete="off"
                placeholder={episode.title}
                onCommit={setTitle}
              />
            </Field>
          </div>
          <EditError error={cover.error} />

          <div className="flex flex-col gap-2">
            {running ? (
              <RenderProgress
                render={render}
                onCancel={() => started && cancel.mutate(started.renderId)}
                cancelling={cancel.isPending}
              />
            ) : (
              <div className="flex flex-wrap items-center gap-3">
                <Button
                  type="button"
                  onClick={() => void exportNow()}
                  disabled={shots.length === 0 || licenses.isPending}
                >
                  {start.isPending || licenses.isPending ? (
                    <Loader2 className="animate-spin" aria-hidden="true" />
                  ) : (
                    <PackageCheck aria-hidden="true" />
                  )}
                  {t(
                    exported || result ? "episode.edit.export.again" : "episode.edit.export.button",
                  )}
                </Button>
                <p className="text-sm text-muted-foreground">{t("episode.edit.export.free")}</p>
              </div>
            )}
            <RenderFailure render={render} />
            <EditError error={startError ?? licenses.error ?? saveCover.error ?? cancel.error} />
          </div>

          {result ? (
            <div role="status" className="flex flex-col gap-3 rounded-lg bg-success/10 p-3 text-sm">
              <p className="flex items-center gap-2 font-medium">
                <Check className="size-4 text-success" aria-hidden="true" />
                {t("episode.edit.export.done")}
              </p>
              <dl className="flex flex-col gap-1">
                <div className="flex flex-col">
                  <dt className="text-xs text-muted-foreground">
                    {t("episode.edit.export.video")}
                  </dt>
                  <dd className="break-all font-mono text-xs">
                    {absolute(workspace, result.outputPath ?? "")}
                  </dd>
                </div>
                {result.publicationPath ? (
                  <div className="flex flex-col">
                    <dt className="text-xs text-muted-foreground">
                      {t("episode.edit.export.publication")}
                    </dt>
                    <dd className="break-all font-mono text-xs">
                      {absolute(workspace, result.publicationPath)}
                    </dd>
                  </div>
                ) : null}
              </dl>
              <div className="flex flex-wrap gap-2">
                <Button
                  type="button"
                  variant="secondary"
                  size="sm"
                  onClick={() => void openFolder(result.outputPath ?? "")}
                >
                  <FolderOpen aria-hidden="true" />
                  {t("episode.edit.export.openFolder")}
                </Button>
                <Button
                  type="button"
                  variant="secondary"
                  size="sm"
                  disabled={caption === ""}
                  onClick={() => void copyCaption()}
                >
                  <Clipboard aria-hidden="true" />
                  {t("episode.edit.export.copyCaption")}
                </Button>
              </div>
              {copied ? (
                <p role="status" className="text-xs text-muted-foreground">
                  {t("episode.edit.export.copied")}
                </p>
              ) : null}
              {openFailed ? (
                <p role="alert" className="text-xs text-destructive">
                  {t("episode.edit.export.openFailed")}
                </p>
              ) : null}
            </div>
          ) : exported && !running ? (
            <p className="text-sm text-muted-foreground">
              {t("episode.edit.export.alreadyExported")}
            </p>
          ) : null}

          <p className="flex items-start gap-2 rounded-lg border border-warning/40 bg-warning/10 p-3 text-sm">
            <TriangleAlert className="mt-0.5 size-4 shrink-0 text-warning" aria-hidden="true" />
            {t("episode.edit.export.aiLabel")}
          </p>
        </div>
      </div>

      <NoncommercialExportDialog
        uses={asking}
        onConfirm={confirmNoncommercial}
        onCancel={() => setAsking(null)}
      />
    </Section>
  );
}

/** The text to paste under the video: the caption, then the hashtags on a line of their own. */
export function captionOf(episode: Episode): string {
  const caption = episode.publication?.caption?.trim() ?? "";
  const hashtags = (episode.publication?.hashtags ?? []).join(" ");
  return [caption, hashtags].filter((part) => part !== "").join("\n\n");
}

/** A path relative to the workspace, as the file manager wants it (absolute when it is known). */
function absolute(workspace: string | undefined, relative: string): string {
  return workspace ? `${workspace.replace(/[\\/]+$/, "")}/${relative}` : relative;
}
