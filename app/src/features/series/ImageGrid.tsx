import { cn } from "cn";
import { ImagePlus, Loader2, X } from "lucide-react";
import { type ReactNode, useState } from "react";
import { useTranslation } from "react-i18next";
import type { AppError } from "@/bindings";
import { Button } from "@/components/ui/button";
import { ErrorNotice } from "./ErrorNotice";
import { pickFiles, useFileDrop } from "./files";
import { useSeriesAssetUrl } from "./hooks";

interface ImageGridProps {
  seriesId: string;
  /** The images, relative to the folder of the series. */
  images: string[];
  /** How many images at most (the engine refuses more). */
  max: number;
  /** What the images are: names the thumbnails and their buttons. */
  kind: "style" | "reference";
  /** Label of the import button. */
  importLabel: string;
  /** Imports one file (the engine copies it), resolves once the series is saved. */
  onImport: (path: string) => Promise<unknown>;
  onRemove: (image: string) => void;
  /** Something else is changing the images (a removal). */
  busy?: boolean;
  /** The last error of an import or a removal. */
  error: AppError | null | undefined;
  hint?: ReactNode;
}

/**
 * The images of a character, a set or the style of a series: thumbnails with a remove button, an
 * import button that opens the file dialog, and a zone that takes files dropped from the file
 * manager. Files are imported one after the other (each answer is the whole series).
 */
export function ImageGrid({
  seriesId,
  images,
  max,
  kind,
  importLabel,
  onImport,
  onRemove,
  busy = false,
  error,
  hint,
}: ImageGridProps) {
  const { t } = useTranslation();
  const [importing, setImporting] = useState(false);
  const full = images.length >= max;

  async function importAll(paths: string[]) {
    setImporting(true);
    try {
      for (const path of paths) await onImport(path);
    } catch {
      // The error is shown below (`error`); the files before it stay imported.
    } finally {
      setImporting(false);
    }
  }

  async function pick() {
    const paths = await pickFiles("image", true);
    if (paths.length > 0) await importAll(paths);
  }

  const { ref, over } = useFileDrop((paths) => void importAll(paths), !(importing || busy || full));

  return (
    <div
      ref={ref}
      data-over={over}
      className={cn(
        "flex flex-col gap-3 rounded-xl border border-dashed border-border p-3 transition-colors",
        over && "border-primary bg-primary/5",
      )}
    >
      <div className="flex flex-wrap items-center gap-3">
        <Button
          type="button"
          size="sm"
          variant="outline"
          onClick={() => void pick()}
          disabled={importing || busy || full}
        >
          {importing ? (
            <Loader2 className="animate-spin" aria-hidden="true" />
          ) : (
            <ImagePlus aria-hidden="true" />
          )}
          {importLabel}
        </Button>
        <span className="text-xs text-muted-foreground tabular-nums">
          {t("series.images.count", { count: images.length, max })}
        </span>
      </div>
      {hint ? <p className="text-xs text-muted-foreground">{hint}</p> : null}
      {images.length === 0 ? (
        <p className="text-sm text-muted-foreground">{t("series.images.dropHint")}</p>
      ) : (
        <ul className="grid grid-cols-2 gap-3 sm:grid-cols-3 lg:grid-cols-4">
          {images.map((image, index) => (
            <Thumbnail
              key={image}
              seriesId={seriesId}
              image={image}
              index={index + 1}
              kind={kind}
              disabled={importing || busy}
              onRemove={() => onRemove(image)}
            />
          ))}
        </ul>
      )}
      <ErrorNotice error={error} />
    </div>
  );
}

function Thumbnail({
  seriesId,
  image,
  index,
  kind,
  disabled,
  onRemove,
}: {
  seriesId: string;
  image: string;
  index: number;
  kind: "style" | "reference";
  disabled: boolean;
  onRemove: () => void;
}) {
  const { t } = useTranslation();
  const url = useSeriesAssetUrl(seriesId, image);
  return (
    <li className="group relative overflow-hidden rounded-lg ring-1 ring-foreground/10">
      <img
        src={url}
        alt={t(`series.images.alt.${kind}`, { index })}
        className="aspect-square w-full bg-muted object-cover"
      />
      <Button
        type="button"
        size="icon-xs"
        variant="secondary"
        className="absolute top-1.5 right-1.5 opacity-90 shadow"
        aria-label={t(`series.images.remove.${kind}`, { index })}
        disabled={disabled}
        onClick={onRemove}
      >
        <X aria-hidden="true" />
      </Button>
    </li>
  );
}
