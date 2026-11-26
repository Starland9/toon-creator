import { Loader2 } from "lucide-react";
import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import { commands, type ProviderInfo } from "@/bindings";
import { Button } from "@/components/ui/button";
import { errorMessage, queryKeys, useCommandQuery } from "@/lib/ipc";

/**
 * What a screen that spends the voice service needs first: a connected service that speaks
 * (a key in the keychain and the `Voice` capability). Without one, it says so and links to the
 * Settings instead of showing a form that cannot work; with one, it renders `children(provider)`.
 */
export function VoiceServiceGate({
  children,
}: {
  children: (provider: ProviderInfo) => ReactNode;
}) {
  const { t } = useTranslation();
  const providers = useCommandQuery(queryKeys.providers(), () => commands.providersList());

  if (providers.isPending) {
    return (
      <p className="flex items-center gap-2 text-sm text-muted-foreground">
        <Loader2 className="size-4 animate-spin" aria-hidden="true" />
        {t("common.loading")}
      </p>
    );
  }
  if (providers.isError) {
    return (
      <p role="alert" className="text-sm text-destructive">
        {errorMessage(t, providers.error)}
      </p>
    );
  }
  const provider = providers.data.find(
    (info) => info.hasKey && info.capabilities.includes("Voice"),
  );
  if (!provider) {
    return (
      <div className="flex flex-col items-start gap-3 text-sm">
        <p>{t("series.voiceService.none")}</p>
        <Button asChild variant="secondary" size="sm">
          <Link to="/settings">{t("series.voiceService.openSettings")}</Link>
        </Button>
      </div>
    );
  }
  return <>{children(provider)}</>;
}
