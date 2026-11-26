import { useQueryClient } from "@tanstack/react-query";
import { Loader2 } from "lucide-react";
import { type FormEvent, useEffect, useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { type AppSettings, commands } from "@/bindings";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { errorMessage, queryKeys, useCommandMutation, useCommandQuery } from "@/lib/ipc";
import { microsToUsd, usdToMicros, useFormatUsd } from "@/lib/money";

/**
 * The spending cap that **new** episodes get (`defaultBudgetCap` of the settings), typed in
 * dollars, saved in micro-dollars. Existing episodes keep their cap (which is raised from the
 * episode); the engine refuses a negative cap.
 */
export function DefaultCapEditor() {
  const { t } = useTranslation();
  const settings = useCommandQuery(queryKeys.settings(), () => commands.settingsGet());

  return (
    <section className="flex flex-col gap-3 rounded-xl bg-card p-4 ring-1 ring-foreground/10">
      {settings.isPending ? (
        <p className="flex items-center gap-2 text-sm text-muted-foreground">
          <Loader2 className="size-4 animate-spin" aria-hidden="true" />
          {t("common.loading")}
        </p>
      ) : settings.isError ? (
        <p role="alert" className="text-sm text-destructive">
          {errorMessage(t, settings.error)}
        </p>
      ) : (
        <CapForm settings={settings.data} />
      )}
    </section>
  );
}

function CapForm({ settings }: { settings: AppSettings }) {
  const { t } = useTranslation();
  const formatUsd = useFormatUsd();
  const queryClient = useQueryClient();
  const inputId = useId();
  const update = useCommandMutation(
    (micros: number) => commands.settingsUpdate({ defaultBudgetCap: micros }),
    {
      onSuccess: (updated) => {
        queryClient.setQueryData(queryKeys.settings(), updated);
      },
    },
  );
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
    update.mutate(usdToMicros(usd));
  }

  return (
    <div className="grid gap-3 md:grid-cols-[16rem_1fr] md:items-start">
      <div className="flex flex-col gap-0.5">
        <label htmlFor={inputId} className="text-sm font-medium">
          {t("spending.defaultCap.label")}
        </label>
        <p className="text-xs text-muted-foreground">{t("spending.defaultCap.description")}</p>
      </div>
      <div className="flex flex-col gap-2">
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
          <Button
            type="submit"
            size="sm"
            variant="secondary"
            disabled={text === saved || update.isPending}
          >
            {update.isPending ? <Loader2 className="animate-spin" aria-hidden="true" /> : null}
            {t("spending.defaultCap.save")}
          </Button>
        </form>
        {invalid ? (
          <p role="alert" className="text-sm text-destructive">
            {t("spending.defaultCap.invalid")}
          </p>
        ) : null}
        {update.error ? (
          <p role="alert" className="text-sm text-destructive">
            {errorMessage(t, update.error)}
          </p>
        ) : null}
        {update.isSuccess && text === saved ? (
          <p role="status" className="text-sm text-muted-foreground">
            {t("spending.defaultCap.saved", { amount: formatUsd(settings.defaultBudgetCap ?? 0) })}
          </p>
        ) : null}
      </div>
    </div>
  );
}
