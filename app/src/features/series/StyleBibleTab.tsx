import { type FormEvent, useId } from "react";
import { useTranslation } from "react-i18next";
import { commands, type Series, type SeriesPatch } from "@/bindings";
import { Input } from "@/components/ui/input";
import { NativeSelect } from "@/components/ui/native-select";
import { Textarea } from "@/components/ui/textarea";
import { queryKeys, useCommandQuery } from "@/lib/ipc";
import { formatUsd, microsToUsd, usdToMicros } from "@/lib/money";
import { ErrorNotice } from "./ErrorNotice";
import { useSeriesMutation } from "./hooks";
import { ImageGrid } from "./ImageGrid";
import { SERIES_LANGUAGES } from "./languages";
import { CharCount, Field, SaveButton, Section, useDraft } from "./parts";

/** The limits of the engine (data-model.md `Series`): shown as counters, enforced by the core. */
const STYLE_PROMPT_MAX = 2000;
const BIBLE_MAX = 6000;
const STYLE_IMAGES_MAX = 6;

/**
 * « Style & bible »: name and language, the visual style (text and mood images), the bible that
 * every script generation receives, and the default spending cap of the episodes (FR-006, FR-008a).
 */
export function StyleBibleTab({ series }: { series: Series }) {
  return (
    <div className="flex flex-col gap-6">
      <GeneralSection series={series} />
      <StyleSection series={series} />
      <BibleSection series={series} />
      <BudgetSection series={series} />
    </div>
  );
}

/** Saves a patch of the series (`series_update`). */
function useSeriesUpdate(seriesId: string) {
  return useSeriesMutation((patch: SeriesPatch) => commands.seriesUpdate(seriesId, patch));
}

// ------------------------------------------------------------------------------------ general

function GeneralSection({ series }: { series: Series }) {
  const { t } = useTranslation();
  const nameId = useId();
  const languageId = useId();
  const update = useSeriesUpdate(series.id);
  const [name, setName, nameDirty] = useDraft(series.name);
  const [language, setLanguage, languageDirty] = useDraft(series.language ?? "fr-FR");
  // A language the list does not know (a hand-edited series) is still shown.
  const languages = SERIES_LANGUAGES.includes(language as (typeof SERIES_LANGUAGES)[number])
    ? SERIES_LANGUAGES
    : [...SERIES_LANGUAGES, language];

  function submit(event: FormEvent) {
    event.preventDefault();
    update.mutate({
      ...(nameDirty ? { name } : {}),
      ...(languageDirty ? { language } : {}),
    });
  }

  return (
    <Section title={t("series.general.title")}>
      <form onSubmit={submit} className="flex flex-col gap-3">
        <div className="flex flex-wrap gap-4">
          <Field label={t("series.create.name")} htmlFor={nameId} className="min-w-64 flex-1">
            <Input
              id={nameId}
              value={name}
              onChange={(event) => setName(event.target.value)}
              autoComplete="off"
            />
          </Field>
          <Field label={t("series.create.language")} htmlFor={languageId}>
            <NativeSelect
              id={languageId}
              value={language}
              onChange={(event) => setLanguage(event.target.value)}
            >
              {languages.map((tag) => (
                <option key={tag} value={tag}>
                  {t(`series.languages.${tag}`, { defaultValue: tag })}
                </option>
              ))}
            </NativeSelect>
          </Field>
        </div>
        <ErrorNotice error={update.error} />
        <div className="flex">
          <SaveButton
            label={t("series.fields.saveInfo")}
            pending={update.isPending}
            disabled={!(nameDirty || languageDirty)}
          />
        </div>
      </form>
    </Section>
  );
}

// -------------------------------------------------------------------------------------- style

function StyleSection({ series }: { series: Series }) {
  const { t } = useTranslation();
  const promptId = useId();
  const update = useSeriesUpdate(series.id);
  const [prompt, setPrompt, dirty] = useDraft(series.style?.prompt ?? "");
  const images = series.style?.images ?? [];
  const importImage = useSeriesMutation((path: string) =>
    commands.seriesImportStyleImage(series.id, path),
  );
  const removeImage = useSeriesMutation((image: string) =>
    commands.seriesRemoveStyleImage(series.id, image),
  );

  function submit(event: FormEvent) {
    event.preventDefault();
    update.mutate({ stylePrompt: prompt });
  }

  return (
    <Section title={t("series.style.title")} description={t("series.style.description")}>
      <form onSubmit={submit} className="flex flex-col gap-3">
        <Field
          label={t("series.style.promptLabel")}
          htmlFor={promptId}
          hint={t("series.style.promptHint")}
        >
          <Textarea
            id={promptId}
            value={prompt}
            onChange={(event) => setPrompt(event.target.value)}
            rows={3}
          />
          <CharCount value={prompt} max={STYLE_PROMPT_MAX} />
        </Field>
        <ErrorNotice error={update.error} />
        <div className="flex">
          <SaveButton label={t("series.style.save")} pending={update.isPending} disabled={!dirty} />
        </div>
      </form>
      <div className="flex flex-col gap-2">
        <h4 className="text-sm font-medium">{t("series.style.imagesTitle")}</h4>
        <ImageGrid
          seriesId={series.id}
          images={images}
          max={STYLE_IMAGES_MAX}
          kind="style"
          importLabel={t("series.style.importImages")}
          hint={t("series.style.imagesHint")}
          onImport={(path) => importImage.mutateAsync(path)}
          onRemove={(image) => removeImage.mutate(image)}
          busy={removeImage.isPending}
          error={importImage.error ?? removeImage.error}
        />
      </div>
    </Section>
  );
}

// -------------------------------------------------------------------------------------- bible

function BibleSection({ series }: { series: Series }) {
  const { t } = useTranslation();
  const bibleId = useId();
  const update = useSeriesUpdate(series.id);
  const [bible, setBible, dirty] = useDraft(series.bible ?? "");

  function submit(event: FormEvent) {
    event.preventDefault();
    update.mutate({ bible });
  }

  return (
    <Section title={t("series.bible.title")}>
      <form onSubmit={submit} className="flex flex-col gap-3">
        <Field label={t("series.bible.label")} htmlFor={bibleId} hint={t("series.bible.hint")}>
          <Textarea
            id={bibleId}
            value={bible}
            onChange={(event) => setBible(event.target.value)}
            rows={8}
          />
          <CharCount value={bible} max={BIBLE_MAX} />
        </Field>
        <ErrorNotice error={update.error} />
        <div className="flex">
          <SaveButton label={t("series.bible.save")} pending={update.isPending} disabled={!dirty} />
        </div>
      </form>
    </Section>
  );
}

// -------------------------------------------------------------------------------------- budget

/** The default cap of the episodes of the series, in dollars; empty = the cap of the settings. */
function BudgetSection({ series }: { series: Series }) {
  const { t } = useTranslation();
  const capId = useId();
  const update = useSeriesUpdate(series.id);
  const settings = useCommandQuery(queryKeys.settings(), () => commands.settingsGet());
  const saved = series.defaultBudgetCap == null ? "" : String(microsToUsd(series.defaultBudgetCap));
  const [text, setText, dirty] = useDraft(saved);
  const usd = Number(text);
  const invalid = text.trim() !== "" && !(Number.isFinite(usd) && usd >= 0);
  const globalCap = settings.data?.defaultBudgetCap;

  function submit(event: FormEvent) {
    event.preventDefault();
    if (invalid) return;
    update.mutate({ defaultBudgetCap: text.trim() === "" ? null : usdToMicros(usd) });
  }

  return (
    <Section title={t("series.budget.title")}>
      <form onSubmit={submit} noValidate className="flex flex-col gap-3">
        <Field
          label={t("series.budget.label")}
          htmlFor={capId}
          hint={
            globalCap === undefined
              ? t("series.budget.hintNoDefault")
              : t("series.budget.hint", { default: formatUsd(globalCap) })
          }
        >
          <div className="flex items-center gap-1.5">
            <span aria-hidden="true" className="text-sm text-muted-foreground">
              $
            </span>
            <Input
              id={capId}
              type="number"
              inputMode="decimal"
              min={0}
              step="0.5"
              value={text}
              onChange={(event) => setText(event.target.value)}
              aria-invalid={invalid}
              className="w-32 font-mono"
            />
          </div>
        </Field>
        {invalid ? (
          <p role="alert" className="text-sm text-destructive">
            {t("series.budget.invalid")}
          </p>
        ) : null}
        <ErrorNotice error={update.error} />
        <div className="flex">
          <SaveButton
            label={t("series.budget.save")}
            pending={update.isPending}
            disabled={!dirty || invalid}
          />
        </div>
      </form>
    </Section>
  );
}
