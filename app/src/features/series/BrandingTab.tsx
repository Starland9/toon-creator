import { cn } from "cn";
import { ImagePlus, Loader2, Trash2, Upload } from "lucide-react";
import { type FormEvent, useId, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  type BrandingPatch,
  commands,
  type EndCard,
  type Intro,
  type IntroPatch,
  type IntroPosition,
  type Logo,
  type LogoPatch,
  type LogoPosition,
  type Series,
} from "@/bindings";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { NativeSelect } from "@/components/ui/native-select";
import {
  AudioClipPicker,
  type ClipDraft,
  clipDraftOf,
  clipOfDraft,
  fileName,
  isClipFieldViolation,
  sameClip,
  useAudioDuration,
} from "./AudioClipPicker";
import { ErrorNotice } from "./ErrorNotice";
import { pickFiles, useFileDrop } from "./files";
import { useSeriesAssetUrl, useSeriesMutation } from "./hooks";
import { Field, SaveButton, Section } from "./parts";
import { formatSeconds, violationsOf } from "./violations";

const LOGO_POSITIONS: readonly LogoPosition[] = [
  "TopLeft",
  "TopRight",
  "BottomLeft",
  "BottomRight",
];
const INTRO_POSITIONS: readonly IntroPosition[] = ["AfterFirstShot", "Start"];
/** The defaults of the engine (data-model.md `Branding`): what a slot has once its image is in. */
const DEFAULT_LOGO = { position: "TopLeft", opacity: 0.85, widthPct: 18 } as const;
const DEFAULT_INTRO_POSITION: IntroPosition = "AfterFirstShot";

/**
 * « Habillage » (FR-008c): the watermark logo, the opening jingle (an image and an excerpt of an
 * audio file), the end card, and the audio files they draw from. Every part is optional, applied
 * to the editing of each episode, and can be turned off per episode.
 */
export function BrandingTab({ series }: { series: Series }) {
  const { t } = useTranslation();
  const branding = series.branding ?? null;
  const files = branding?.audioFiles ?? [];
  return (
    <div className="flex flex-col gap-6">
      <p className="text-sm text-muted-foreground">{t("series.branding.overview")}</p>
      <LogoSection series={series} logo={branding?.logo ?? null} />
      <SegmentSection
        kind="intro"
        series={series}
        segment={branding?.intro ?? null}
        files={files}
      />
      <SegmentSection
        kind="endCard"
        series={series}
        segment={branding?.endCard ?? null}
        files={files}
      />
      <AudioFilesSection series={series} files={files} />
    </div>
  );
}

// ------------------------------------------------------------------------------- image of a slot

type ImageSlot = "logo" | "intro" | "endCard";

/** The image of a slot: shown, imported (dialog or drop), replaced or removed. */
function SlotImage({
  seriesId,
  slot,
  image,
  alt,
}: {
  seriesId: string;
  slot: ImageSlot;
  image: string | undefined;
  alt: string;
}) {
  const { t } = useTranslation();
  const url = useSeriesAssetUrl(seriesId, image);
  const importImage = useSeriesMutation((path: string) =>
    commands.brandingImport(seriesId, slot, path),
  );
  const clear = useSeriesMutation(() => commands.brandingUpdate(seriesId, { clear: [slot] }));
  const busy = importImage.isPending || clear.isPending;

  function importFirst(paths: string[]) {
    const [path] = paths;
    if (path) importImage.mutate(path);
  }

  async function pick() {
    importFirst(await pickFiles("image", false));
  }

  const { ref, over } = useFileDrop(importFirst, !busy);

  return (
    <div className="flex flex-col gap-2">
      <div
        ref={ref}
        data-over={over}
        className={cn(
          "flex flex-wrap items-center gap-4 rounded-xl border border-dashed border-border p-3 transition-colors",
          over && "border-primary bg-primary/5",
        )}
      >
        {image ? (
          <img src={url} alt={alt} className="h-24 max-w-40 rounded-md bg-muted object-contain" />
        ) : (
          <div className="flex size-24 items-center justify-center rounded-md bg-muted text-muted-foreground">
            <ImagePlus className="size-8" aria-hidden="true" />
          </div>
        )}
        <div className="flex flex-col gap-2">
          <div className="flex flex-wrap gap-2">
            <Button
              type="button"
              size="sm"
              variant="outline"
              disabled={busy}
              onClick={() => void pick()}
            >
              {importImage.isPending ? (
                <Loader2 className="animate-spin" aria-hidden="true" />
              ) : (
                <ImagePlus aria-hidden="true" />
              )}
              {image ? t("series.branding.replaceImage") : t("series.branding.importImage")}
            </Button>
            {image ? (
              <Button
                type="button"
                size="sm"
                variant="ghost"
                disabled={busy}
                onClick={() => clear.mutate()}
              >
                <Trash2 aria-hidden="true" />
                {t("series.branding.removeImage")}
              </Button>
            ) : null}
          </div>
          <p className="text-xs text-muted-foreground">{t("series.branding.dropHint")}</p>
        </div>
      </div>
      <ErrorNotice error={importImage.error ?? clear.error} />
    </div>
  );
}

// ------------------------------------------------------------------------------------------ logo

function LogoSection({ series, logo }: { series: Series; logo: Logo | null }) {
  const { t } = useTranslation();
  return (
    <Section
      title={t("series.branding.logo.title")}
      description={t("series.branding.logo.description")}
    >
      <SlotImage
        seriesId={series.id}
        slot="logo"
        image={logo?.image}
        alt={t("series.branding.logo.imageAlt")}
      />
      {logo ? (
        <LogoForm key={JSON.stringify(logo)} seriesId={series.id} logo={logo} />
      ) : (
        <p className="text-sm text-muted-foreground">{t("series.branding.imageFirst")}</p>
      )}
    </Section>
  );
}

/** Corner, opacity and width of the logo. Only what was changed is sent. */
function LogoForm({ seriesId, logo }: { seriesId: string; logo: Logo }) {
  const { t, i18n } = useTranslation();
  const ids = { position: useId(), opacity: useId(), width: useId() };
  const saved = {
    position: logo.position ?? DEFAULT_LOGO.position,
    opacity: logo.opacity ?? DEFAULT_LOGO.opacity,
    widthPct: logo.widthPct ?? DEFAULT_LOGO.widthPct,
  };
  const [position, setPosition] = useState<LogoPosition>(saved.position);
  const [opacity, setOpacity] = useState(saved.opacity);
  const [widthText, setWidthText] = useState(String(saved.widthPct));
  const width = Number(widthText);
  const widthInvalid = widthText.trim() === "" || !(width > 0 && width <= 100);
  const dirty =
    position !== saved.position || opacity !== saved.opacity || width !== saved.widthPct;
  const update = useSeriesMutation((patch: BrandingPatch) =>
    commands.brandingUpdate(seriesId, patch),
  );
  const percent = new Intl.NumberFormat(i18n.language, {
    style: "percent",
    maximumFractionDigits: 0,
  });

  function submit(event: FormEvent) {
    event.preventDefault();
    if (widthInvalid) return;
    const patch: LogoPatch = {};
    if (position !== saved.position) patch.position = position;
    if (opacity !== saved.opacity) patch.opacity = opacity;
    if (width !== saved.widthPct) patch.widthPct = width;
    update.mutate({ logo: patch });
  }

  return (
    <form onSubmit={submit} noValidate className="flex flex-col gap-3">
      <div className="flex flex-wrap items-start gap-4">
        <Field label={t("series.branding.logo.position")} htmlFor={ids.position}>
          <NativeSelect
            id={ids.position}
            value={position}
            onChange={(event) => setPosition(event.target.value as LogoPosition)}
          >
            {LOGO_POSITIONS.map((corner) => (
              <option key={corner} value={corner}>
                {t(`series.branding.logo.positions.${corner}`)}
              </option>
            ))}
          </NativeSelect>
        </Field>
        <Field label={t("series.branding.logo.opacity")} htmlFor={ids.opacity}>
          <div className="flex items-center gap-2">
            <input
              id={ids.opacity}
              type="range"
              min={0}
              max={1}
              step={0.05}
              value={opacity}
              onChange={(event) => setOpacity(Number(event.target.value))}
              className="w-40 accent-primary"
            />
            <output
              htmlFor={ids.opacity}
              className="w-10 text-xs tabular-nums text-muted-foreground"
            >
              {percent.format(opacity)}
            </output>
          </div>
        </Field>
        <Field label={t("series.branding.logo.width")} htmlFor={ids.width}>
          <Input
            id={ids.width}
            type="number"
            inputMode="decimal"
            min={1}
            max={100}
            step={1}
            value={widthText}
            onChange={(event) => setWidthText(event.target.value)}
            aria-invalid={widthInvalid}
            className="w-28 font-mono"
          />
        </Field>
      </div>
      {widthInvalid ? (
        <p role="alert" className="text-sm text-destructive">
          {t("series.branding.logo.widthInvalid")}
        </p>
      ) : null}
      <ErrorNotice error={update.error} />
      <div className="flex">
        <SaveButton
          label={t("series.branding.logo.save")}
          pending={update.isPending}
          disabled={!dirty || widthInvalid}
        />
      </div>
    </form>
  );
}

// -------------------------------------------------------------------------- intro and end card

function SegmentSection({
  kind,
  series,
  segment,
  files,
}: {
  kind: "intro" | "endCard";
  series: Series;
  segment: Intro | EndCard | null;
  files: string[];
}) {
  const { t } = useTranslation();
  return (
    <Section
      title={t(`series.branding.${kind}.title`)}
      description={t(`series.branding.${kind}.description`)}
    >
      <SlotImage
        seriesId={series.id}
        slot={kind}
        image={segment?.media}
        alt={t(`series.branding.${kind}.imageAlt`)}
      />
      {segment ? (
        <SegmentForm
          // What the engine saved starts the form again.
          key={JSON.stringify([segment.audio, "position" in segment ? segment.position : null])}
          kind={kind}
          seriesId={series.id}
          segment={segment}
          files={files}
        />
      ) : (
        <p className="text-sm text-muted-foreground">{t("series.branding.imageFirst")}</p>
      )}
    </Section>
  );
}

/** The sound of an intro or an end card (an excerpt of an audio file) and, for the intro, where it goes. */
function SegmentForm({
  kind,
  seriesId,
  segment,
  files,
}: {
  kind: "intro" | "endCard";
  seriesId: string;
  segment: Intro | EndCard;
  files: string[];
}) {
  const { t } = useTranslation();
  const positionId = useId();
  const savedClip = clipDraftOf(segment.audio);
  const savedPosition: IntroPosition | null =
    "position" in segment ? (segment.position ?? DEFAULT_INTRO_POSITION) : null;
  const [clip, setClip] = useState<ClipDraft | null>(savedClip);
  const [position, setPosition] = useState<IntroPosition>(savedPosition ?? DEFAULT_INTRO_POSITION);
  const [invalidNumber, setInvalidNumber] = useState(false);
  const update = useSeriesMutation((patch: BrandingPatch) =>
    commands.brandingUpdate(seriesId, patch),
  );

  const clipChanged = !sameClip(clip, savedClip);
  const positionChanged = savedPosition !== null && position !== savedPosition;
  const prefix = `branding.${kind}.`;

  function submit(event: FormEvent) {
    event.preventDefault();
    const parsed = clip ? clipOfDraft(clip) : null;
    if (clip && !parsed) {
      setInvalidNumber(true);
      return;
    }
    setInvalidNumber(false);
    const patch: IntroPatch = {};
    if (clipChanged) patch.audio = parsed;
    if (positionChanged) patch.position = position;
    update.mutate(kind === "intro" ? { intro: patch } : { endCard: patch });
  }

  const clipViolations = violationsOf(update.error).filter(
    (violation) => violation.path.startsWith(prefix) && isClipFieldViolation(violation),
  );

  return (
    <form onSubmit={submit} noValidate className="flex flex-col gap-4">
      <AudioClipPicker
        seriesId={seriesId}
        files={files}
        value={clip}
        onChange={setClip}
        violations={clipViolations}
        invalidNumber={invalidNumber}
      />
      {savedPosition !== null ? (
        <Field label={t("series.branding.intro.position")} htmlFor={positionId}>
          <NativeSelect
            id={positionId}
            value={position}
            onChange={(event) => setPosition(event.target.value as IntroPosition)}
          >
            {INTRO_POSITIONS.map((place) => (
              <option key={place} value={place}>
                {t(`series.branding.intro.positions.${place}`)}
              </option>
            ))}
          </NativeSelect>
        </Field>
      ) : null}
      <ErrorNotice
        error={update.error}
        hide={(violation) => violation.path.startsWith(prefix) && isClipFieldViolation(violation)}
      />
      <div className="flex">
        <SaveButton
          label={t(`series.branding.${kind}.save`)}
          pending={update.isPending}
          disabled={!(clipChanged || positionChanged)}
        />
      </div>
    </form>
  );
}

// -------------------------------------------------------------------------------- audio files

function AudioFilesSection({ series, files }: { series: Series; files: string[] }) {
  const { t } = useTranslation();
  const [importing, setImporting] = useState(false);
  const importAudio = useSeriesMutation((path: string) =>
    commands.brandingImport(series.id, "audio", path),
  );
  const remove = useSeriesMutation((file: string) =>
    commands.brandingUpdate(series.id, { removeAudioFiles: [file] }),
  );

  async function importAll(paths: string[]) {
    setImporting(true);
    try {
      for (const path of paths) await importAudio.mutateAsync(path);
    } catch {
      // Shown below (`importAudio.error`); the files before it stay imported.
    } finally {
      setImporting(false);
    }
  }

  async function pick() {
    const paths = await pickFiles("audio", true);
    if (paths.length > 0) await importAll(paths);
  }

  const { ref, over } = useFileDrop((paths) => void importAll(paths), !importing);

  return (
    <Section
      title={t("series.branding.audio.title")}
      description={t("series.branding.audio.description")}
    >
      <div
        ref={ref}
        data-over={over}
        className={cn(
          "flex flex-col gap-3 rounded-xl border border-dashed border-border p-3 transition-colors",
          over && "border-primary bg-primary/5",
        )}
      >
        <div className="flex">
          <Button
            type="button"
            size="sm"
            variant="outline"
            disabled={importing}
            onClick={() => void pick()}
          >
            {importing ? (
              <Loader2 className="animate-spin" aria-hidden="true" />
            ) : (
              <Upload aria-hidden="true" />
            )}
            {t("series.branding.audio.import")}
          </Button>
        </div>
        {files.length === 0 ? (
          <p className="text-sm text-muted-foreground">{t("series.branding.audio.empty")}</p>
        ) : (
          <ul className="flex flex-col gap-1.5">
            {files.map((file) => (
              <AudioFileRow
                key={file}
                seriesId={series.id}
                file={file}
                disabled={remove.isPending}
                onRemove={() => remove.mutate(file)}
              />
            ))}
          </ul>
        )}
      </div>
      <ErrorNotice error={importAudio.error ?? remove.error} />
    </Section>
  );
}

function AudioFileRow({
  seriesId,
  file,
  disabled,
  onRemove,
}: {
  seriesId: string;
  file: string;
  disabled: boolean;
  onRemove: () => void;
}) {
  const { t, i18n } = useTranslation();
  const duration = useAudioDuration(seriesId, file);
  const name = fileName(file);
  return (
    <li className="flex items-center gap-3 rounded-lg bg-muted/40 px-3 py-1.5">
      <span className="font-mono text-sm">{name}</span>
      {duration.data !== undefined ? (
        <span className="text-xs tabular-nums text-muted-foreground">
          {t("series.branding.audio.duration", {
            duration: formatSeconds(duration.data, i18n.language),
          })}
        </span>
      ) : null}
      <Button
        type="button"
        size="icon-xs"
        variant="ghost"
        className="ml-auto"
        disabled={disabled}
        aria-label={t("series.branding.audio.remove", { name })}
        onClick={onRemove}
      >
        <Trash2 aria-hidden="true" />
      </Button>
    </li>
  );
}
