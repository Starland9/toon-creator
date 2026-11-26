import { ArrowLeft, Image as ImageIcon, Plus, Trash2 } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { commands, type Series, type SetLocation, type SetPatch } from "@/bindings";
import { Button } from "@/components/ui/button";
import { useSeriesMutation } from "./hooks";
import { ImageGrid } from "./ImageGrid";
import { CardImage, DeleteItemDialog, NameDescriptionForm, NewItemDialog, Section } from "./parts";

/** The limits of the engine (data-model.md `SetLocation`). */
const SET_IMAGES_MAX = 6;
const SET_DESCRIPTION_MAX = 1000;

/**
 * « Décors » (FR-008b): the recurring sets of the series, to choose from in the shots of every
 * episode. Same gestures as the characters, without a voice.
 */
export function SetsTab({ series }: { series: Series }) {
  const { t } = useTranslation();
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [creating, setCreating] = useState(false);
  const sets = series.sets ?? [];
  const selected = sets.find((set) => set.id === selectedId);

  const create = useSeriesMutation((input: { name: string; description: string }) =>
    commands.setCreate(series.id, input.name, input.description),
  );

  if (selected) {
    return <SetEditor series={series} set={selected} onBack={() => setSelectedId(null)} />;
  }

  return (
    <div className="flex flex-col gap-4">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h2 className="text-lg font-semibold tracking-tight">{t("series.sets.title")}</h2>
        <Button
          onClick={() => {
            create.reset();
            setCreating(true);
          }}
        >
          <Plus aria-hidden="true" />
          {t("series.sets.add")}
        </Button>
      </div>

      {sets.length === 0 ? (
        <p className="rounded-xl border border-dashed p-8 text-muted-foreground">
          {t("series.sets.empty")}
        </p>
      ) : (
        <ul className="grid grid-cols-2 gap-4 sm:grid-cols-3 lg:grid-cols-4">
          {sets.map((set) => (
            <li key={set.id}>
              <button
                type="button"
                onClick={() => setSelectedId(set.id)}
                className="flex w-full flex-col overflow-hidden rounded-xl bg-card text-left ring-1 ring-foreground/10 transition-colors hover:bg-accent/40 focus-visible:outline-2 focus-visible:outline-ring"
              >
                <CardImage
                  seriesId={series.id}
                  image={set.referenceImages?.[0]}
                  alt={t("series.sets.imageAlt", { name: set.name })}
                  icon={ImageIcon}
                />
                <span className="p-3 font-medium">{set.name}</span>
              </button>
            </li>
          ))}
        </ul>
      )}

      <NewItemDialog
        open={creating}
        onOpenChange={setCreating}
        title={t("series.sets.createTitle")}
        description={t("series.sets.createDescription")}
        submitLabel={t("series.sets.create")}
        descriptionHint={t("series.sets.descriptionHint")}
        pending={create.isPending}
        error={create.error}
        onCreate={(name, description) =>
          create.mutate(
            { name, description },
            {
              onSuccess: (updated) => {
                setCreating(false);
                setSelectedId(updated.sets?.at(-1)?.id ?? null);
              },
            },
          )
        }
      />
    </div>
  );
}

function SetEditor({
  series,
  set,
  onBack,
}: {
  series: Series;
  set: SetLocation;
  onBack: () => void;
}) {
  const { t } = useTranslation();
  const [deleting, setDeleting] = useState(false);

  const info = useSeriesMutation((patch: SetPatch) => commands.setUpdate(series.id, set.id, patch));
  const importImage = useSeriesMutation((path: string) =>
    commands.setImportImage(series.id, set.id, path),
  );
  const removeImage = useSeriesMutation((image: string) =>
    commands.setRemoveImage(series.id, set.id, image),
  );
  const remove = useSeriesMutation(() => commands.setDelete(series.id, set.id));

  return (
    <div className="flex flex-col gap-6">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-col gap-1">
          <Button variant="ghost" size="sm" className="-ml-2 w-fit" onClick={onBack}>
            <ArrowLeft aria-hidden="true" />
            {t("series.sets.back")}
          </Button>
          <h2 className="text-xl font-semibold tracking-tight">{set.name}</h2>
        </div>
        <Button
          variant="destructive"
          onClick={() => {
            remove.reset();
            setDeleting(true);
          }}
        >
          <Trash2 aria-hidden="true" />
          {t("series.sets.delete")}
        </Button>
      </div>

      <Section title={t("series.sets.infoTitle")}>
        <NameDescriptionForm
          name={set.name}
          description={set.description ?? ""}
          descriptionMax={SET_DESCRIPTION_MAX}
          descriptionHint={t("series.sets.descriptionHint")}
          onSave={(patch) => info.mutate(patch)}
          pending={info.isPending}
          error={info.error}
        />
      </Section>

      <Section title={t("series.sets.imagesTitle")} description={t("series.sets.imagesHint")}>
        <ImageGrid
          seriesId={series.id}
          images={set.referenceImages ?? []}
          max={SET_IMAGES_MAX}
          kind="reference"
          importLabel={t("series.images.import")}
          onImport={(path) => importImage.mutateAsync(path)}
          onRemove={(image) => removeImage.mutate(image)}
          busy={removeImage.isPending}
          error={importImage.error ?? removeImage.error}
        />
      </Section>

      <DeleteItemDialog
        open={deleting}
        onOpenChange={setDeleting}
        title={t("series.sets.deleteTitle", { name: set.name })}
        description={t("series.sets.deleteBody")}
        pending={remove.isPending}
        error={remove.error}
        onConfirm={() =>
          remove.mutate(undefined, {
            onSuccess: () => {
              setDeleting(false);
              onBack();
            },
          })
        }
      />
    </div>
  );
}
