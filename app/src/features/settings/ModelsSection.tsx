import { Loader2, PlugZap, RefreshCw, TriangleAlert } from "lucide-react";
import { type ReactNode, useId } from "react";
import { useTranslation } from "react-i18next";
import { type Capability, commands, type ModelRef, type ModelSpec } from "@/bindings";
import { NonCommercialBadge } from "@/components/NonCommercialBadge";
import { Button } from "@/components/ui/button";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { errorMessage, queryKeys, useCommandMutation, useCommandQuery } from "@/lib/ipc";
import { nonCommercialLicense } from "@/lib/license";
import { formatPricing } from "./pricing";

/** The steps of the pipeline, in the order they run. */
const STEPS: readonly Capability[] = ["Text", "Image", "Video", "Voice", "LipSync", "Music", "Sfx"];

/** A model as the value of a select: provider and model id, which may itself contain slashes. */
function modelKey(model: ModelRef | ModelSpec): string {
  return "modelId" in model
    ? `${model.provider}/${model.modelId}`
    : `${model.provider}/${model.model}`;
}

/** The default model of each step among the models the connected services offer (FR-003). */
export function ModelsSection() {
  const { t } = useTranslation();
  const titleId = useId();
  const warnings = useCommandQuery(queryKeys.catalogWarnings(), () => commands.catalogWarnings());
  // The override file is read again; the models, the warnings and the default models of the
  // steps (the catalog's own default may have changed) are loaded again from the engine.
  const reload = useCommandMutation(() => commands.catalogReload(), {
    invalidates: [queryKeys.catalogAll(), queryKeys.catalogWarnings(), queryKeys.defaultModelAll()],
  });

  return (
    <section aria-labelledby={titleId} className="flex flex-col gap-4">
      <header className="flex flex-col gap-1">
        <h2 id={titleId} className="text-lg font-semibold tracking-tight">
          {t("settings.sections.models.title")}
        </h2>
        <p className="text-sm text-muted-foreground">{t("settings.sections.models.description")}</p>
      </header>

      <div className="flex flex-col gap-1.5">
        <div className="flex flex-wrap items-center gap-3">
          <Button
            type="button"
            size="sm"
            variant="secondary"
            disabled={reload.isPending}
            onClick={() => reload.mutate()}
          >
            {reload.isPending ? (
              <Loader2 className="animate-spin" aria-hidden="true" />
            ) : (
              <RefreshCw aria-hidden="true" />
            )}
            {t("settings.models.reloadButton")}
          </Button>
          {reload.isSuccess ? (
            <p role="status" className="text-sm text-muted-foreground">
              {reload.data.length === 0
                ? t("settings.models.reloadedClean")
                : t("settings.models.reloadedWithWarnings", { count: reload.data.length })}
            </p>
          ) : null}
        </div>
        {reload.error ? (
          <p role="alert" className="text-sm text-destructive">
            {errorMessage(t, reload.error)}
          </p>
        ) : null}
        <p className="text-xs text-muted-foreground">{t("settings.models.reloadHint")}</p>
      </div>

      {warnings.data && warnings.data.length > 0 ? (
        <div className="flex flex-col gap-1 rounded-lg border border-warning/30 bg-warning/10 p-3 text-sm text-warning">
          <p className="flex items-center gap-2 font-medium">
            <TriangleAlert className="size-4 shrink-0" aria-hidden="true" />
            {t("settings.models.warnings", { count: warnings.data.length })}
          </p>
          <ul className="list-disc pl-9 font-mono text-xs">
            {warnings.data.map((warning) => (
              <li key={warning}>{warning}</li>
            ))}
          </ul>
          <p className="pl-6 text-xs">{t("settings.models.warningsHint")}</p>
        </div>
      ) : null}

      <div className="flex flex-col divide-y divide-border rounded-xl bg-card ring-1 ring-foreground/10">
        {STEPS.map((capability) => (
          <ModelStep key={capability} capability={capability} />
        ))}
      </div>
    </section>
  );
}

/** One step: the models its connected services offer with their price, and the default one. */
function ModelStep({ capability }: { capability: Capability }) {
  const { t } = useTranslation();
  const titleId = useId();
  const models = useCommandQuery(queryKeys.catalog(capability), () =>
    commands.catalogList(capability),
  );
  const current = useCommandQuery(queryKeys.defaultModel(capability), () =>
    commands.defaultModelGet(capability),
  );
  // Only to name the services in the messages; the cards share this query.
  const providers = useCommandQuery(queryKeys.providers(), () => commands.providersList());
  const choose = useCommandMutation(
    (model: ModelRef) => commands.defaultModelSet(capability, model),
    { invalidates: [queryKeys.defaultModel(capability), queryKeys.settings()] },
  );

  const available = models.data ?? [];
  const byKey = new Map(available.map((model) => [modelKey(model), model]));
  const chosen = choose.isPending && choose.variables ? choose.variables : current.data;
  const selectedKey = chosen && byKey.has(modelKey(chosen)) ? modelKey(chosen) : undefined;

  const providerName = (id: string) =>
    providers.data?.find((provider) => provider.id === id)?.displayName ?? id;
  const compatible = (providers.data ?? [])
    .filter((provider) => provider.capabilities.includes(capability))
    .map((provider) => provider.displayName);

  let body: ReactNode;
  if (models.isPending) {
    body = <Loader2 className="size-4 animate-spin text-muted-foreground" aria-hidden="true" />;
  } else if (models.isError) {
    body = <p className="text-sm text-destructive">{errorMessage(t, models.error)}</p>;
  } else if (available.length === 0) {
    body = (
      <div className="flex flex-col gap-1 text-sm">
        <p className="flex items-center gap-2 font-medium text-warning">
          <PlugZap className="size-4 shrink-0" aria-hidden="true" />
          <span>{t("settings.models.connectService")}</span>
        </p>
        {compatible.length > 0 ? (
          <p className="text-xs text-muted-foreground">
            {t("settings.models.compatibleServices", { providers: compatible.join(", ") })}
          </p>
        ) : null}
      </div>
    );
  } else {
    body = (
      <div className="flex flex-col gap-1.5">
        <Select
          value={selectedKey ?? ""}
          onValueChange={(key) => {
            const model = byKey.get(key);
            if (model) choose.mutate({ provider: model.provider, model: model.modelId });
          }}
        >
          <SelectTrigger aria-labelledby={titleId} className="w-full max-w-xl">
            <SelectValue placeholder={t("settings.models.placeholder")} />
          </SelectTrigger>
          <SelectContent>
            {available.map((model) => (
              <ModelOption key={modelKey(model)} model={model} />
            ))}
          </SelectContent>
        </Select>
        {current.data && !selectedKey && !choose.isPending ? (
          <p className="text-xs text-warning">
            {t("settings.models.defaultUnavailable", {
              provider: providerName(current.data.provider),
            })}
          </p>
        ) : null}
        {choose.error ? (
          <p role="alert" className="text-sm text-destructive">
            {errorMessage(t, choose.error)}
          </p>
        ) : null}
      </div>
    );
  }

  return (
    <fieldset
      aria-labelledby={titleId}
      className="min-w-0 grid gap-3 p-4 md:grid-cols-[14rem_1fr] md:items-start"
    >
      <div className="flex flex-col gap-0.5">
        <h3 id={titleId} className="text-sm font-medium">
          {t(`settings.models.steps.${capability}.title`)}
        </h3>
        <p className="text-xs text-muted-foreground">
          {t(`settings.models.steps.${capability}.hint`)}
        </p>
      </div>
      {body}
    </fieldset>
  );
}

function ModelOption({ model }: { model: ModelSpec }) {
  const { t } = useTranslation();
  const price = formatPricing(model.pricing, t);
  const license = nonCommercialLicense(model);
  return (
    <SelectItem value={modelKey(model)} title={price.title}>
      <span className="truncate">{model.displayName}</span>
      {license ? <NonCommercialBadge license={license} /> : null}
      <span className="ml-auto pl-3 font-mono text-xs text-muted-foreground">{price.label}</span>
    </SelectItem>
  );
}
