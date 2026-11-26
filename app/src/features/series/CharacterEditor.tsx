import { ArrowLeft, Trash2 } from "lucide-react";
import { type FormEvent, useId, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  type Character,
  type CharacterPatch,
  commands,
  type Series,
  type VoiceAssignment,
  type VoiceInfo,
} from "@/bindings";
import { NonCommercialBadge } from "@/components/NonCommercialBadge";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { queryKeys, useCommandQuery } from "@/lib/ipc";
import { ErrorNotice } from "./ErrorNotice";
import { useSeriesMutation } from "./hooks";
import { ImageGrid } from "./ImageGrid";
import { DeleteItemDialog, NameDescriptionForm, SaveButton, Section } from "./parts";
import { VoiceCloneDialog } from "./VoiceCloneDialog";
import { VoiceCreationSlot } from "./VoiceCreationSlot";
import { VoiceDesignDialog } from "./VoiceDesignDialog";
import { VoicePicker } from "./VoicePicker";
import { voiceNonCommercialLicense } from "./voiceLicense";
import { type FullVoiceSettings, fullVoiceSettings, VOICE_SETTING_BOUNDS } from "./voiceSettings";

/** The limits of the engine (data-model.md `Character`): counters and the import button follow them. */
const CHARACTER_IMAGES_MAX = 8;
const CHARACTER_DESCRIPTION_MAX = 1000;

interface CharacterEditorProps {
  series: Series;
  character: Character;
  onBack: () => void;
}

/**
 * One character: name and description, reference images (import by dialog or drag and drop), the
 * voice (chosen from the library, with its settings) and deletion (FR-007, FR-008).
 */
export function CharacterEditor({ series, character, onBack }: CharacterEditorProps) {
  const { t } = useTranslation();
  const [deleting, setDeleting] = useState(false);

  const info = useSeriesMutation((patch: CharacterPatch) =>
    commands.characterUpdate(series.id, character.id, patch),
  );
  const importImage = useSeriesMutation((path: string) =>
    commands.characterImportImage(series.id, character.id, path),
  );
  const removeImage = useSeriesMutation((image: string) =>
    commands.characterRemoveImage(series.id, character.id, image),
  );
  const remove = useSeriesMutation(() => commands.characterDelete(series.id, character.id));

  return (
    <div className="flex flex-col gap-6">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-col gap-1">
          <Button variant="ghost" size="sm" className="-ml-2 w-fit" onClick={onBack}>
            <ArrowLeft aria-hidden="true" />
            {t("series.characters.back")}
          </Button>
          <h2 className="text-xl font-semibold tracking-tight">{character.name}</h2>
        </div>
        <Button
          variant="destructive"
          onClick={() => {
            remove.reset();
            setDeleting(true);
          }}
        >
          <Trash2 aria-hidden="true" />
          {t("series.characters.delete")}
        </Button>
      </div>

      <Section title={t("series.characters.infoTitle")}>
        <NameDescriptionForm
          name={character.name}
          description={character.description ?? ""}
          descriptionMax={CHARACTER_DESCRIPTION_MAX}
          descriptionHint={t("series.characters.descriptionHint")}
          onSave={(patch) => info.mutate(patch)}
          pending={info.isPending}
          error={info.error}
        />
      </Section>

      <Section
        title={t("series.characters.imagesTitle")}
        description={t("series.characters.imagesHint")}
      >
        <ImageGrid
          seriesId={series.id}
          images={character.referenceImages ?? []}
          max={CHARACTER_IMAGES_MAX}
          kind="reference"
          importLabel={t("series.images.import")}
          onImport={(path) => importImage.mutateAsync(path)}
          onRemove={(image) => removeImage.mutate(image)}
          busy={removeImage.isPending}
          error={importImage.error ?? removeImage.error}
        />
      </Section>

      <VoiceSection series={series} character={character} />

      <DeleteItemDialog
        open={deleting}
        onOpenChange={setDeleting}
        title={t("series.characters.deleteTitle", { name: character.name })}
        description={t("series.characters.deleteBody")}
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

// ------------------------------------------------------------------------------------- voice

function VoiceSection({ series, character }: { series: Series; character: Character }) {
  const { t } = useTranslation();
  const [picking, setPicking] = useState(false);
  const [designing, setDesigning] = useState(false);
  const [cloning, setCloning] = useState(false);
  const voice = character.voice ?? null;
  const update = useSeriesMutation((patch: CharacterPatch) =>
    commands.characterUpdate(series.id, character.id, patch),
  );
  // The licence of the model that says the voice (FR-041): only asked when there is a voice.
  const models = useCommandQuery(queryKeys.catalog("Voice"), () => commands.catalogList("Voice"), {
    enabled: voice !== null,
  });
  const license = voice
    ? voiceNonCommercialLicense(models.data ?? [], voice.provider, voice)
    : null;

  function assign(chosen: VoiceInfo, provider: string) {
    const assignment: VoiceAssignment = {
      provider,
      voiceId: chosen.voiceId,
      voiceName: chosen.name ?? chosen.voiceId,
      origin: { kind: "Library" },
      // What was tuned for this character stays when its voice changes.
      settings: fullVoiceSettings(voice?.settings),
    };
    update.mutate({ voice: assignment }, { onSuccess: () => setPicking(false) });
  }

  return (
    <Section title={t("series.voice.title")} description={t("series.voice.description")}>
      <div className="flex flex-wrap items-center gap-3">
        {voice ? (
          <div className="flex items-center gap-2">
            <span className="font-medium">{voice.voiceName}</span>
            <Badge variant="outline">{t(`series.voice.origin.${voice.origin.kind}`)}</Badge>
            {license ? <NonCommercialBadge license={license} /> : null}
          </div>
        ) : (
          <p className="text-sm text-muted-foreground">{t("series.voice.noneYet")}</p>
        )}
        <div className="ml-auto flex flex-wrap items-center gap-2">
          <Button
            type="button"
            size="sm"
            variant={voice ? "outline" : "default"}
            onClick={() => {
              update.reset();
              setPicking(true);
            }}
          >
            {voice ? t("series.voice.change") : t("series.voice.choose")}
          </Button>
          <VoiceCreationSlot onDesign={() => setDesigning(true)} onClone={() => setCloning(true)} />
          {voice ? (
            <Button
              type="button"
              size="sm"
              variant="ghost"
              disabled={update.isPending}
              onClick={() => update.mutate({ voice: null })}
            >
              {t("series.voice.remove")}
            </Button>
          ) : null}
        </div>
      </div>

      {voice ? (
        <VoiceSettingsForm
          // A new voice, or settings saved elsewhere, start the sliders again.
          key={`${voice.voiceId}:${JSON.stringify(fullVoiceSettings(voice.settings))}`}
          voice={voice}
          pending={update.isPending}
          onSave={(settings) => update.mutate({ voice: { ...voice, settings } })}
        />
      ) : null}
      {picking ? null : <ErrorNotice error={update.error} />}

      <VoicePicker
        open={picking}
        onOpenChange={setPicking}
        language={series.language ?? "fr-FR"}
        settings={fullVoiceSettings(voice?.settings)}
        onAssign={assign}
        assigning={update.isPending}
        assignError={update.error}
      />
      <VoiceDesignDialog
        open={designing}
        onOpenChange={setDesigning}
        series={series}
        character={character}
      />
      <VoiceCloneDialog
        open={cloning}
        onOpenChange={setCloning}
        series={series}
        character={character}
      />
    </Section>
  );
}

const SETTING_NAMES = ["stability", "similarity", "style", "speed"] as const;

/** The sliders of the voice: each within the bounds the core accepts. Saved with one button. */
function VoiceSettingsForm({
  voice,
  pending,
  onSave,
}: {
  voice: VoiceAssignment;
  pending: boolean;
  onSave: (settings: FullVoiceSettings) => void;
}) {
  const { t, i18n } = useTranslation();
  const idPrefix = useId();
  const saved = fullVoiceSettings(voice.settings);
  const [draft, setDraft] = useState<FullVoiceSettings>(saved);
  const dirty = SETTING_NAMES.some((name) => draft[name] !== saved[name]);
  const number = new Intl.NumberFormat(i18n.language, { maximumFractionDigits: 2 });

  function submit(event: FormEvent) {
    event.preventDefault();
    onSave(draft);
  }

  return (
    <form onSubmit={submit} className="flex flex-col gap-3 border-t pt-4">
      <h4 className="text-sm font-medium">{t("series.voice.settings.title")}</h4>
      <div className="grid gap-3 sm:grid-cols-2">
        {SETTING_NAMES.map((name) => {
          const bounds = VOICE_SETTING_BOUNDS[name];
          const id = `${idPrefix}-${name}`;
          return (
            <div key={name} className="flex flex-col gap-1">
              <div className="flex items-baseline justify-between gap-2">
                <label htmlFor={id} className="text-sm">
                  {t(`series.voice.settings.${name}`)}
                </label>
                <output htmlFor={id} className="text-xs tabular-nums text-muted-foreground">
                  {number.format(draft[name])}
                </output>
              </div>
              <input
                id={id}
                type="range"
                min={bounds.min}
                max={bounds.max}
                step={bounds.step}
                value={draft[name]}
                onChange={(event) => setDraft({ ...draft, [name]: Number(event.target.value) })}
                className="w-full accent-primary"
              />
              <p className="text-xs text-muted-foreground">
                {t(`series.voice.settings.${name}Hint`)}
              </p>
            </div>
          );
        })}
      </div>
      <div className="flex">
        <SaveButton label={t("series.voice.settings.save")} pending={pending} disabled={!dirty} />
      </div>
    </form>
  );
}
