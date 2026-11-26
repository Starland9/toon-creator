import { Loader2 } from "lucide-react";
import { useId } from "react";
import { useTranslation } from "react-i18next";
import { commands } from "@/bindings";
import { errorMessage, queryKeys, useCommandQuery } from "@/lib/ipc";
import { LocalServiceCard } from "./LocalServiceCard";
import { ProviderCard } from "./ProviderCard";

/** The AI services: one card each, to connect them with the user's own keys (US1, FR-001). */
export function ProvidersSection() {
  const { t } = useTranslation();
  const titleId = useId();
  const providers = useCommandQuery(queryKeys.providers(), () => commands.providersList());

  return (
    <section aria-labelledby={titleId} className="flex flex-col gap-4">
      <header className="flex flex-col gap-1">
        <h2 id={titleId} className="text-lg font-semibold tracking-tight">
          {t("settings.sections.providers.title")}
        </h2>
        <p className="text-sm text-muted-foreground">
          {t("settings.sections.providers.description")}
        </p>
      </header>

      {providers.isPending ? (
        <p className="flex items-center gap-2 text-sm text-muted-foreground">
          <Loader2 className="size-4 animate-spin" aria-hidden="true" />
          {t("common.loading")}
        </p>
      ) : providers.isError ? (
        <p className="text-sm text-destructive">{errorMessage(t, providers.error)}</p>
      ) : providers.data.length === 0 ? (
        <p className="text-sm text-muted-foreground">{t("settings.providers.empty")}</p>
      ) : (
        <div className="grid gap-4 md:grid-cols-2">
          {providers.data.map((provider) =>
            // A service that runs on this machine has an address, not a key.
            provider.needsKey ? (
              <ProviderCard key={provider.id} provider={provider} />
            ) : (
              <LocalServiceCard key={provider.id} provider={provider} />
            ),
          )}
        </div>
      )}
    </section>
  );
}
