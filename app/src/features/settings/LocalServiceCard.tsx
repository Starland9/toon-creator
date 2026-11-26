import { cn } from "cn";
import { Loader2, RefreshCw, RotateCcw } from "lucide-react";
import { type FormEvent, useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { type Capability, commands, type ProviderInfo } from "@/bindings";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import { ErrorNotice } from "@/features/series/ErrorNotice";
import { queryKeys, useCommandMutation } from "@/lib/ipc";
import { StatusPill } from "./ProviderCard";

/** What changes when the address is set or the service is checked: the services and their models. */
const INVALIDATES = [queryKeys.providers(), queryKeys.catalogAll()];

/**
 * A service that runs on this machine (the local voice service `voix`): free, with no key. The
 * card shows its address (the default one until the user sets another), checks it on demand and
 * says what to do when it does not answer. Saving another address replaces the adapter at once
 * and is followed by a check, because the engine only resets the status.
 */
export function LocalServiceCard({ provider }: { provider: ProviderInfo }) {
  const { t } = useTranslation();
  const titleId = useId();
  const [lastError, setLastError] = useState<string | null>(null);

  const verify = useCommandMutation(() => commands.providerVerify(provider.id), {
    invalidates: INVALIDATES,
    onSuccess: (info) => setLastError(info.lastError ?? null),
  });
  const setBaseUrl = useCommandMutation(
    (baseUrl: string | null) => commands.providerSetBaseUrl(provider.id, baseUrl),
    {
      invalidates: INVALIDATES,
      // The new address answers nothing until it is checked.
      onSuccess: () => {
        setLastError(null);
        verify.mutate();
      },
    },
  );
  const busy = verify.isPending || setBaseUrl.isPending;
  const defaultAddress = provider.defaultBaseUrl ?? "";
  const effective = provider.baseUrl ?? defaultAddress;

  const message =
    provider.status === "Unreachable" || provider.status === "Unknown"
      ? t(`settings.providers.local.message.${provider.status}`)
      : null;
  const detail = provider.status === "Unreachable" ? (lastError ?? provider.lastError) : null;

  return (
    <Card role="group" aria-labelledby={titleId} data-provider={provider.id} className="gap-4 px-4">
      <header className="flex items-start justify-between gap-3">
        <div className="flex min-w-0 flex-col gap-2">
          <h3 id={titleId} className="text-base leading-snug font-semibold">
            {provider.displayName}
          </h3>
          <ul aria-label={t("settings.providers.capabilities")} className="flex flex-wrap gap-1.5">
            {provider.capabilities.map((capability: Capability) => (
              <li key={capability}>
                <Badge variant="secondary">{t(`capabilities.${capability}`)}</Badge>
              </li>
            ))}
          </ul>
        </div>
        <StatusPill status={provider.status} />
      </header>

      <div className="flex flex-col gap-1 text-sm">
        <p className="text-muted-foreground">{t("settings.providers.local.free")}</p>
        {message ? (
          <p
            className={cn(
              "mt-1 text-sm",
              provider.status === "Unreachable" ? "text-warning" : "text-muted-foreground",
            )}
          >
            {message}
          </p>
        ) : null}
        {detail ? (
          <p className="break-words font-mono text-xs text-muted-foreground">
            {t("settings.providers.local.lastError", { error: detail })}
          </p>
        ) : null}
      </div>

      <AddressForm
        // The field starts again from the address that applies once it was saved or reset.
        key={effective}
        effective={effective}
        defaultAddress={defaultAddress}
        custom={provider.baseUrl != null}
        busy={busy}
        saving={setBaseUrl.isPending}
        checking={verify.isPending}
        onSave={(baseUrl) => {
          verify.reset();
          setBaseUrl.mutate(baseUrl);
        }}
        onVerify={() => {
          setBaseUrl.reset();
          verify.mutate();
        }}
      />

      <ErrorNotice error={setBaseUrl.error ?? verify.error} />
    </Card>
  );
}

interface AddressFormProps {
  /** The address that applies now. */
  effective: string;
  /** The address that applies when none was chosen. */
  defaultAddress: string;
  /** The user chose an address (the default one is not "chosen"). */
  custom: boolean;
  busy: boolean;
  saving: boolean;
  checking: boolean;
  /** Save the address; `null` goes back to the default one. */
  onSave: (baseUrl: string | null) => void;
  onVerify: () => void;
}

function AddressForm({
  effective,
  defaultAddress,
  custom,
  busy,
  saving,
  checking,
  onSave,
  onVerify,
}: AddressFormProps) {
  const { t } = useTranslation();
  const inputId = useId();
  const [draft, setDraft] = useState(effective);
  const typed = draft.trim();
  const dirty = typed !== effective;

  function submit(event: FormEvent) {
    event.preventDefault();
    if (!dirty || busy) return;
    // The default address is not stored: it follows the application.
    onSave(typed === "" || typed === defaultAddress ? null : typed);
  }

  return (
    <form onSubmit={submit} className="flex flex-col gap-2">
      <label htmlFor={inputId} className="text-xs font-medium text-muted-foreground">
        {t("settings.providers.local.addressLabel")}
      </label>
      <Input
        id={inputId}
        // Not `type="url"`: the engine checks the address, and says why in the user's words.
        inputMode="url"
        value={draft}
        onChange={(event) => setDraft(event.target.value)}
        placeholder={defaultAddress}
        autoComplete="off"
        autoCorrect="off"
        autoCapitalize="off"
        spellCheck={false}
        disabled={busy}
        className="font-mono"
      />
      <p className="text-xs text-muted-foreground">
        {t("settings.providers.local.addressHint", { address: defaultAddress })}
      </p>
      <div className="flex flex-wrap gap-2">
        <Button type="submit" size="sm" disabled={!dirty || busy}>
          {saving ? <Loader2 className="animate-spin" aria-hidden="true" /> : null}
          {t("settings.providers.local.saveAddress")}
        </Button>
        {custom ? (
          <Button
            type="button"
            variant="outline"
            size="sm"
            disabled={busy}
            onClick={() => onSave(null)}
          >
            <RotateCcw aria-hidden="true" />
            {t("settings.providers.local.resetAddress")}
          </Button>
        ) : null}
        <Button type="button" variant="outline" size="sm" disabled={busy} onClick={onVerify}>
          {checking ? (
            <Loader2 className="animate-spin" aria-hidden="true" />
          ) : (
            <RefreshCw aria-hidden="true" />
          )}
          {t("settings.providers.verify")}
        </Button>
      </div>
    </form>
  );
}
