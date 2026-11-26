import { useTranslation } from "react-i18next";
import type { AppError, Capability, NonCommercialUse } from "@/bindings";
import { NonCommercialBadge } from "@/components/NonCommercialBadge";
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

/** The key of the error `export_render` answers when the export was not confirmed. */
export const NONCOMMERCIAL_EXPORT_ERROR = "errors.noncommercialExport";

/** Whether `value` is a plain JSON object (not a list, not `null`). */
function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/**
 * The models the engine named when it refused an export that was not confirmed
 * (`params.uses` of `errors.noncommercialExport`), `[]` for any other error or an unexpected shape.
 */
export function noncommercialUsesOf(error: AppError | null | undefined): NonCommercialUse[] {
  if (error?.i18nKey !== NONCOMMERCIAL_EXPORT_ERROR) return [];
  const list: unknown = error.params.uses;
  if (!Array.isArray(list)) return [];
  return list.flatMap((item: unknown) => {
    if (
      !isRecord(item) ||
      typeof item.model !== "string" ||
      typeof item.displayName !== "string" ||
      typeof item.license !== "string" ||
      typeof item.capability !== "string" ||
      !Array.isArray(item.shots)
    ) {
      return [];
    }
    const shots = item.shots.flatMap((shot: unknown) =>
      isRecord(shot) && typeof shot.shotId === "string" && typeof shot.index === "number"
        ? [{ shotId: shot.shotId, index: shot.index }]
        : [],
    );
    return [
      {
        model: item.model,
        displayName: item.displayName,
        license: item.license,
        capability: item.capability as Capability,
        shots,
      },
    ];
  });
}

interface NoncommercialExportDialogProps {
  /** The models to confirm, `null` while nothing is asked (the dialog is closed). */
  uses: NonCommercialUse[] | null;
  /** The user accepts to export with them (the export is then sent with the confirmation). */
  onConfirm: () => void;
  /** The user gives up: nothing is exported. */
  onCancel: () => void;
}

/**
 * The confirmation before an export that uses the output of a model whose licence forbids
 * commercial use (FR-041): which models, which shots, what it means for a monetised channel, and
 * the way out (replace the voices). Nothing is exported, and nothing is paid, until the user
 * confirms: « Annuler » only closes it.
 */
export function NoncommercialExportDialog({
  uses,
  onConfirm,
  onCancel,
}: NoncommercialExportDialogProps) {
  const { t } = useTranslation();
  return (
    <AlertDialog open={uses !== null} onOpenChange={(open) => !open && onCancel()}>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>{t("episode.edit.export.noncommercial.title")}</AlertDialogTitle>
          <AlertDialogDescription>
            {t("episode.edit.export.noncommercial.intro")}
          </AlertDialogDescription>
        </AlertDialogHeader>

        <ul className="flex flex-col gap-2">
          {(uses ?? []).map((used) => (
            <li key={used.model} className="flex flex-col gap-1 rounded-lg bg-muted/40 p-3">
              <p className="flex flex-wrap items-center gap-2 font-medium">
                <span>{used.displayName}</span>
                <NonCommercialBadge license={used.license} />
              </p>
              <p className="text-xs text-muted-foreground">
                {t("episode.edit.export.noncommercial.license", { license: used.license })}
              </p>
              {used.shots.length > 0 ? (
                <p className="text-xs text-muted-foreground">
                  {t("episode.edit.export.noncommercial.shots", {
                    shots: used.shots
                      .map((shot) =>
                        t("episode.edit.export.noncommercial.shot", { number: shot.index + 1 }),
                      )
                      .join(", "),
                  })}
                </p>
              ) : null}
            </li>
          ))}
        </ul>

        <div className="flex flex-col gap-2 text-sm">
          <p>{t("episode.edit.export.noncommercial.warning")}</p>
          <p className="text-muted-foreground">{t("episode.edit.export.noncommercial.replace")}</p>
        </div>

        <AlertDialogFooter>
          <AlertDialogCancel asChild>
            <Button variant="outline">{t("common.cancel")}</Button>
          </AlertDialogCancel>
          <Button onClick={onConfirm}>{t("episode.edit.export.noncommercial.confirm")}</Button>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}
