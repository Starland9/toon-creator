import { Loader2 } from "lucide-react";
import { type ReactNode, useState } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import { commands, type ProviderInfo } from "@/bindings";
import { Button } from "@/components/ui/button";
import { errorMessage, queryKeys, useCommandQuery } from "@/lib/ipc";
import { VoiceServiceChoice } from "./VoiceServiceChoice";
import { voiceProviders } from "./voiceProviders";

interface VoiceServiceGateProps {
  /**
   * Also offer the service that runs on this machine (the local voice service, free): for what it
   * can do (describing a voice). Without it only a service with an account is offered, and the
   * screen says so when there is none (cloning a voice).
   */
  local?: boolean;
  children: (provider: ProviderInfo) => ReactNode;
}

/**
 * What a screen that makes a voice needs first: a service that speaks (a key in the keychain and
 * the `Voice` capability, or, with `local`, the local voice service when it runs). Without one, it
 * says so and links to the Settings instead of showing a form that cannot work; with several, it
 * lets the user choose; it renders `children(provider)` for the one in use.
 */
export function VoiceServiceGate({ local = false, children }: VoiceServiceGateProps) {
  const { t } = useTranslation();
  const providers = useCommandQuery(queryKeys.providers(), () => commands.providersList());
  const [chosen, setChosen] = useState<string | null>(null);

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
  const usable = voiceProviders(providers.data, { keyedOnly: !local });
  const provider = usable.find((info) => info.id === chosen) ?? usable[0];
  if (!provider) {
    return (
      <div className="flex flex-col items-start gap-3 text-sm">
        <p>{t(local ? "series.voiceService.noneLocal" : "series.voiceService.none")}</p>
        <Button asChild variant="secondary" size="sm">
          <Link to="/settings">{t("series.voiceService.openSettings")}</Link>
        </Button>
      </div>
    );
  }
  return (
    <div className="flex flex-col gap-4">
      <VoiceServiceChoice providers={usable} value={provider.id} onChange={setChosen} />
      {children(provider)}
    </div>
  );
}
