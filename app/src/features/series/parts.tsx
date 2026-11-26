import { cn } from "cn";
import { Loader2, type LucideIcon, Trash2 } from "lucide-react";
import { type FormEvent, type ReactNode, useEffect, useId, useState } from "react";
import { useTranslation } from "react-i18next";
import type { AppError } from "@/bindings";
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
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";
import { ErrorNotice } from "./ErrorNotice";
import { useSeriesAssetUrl } from "./hooks";

// ------------------------------------------------------------------------------------ layout

/** A titled block of a tab: `<section>` named by its heading, so that it is a landmark. */
export function Section({
  title,
  description,
  actions,
  children,
  className,
}: {
  title: string;
  description?: ReactNode;
  actions?: ReactNode;
  children: ReactNode;
  className?: string;
}) {
  const titleId = useId();
  return (
    <section
      aria-labelledby={titleId}
      className={cn(
        "flex flex-col gap-4 rounded-xl bg-card p-4 ring-1 ring-foreground/10",
        className,
      )}
    >
      <header className="flex flex-wrap items-start justify-between gap-2">
        <div className="flex flex-col gap-1">
          <h3 id={titleId} className="text-base font-semibold tracking-tight">
            {title}
          </h3>
          {description ? <p className="text-sm text-muted-foreground">{description}</p> : null}
        </div>
        {actions}
      </header>
      {children}
    </section>
  );
}

/** A label, its control and what to say about it. */
export function Field({
  label,
  htmlFor,
  hint,
  children,
  className,
}: {
  label: string;
  htmlFor: string;
  hint?: ReactNode;
  children: ReactNode;
  className?: string;
}) {
  return (
    <div className={cn("flex flex-col gap-1.5", className)}>
      <label htmlFor={htmlFor} className="text-sm font-medium">
        {label}
      </label>
      {children}
      {hint ? <p className="text-xs text-muted-foreground">{hint}</p> : null}
    </div>
  );
}

export function SaveButton({
  label,
  pending,
  disabled,
}: {
  label: string;
  pending: boolean;
  disabled: boolean;
}) {
  return (
    <Button type="submit" size="sm" variant="secondary" disabled={disabled || pending}>
      {pending ? <Loader2 className="animate-spin" aria-hidden="true" /> : null}
      {label}
    </Button>
  );
}

/** A text that follows the saved value when it changes under us, and knows if it was edited. */
export function useDraft(saved: string): [string, (text: string) => void, boolean] {
  const [text, setText] = useState(saved);
  useEffect(() => setText(saved), [saved]);
  return [text, setText, text !== saved];
}

/** « 120 / 2000 », in red once over the limit. */
export function CharCount({ value, max }: { value: string; max: number }) {
  const count = [...value].length;
  return (
    <span
      className={cn(
        "text-xs tabular-nums text-muted-foreground",
        count > max && "text-destructive",
      )}
    >
      {count} / {max}
    </span>
  );
}

// ---------------------------------------------------------------------------- name + description

/** The patch a form of a name and a description produces: only what changed. */
export interface NameDescriptionPatch {
  name?: string;
  description?: string;
}

/** Name and description of a character or of a set, saved together. */
export function NameDescriptionForm({
  name,
  description,
  descriptionMax,
  descriptionHint,
  onSave,
  pending,
  error,
}: {
  name: string;
  description: string;
  descriptionMax: number;
  descriptionHint?: string;
  onSave: (patch: NameDescriptionPatch) => void;
  pending: boolean;
  error: AppError | null | undefined;
}) {
  const { t } = useTranslation();
  const nameId = useId();
  const descriptionId = useId();
  const [nameText, setNameText, nameDirty] = useDraft(name);
  const [descriptionText, setDescriptionText, descriptionDirty] = useDraft(description);

  function submit(event: FormEvent) {
    event.preventDefault();
    const patch: NameDescriptionPatch = {};
    if (nameDirty) patch.name = nameText;
    if (descriptionDirty) patch.description = descriptionText;
    onSave(patch);
  }

  return (
    <form onSubmit={submit} className="flex flex-col gap-3">
      <Field label={t("series.fields.name")} htmlFor={nameId}>
        <Input
          id={nameId}
          value={nameText}
          onChange={(event) => setNameText(event.target.value)}
          autoComplete="off"
          className="max-w-md"
        />
      </Field>
      <Field label={t("series.fields.description")} htmlFor={descriptionId} hint={descriptionHint}>
        <Textarea
          id={descriptionId}
          value={descriptionText}
          onChange={(event) => setDescriptionText(event.target.value)}
          rows={3}
        />
        <CharCount value={descriptionText} max={descriptionMax} />
      </Field>
      <ErrorNotice error={error} />
      <div className="flex">
        <SaveButton
          label={t("series.fields.saveInfo")}
          pending={pending}
          disabled={!(nameDirty || descriptionDirty)}
        />
      </div>
    </form>
  );
}

// ---------------------------------------------------------------------------------- new item

/** The dialog that asks for the name and the description of a new character or set. */
export function NewItemDialog({
  open,
  onOpenChange,
  title,
  description,
  submitLabel,
  descriptionHint,
  onCreate,
  pending,
  error,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: string;
  description: string;
  submitLabel: string;
  descriptionHint?: string;
  onCreate: (name: string, description: string) => void;
  pending: boolean;
  error: AppError | null | undefined;
}) {
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>{title}</DialogTitle>
          <DialogDescription>{description}</DialogDescription>
        </DialogHeader>
        <NewItemForm
          submitLabel={submitLabel}
          descriptionHint={descriptionHint}
          onCreate={onCreate}
          pending={pending}
          error={error}
        />
      </DialogContent>
    </Dialog>
  );
}

function NewItemForm({
  submitLabel,
  descriptionHint,
  onCreate,
  pending,
  error,
}: {
  submitLabel: string;
  descriptionHint?: string;
  onCreate: (name: string, description: string) => void;
  pending: boolean;
  error: AppError | null | undefined;
}) {
  const { t } = useTranslation();
  const nameId = useId();
  const descriptionId = useId();
  const [name, setName] = useState("");
  const [description, setDescription] = useState("");

  function submit(event: FormEvent) {
    event.preventDefault();
    onCreate(name, description);
  }

  return (
    <form onSubmit={submit} className="flex flex-col gap-3">
      <Field label={t("series.fields.name")} htmlFor={nameId}>
        <Input
          id={nameId}
          value={name}
          onChange={(event) => setName(event.target.value)}
          autoComplete="off"
        />
      </Field>
      <Field label={t("series.fields.description")} htmlFor={descriptionId} hint={descriptionHint}>
        <Textarea
          id={descriptionId}
          value={description}
          onChange={(event) => setDescription(event.target.value)}
          rows={3}
        />
      </Field>
      <ErrorNotice error={error} />
      <div className="flex justify-end">
        <Button type="submit" disabled={pending}>
          {pending ? <Loader2 className="animate-spin" aria-hidden="true" /> : null}
          {submitLabel}
        </Button>
      </div>
    </form>
  );
}

// ---------------------------------------------------------------------------------- deletion

/** « Supprimer X ? »: the engine may refuse (an episode uses it), and the dialog then says why. */
export function DeleteItemDialog({
  open,
  onOpenChange,
  title,
  description,
  onConfirm,
  pending,
  error,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: string;
  description: string;
  onConfirm: () => void;
  pending: boolean;
  error: AppError | null | undefined;
}) {
  const { t } = useTranslation();
  return (
    <AlertDialog open={open} onOpenChange={onOpenChange}>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>{title}</AlertDialogTitle>
          <AlertDialogDescription>{description}</AlertDialogDescription>
        </AlertDialogHeader>
        <ErrorNotice error={error} />
        <AlertDialogFooter>
          <AlertDialogCancel asChild>
            <Button variant="outline">{t("common.cancel")}</Button>
          </AlertDialogCancel>
          <Button variant="destructive" onClick={onConfirm} disabled={pending}>
            {pending ? (
              <Loader2 className="animate-spin" aria-hidden="true" />
            ) : (
              <Trash2 aria-hidden="true" />
            )}
            {t("series.fields.delete")}
          </Button>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}

// ------------------------------------------------------------------------------------ cards

/** The picture of a card: the first reference image of the item, or an icon without one. */
export function CardImage({
  seriesId,
  image,
  alt,
  icon: Icon,
}: {
  seriesId: string;
  image: string | undefined;
  alt: string;
  icon: LucideIcon;
}) {
  const url = useSeriesAssetUrl(seriesId, image);
  if (!image) {
    return (
      <div className="flex aspect-square items-center justify-center bg-muted text-muted-foreground">
        <Icon className="size-10" aria-hidden="true" />
      </div>
    );
  }
  return <img src={url} alt={alt} className="aspect-square w-full bg-muted object-cover" />;
}
