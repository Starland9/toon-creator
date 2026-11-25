import { type UseQueryResult, useQueryClient } from "@tanstack/react-query";
import { cn } from "cn";
import { CircleCheck, Loader2, TriangleAlert } from "lucide-react";
import { type FormEvent, type ReactNode, useEffect, useId, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  type AppError,
  type AppSettings,
  commands,
  type DoctorReport,
  type SettingsPatch,
  type UiLanguage,
} from "@/bindings";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { errorMessage, queryKeys, useCommandMutation, useCommandQuery } from "@/lib/ipc";
import { microsToUsd, usdToMicros } from "@/lib/money";

/** The languages the interface is translated in (FR-037), each named in its own language. */
const LANGUAGES: readonly UiLanguage[] = ["fr", "en"];

/** The range offered for the number of simultaneous jobs of a service. */
const MIN_JOBS = 1;
const MAX_JOBS = 10;

/** How `ffmpeg` can be installed, by system (FR-038). */
const FFMPEG_INSTALL_COMMANDS = [
  "sudo apt install ffmpeg",
  "brew install ffmpeg",
  "winget install Gyan.FFmpeg",
] as const;

/** Saves a patch of the settings, and keeps what the screens read in line with the result. */
function useSettingsUpdate() {
  const queryClient = useQueryClient();
  return useCommandMutation((patch: SettingsPatch) => commands.settingsUpdate(patch), {
    // ffmpeg is looked for again when its path changes: `doctor` has a new answer.
    invalidates: [queryKeys.doctor()],
    onSuccess: (settings) => {
      queryClient.setQueryData(queryKeys.settings(), settings);
    },
  });
}

/** Language, spending cap, ffmpeg and job queue (FR-037, FR-038). */
export function GeneralSection() {
  const { t } = useTranslation();
  const titleId = useId();
  const settings = useCommandQuery(queryKeys.settings(), () => commands.settingsGet());

  return (
    <section aria-labelledby={titleId} className="flex flex-col gap-4">
      <header className="flex flex-col gap-1">
        <h2 id={titleId} className="text-lg font-semibold tracking-tight">
          {t("settings.sections.general.title")}
        </h2>
        <p className="text-sm text-muted-foreground">
          {t("settings.sections.general.description")}
        </p>
      </header>

      <div className="flex flex-col divide-y divide-border rounded-xl bg-card ring-1 ring-foreground/10">
        <LanguageField />
        {settings.isPending ? (
          <p className="flex items-center gap-2 p-4 text-sm text-muted-foreground">
            <Loader2 className="size-4 animate-spin" aria-hidden="true" />
            {t("common.loading")}
          </p>
        ) : settings.isError ? (
          <p className="p-4 text-sm text-destructive">{errorMessage(t, settings.error)}</p>
        ) : (
          <>
            <BudgetField settings={settings.data} />
            <JobsField settings={settings.data} />
            <FfmpegField settings={settings.data} />
          </>
        )}
      </div>
    </section>
  );
}

/** A row of the general settings: what it is, and its control. */
function Field({
  label,
  description,
  htmlFor,
  children,
}: {
  label: string;
  description: string;
  htmlFor?: string;
  children: ReactNode;
}) {
  return (
    <div className="grid gap-3 p-4 md:grid-cols-[14rem_1fr] md:items-start">
      <div className="flex flex-col gap-0.5">
        <label htmlFor={htmlFor} className="text-sm font-medium">
          {label}
        </label>
        <p className="text-xs text-muted-foreground">{description}</p>
      </div>
      <div className="flex flex-col gap-2">{children}</div>
    </div>
  );
}

/** What went wrong with a field: the engine's refusal, or the check done before asking it. */
function FieldError({ children }: { children: ReactNode }) {
  return (
    <p role="alert" className="text-sm text-destructive">
      {children}
    </p>
  );
}

// ------------------------------------------------------------------------------------ language

/** FR / EN switch: the interface changes at once, then the choice is saved. */
function LanguageField() {
  const { t, i18n } = useTranslation();
  const labelId = useId();
  const update = useSettingsUpdate();

  function choose(language: UiLanguage) {
    const previous = i18n.language;
    if (language === previous) return;
    update.reset();
    void i18n.changeLanguage(language);
    // A language that could not be saved is not kept: the screen says what it saved.
    update.mutate({ uiLanguage: language }, { onError: () => void i18n.changeLanguage(previous) });
  }

  return (
    <div className="grid gap-3 p-4 md:grid-cols-[14rem_1fr] md:items-start">
      <div className="flex flex-col gap-0.5">
        <span id={labelId} className="text-sm font-medium">
          {t("settings.general.language.label")}
        </span>
        <p className="text-xs text-muted-foreground">
          {t("settings.general.language.description")}
        </p>
      </div>
      <div className="flex flex-col gap-2">
        <fieldset aria-labelledby={labelId} className="flex min-w-0 gap-2">
          {LANGUAGES.map((language) => (
            <Button
              key={language}
              type="button"
              size="sm"
              variant={i18n.language === language ? "default" : "outline"}
              aria-pressed={i18n.language === language}
              onClick={() => choose(language)}
            >
              {t(`settings.general.language.${language}`)}
            </Button>
          ))}
        </fieldset>
        {update.error ? <FieldError>{errorMessage(t, update.error)}</FieldError> : null}
      </div>
    </div>
  );
}

// -------------------------------------------------------------------------------------- budget

/** The default spending cap of an episode, typed in dollars, saved in micro-dollars. */
function BudgetField({ settings }: { settings: AppSettings }) {
  const { t } = useTranslation();
  const inputId = useId();
  const update = useSettingsUpdate();
  const saved = String(microsToUsd(settings.defaultBudgetCap ?? 0));
  const [text, setText] = useState(saved);
  const [invalid, setInvalid] = useState(false);

  // The saved value is the reference: follow it when it changes under us.
  useEffect(() => setText(saved), [saved]);

  function submit(event: FormEvent) {
    event.preventDefault();
    const usd = Number(text);
    if (text.trim() === "" || !Number.isFinite(usd) || usd < 0) {
      setInvalid(true);
      return;
    }
    setInvalid(false);
    update.mutate({ defaultBudgetCap: usdToMicros(usd) });
  }

  return (
    <Field
      label={t("settings.general.budget.label")}
      description={t("settings.general.budget.description")}
      htmlFor={inputId}
    >
      <form onSubmit={submit} noValidate className="flex flex-wrap items-center gap-2">
        <div className="flex items-center gap-1.5">
          <span aria-hidden="true" className="text-sm text-muted-foreground">
            $
          </span>
          <Input
            id={inputId}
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
        <SaveButton
          label={t("settings.general.budget.save")}
          pending={update.isPending}
          disabled={text === saved}
        />
      </form>
      {invalid ? <FieldError>{t("settings.general.budget.invalid")}</FieldError> : null}
      {update.error ? <FieldError>{errorMessage(t, update.error)}</FieldError> : null}
    </Field>
  );
}

// ---------------------------------------------------------------------------------------- jobs

/** How many generations run at once at one service. */
function JobsField({ settings }: { settings: AppSettings }) {
  const { t } = useTranslation();
  const inputId = useId();
  const update = useSettingsUpdate();
  const saved = String(settings.maxConcurrentJobsPerProvider ?? MIN_JOBS);
  const [text, setText] = useState(saved);
  const [invalid, setInvalid] = useState(false);

  useEffect(() => setText(saved), [saved]);

  function submit(event: FormEvent) {
    event.preventDefault();
    const jobs = Number(text);
    if (text.trim() === "" || !Number.isInteger(jobs) || jobs < MIN_JOBS || jobs > MAX_JOBS) {
      setInvalid(true);
      return;
    }
    setInvalid(false);
    update.mutate({ maxConcurrentJobsPerProvider: jobs });
  }

  return (
    <Field
      label={t("settings.general.jobs.label")}
      description={t("settings.general.jobs.description")}
      htmlFor={inputId}
    >
      <form onSubmit={submit} noValidate className="flex flex-wrap items-center gap-2">
        <Input
          id={inputId}
          type="number"
          inputMode="numeric"
          min={MIN_JOBS}
          max={MAX_JOBS}
          step={1}
          value={text}
          onChange={(event) => setText(event.target.value)}
          aria-invalid={invalid}
          className="w-24 font-mono"
        />
        <SaveButton
          label={t("settings.general.jobs.save")}
          pending={update.isPending}
          disabled={text === saved}
        />
      </form>
      {invalid ? (
        <FieldError>
          {t("settings.general.jobs.invalid", { min: MIN_JOBS, max: MAX_JOBS })}
        </FieldError>
      ) : null}
      {update.error ? <FieldError>{errorMessage(t, update.error)}</FieldError> : null}
    </Field>
  );
}

// -------------------------------------------------------------------------------------- ffmpeg

/** The path of ffmpeg, and what `doctor` found with it (FR-038). */
function FfmpegField({ settings }: { settings: AppSettings }) {
  const { t } = useTranslation();
  const inputId = useId();
  const update = useSettingsUpdate();
  const doctor = useCommandQuery(queryKeys.doctor(), () => commands.doctor());
  const saved = settings.ffmpegPath ?? "";
  const [text, setText] = useState(saved);

  useEffect(() => setText(saved), [saved]);

  function submit(event: FormEvent) {
    event.preventDefault();
    update.mutate({ ffmpegPath: text });
  }

  return (
    <Field
      label={t("settings.general.ffmpeg.label")}
      description={t("settings.general.ffmpeg.description")}
      htmlFor={inputId}
    >
      <form onSubmit={submit} className="flex flex-wrap items-center gap-2">
        <Input
          id={inputId}
          type="text"
          value={text}
          onChange={(event) => setText(event.target.value)}
          placeholder={t("settings.general.ffmpeg.placeholder")}
          autoComplete="off"
          spellCheck={false}
          className="max-w-md min-w-60 flex-1 font-mono"
        />
        <SaveButton
          label={t("settings.general.ffmpeg.save")}
          pending={update.isPending}
          disabled={text.trim() === saved}
        />
      </form>
      {update.error ? <FieldError>{errorMessage(t, update.error)}</FieldError> : null}
      <FfmpegStatus doctor={doctor} />
    </Field>
  );
}

function FfmpegStatus({ doctor }: { doctor: UseQueryResult<DoctorReport, AppError> }) {
  const { t } = useTranslation();
  if (doctor.isPending) return null;
  if (doctor.isError) {
    return <p className="text-sm text-destructive">{errorMessage(t, doctor.error)}</p>;
  }

  const { ffmpeg } = doctor.data;
  if (!ffmpeg.found) {
    return (
      <div className="flex flex-col gap-2 rounded-lg border border-warning/30 bg-warning/10 p-3 text-sm">
        <p className="flex items-start gap-2 text-warning">
          <TriangleAlert className="mt-0.5 size-4 shrink-0" aria-hidden="true" />
          <span>
            {ffmpeg.error ? errorMessage(t, ffmpeg.error) : t("settings.general.ffmpeg.missing")}
          </span>
        </p>
        <p className="text-xs text-muted-foreground">{t("settings.general.ffmpeg.installHint")}</p>
        <ul className="flex flex-col gap-1">
          {FFMPEG_INSTALL_COMMANDS.map((command) => (
            <li key={command}>
              <code className="rounded bg-muted px-1.5 py-0.5 font-mono text-xs">{command}</code>
            </li>
          ))}
        </ul>
      </div>
    );
  }
  return (
    <ul className="flex flex-col gap-1 text-sm">
      <li className="flex items-center gap-2">
        <CircleCheck className="size-4 shrink-0 text-success" aria-hidden="true" />
        <span>{t("settings.general.ffmpeg.found", { version: ffmpeg.version ?? "" })}</span>
      </li>
      {ffmpeg.path ? (
        <li className="pl-6">
          <code className="font-mono text-xs text-muted-foreground">{ffmpeg.path}</code>
        </li>
      ) : null}
      <li
        className={cn("pl-6 text-xs", ffmpeg.hasLibass ? "text-muted-foreground" : "text-warning")}
      >
        {ffmpeg.hasLibass
          ? t("settings.general.ffmpeg.libassOk")
          : t("settings.general.ffmpeg.libassMissing")}
      </li>
    </ul>
  );
}

function SaveButton({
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
