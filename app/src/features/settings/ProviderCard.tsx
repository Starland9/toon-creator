import { cn } from "cn";
import {
  CircleAlert,
  CircleCheck,
  CircleHelp,
  CircleX,
  KeyRound,
  Loader2,
  RefreshCw,
  Trash2,
  WifiOff,
} from "lucide-react";
import { type FormEvent, useId, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  type Capability,
  type ConnectionStatus,
  commands,
  type ProviderAccount,
  type ProviderInfo,
} from "@/bindings";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { errorMessage, queryKeys, useCommandMutation } from "@/lib/ipc";
import { useFormatUsd } from "@/lib/money";

/** How each connection status looks: an icon (never colour alone) and a colour. */
const STATUS_LOOK: Record<ConnectionStatus, { icon: typeof CircleCheck; className: string }> = {
  Connected: { icon: CircleCheck, className: "border-success/30 bg-success/10 text-success" },
  InvalidKey: {
    icon: CircleX,
    className: "border-destructive/30 bg-destructive/10 text-destructive",
  },
  NoCredit: { icon: CircleAlert, className: "border-warning/30 bg-warning/10 text-warning" },
  Unreachable: { icon: WifiOff, className: "border-warning/30 bg-warning/10 text-warning" },
  Unknown: { icon: CircleHelp, className: "border-border bg-muted text-muted-foreground" },
};

/** The connection status of a service as a coloured pill with an icon. */
export function StatusPill({ status }: { status: ConnectionStatus }) {
  const { t } = useTranslation();
  const { icon: Icon, className } = STATUS_LOOK[status];
  return (
    <Badge variant="outline" data-status={status} className={cn("h-6 gap-1.5 px-2.5", className)}>
      <Icon aria-hidden="true" />
      {t(`settings.status.${status}`)}
    </Badge>
  );
}

/** A date and time in the language of the UI. */
function formatDateTime(iso: string, language: string): string {
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return iso;
  return new Intl.DateTimeFormat(language, { dateStyle: "medium", timeStyle: "short" }).format(
    date,
  );
}

/** What the check that has just run says about the account, as short lines. */
function AccountLines({ account }: { account: ProviderAccount }) {
  const { t } = useTranslation();
  const formatUsd = useFormatUsd();
  const lines = [
    account.label ? t("settings.providers.account.label", { label: account.label }) : null,
    account.creditUsd != null
      ? t("settings.providers.account.credit", { amount: formatUsd(account.creditUsd) })
      : null,
    account.detail,
  ].filter((line): line is string => Boolean(line));
  if (lines.length === 0) return null;
  return (
    <ul className="flex flex-col gap-0.5 text-xs text-muted-foreground">
      {lines.map((line) => (
        <li key={line}>{line}</li>
      ))}
    </ul>
  );
}

/**
 * One AI service: its status, and the way to connect it with the user's own key (FR-001).
 *
 * The key is typed (or pasted) in a masked field, sent once to the engine, which puts it in the
 * system keychain and checks it; the field is emptied as soon as the key is saved. A key is
 * never read back: the card only knows that one is stored (`hasKey`).
 */
export function ProviderCard({ provider }: { provider: ProviderInfo }) {
  const { t, i18n } = useTranslation();
  const titleId = useId();
  const inputId = useId();
  const [key, setKey] = useState("");
  const [account, setAccount] = useState<ProviderAccount | null>(null);
  const [confirmingDelete, setConfirmingDelete] = useState(false);

  // What changes when a key is added, checked or removed: the services, and the models they offer.
  const invalidates = [queryKeys.providers(), queryKeys.catalogAll()];
  const save = useCommandMutation((value: string) => commands.providerSetKey(provider.id, value), {
    invalidates,
    onSuccess: (info) => {
      setKey("");
      setAccount(info.account ?? null);
    },
  });
  const verify = useCommandMutation(() => commands.providerVerify(provider.id), {
    invalidates,
    onSuccess: (info) => setAccount(info.account ?? null),
  });
  const remove = useCommandMutation(() => commands.providerDeleteKey(provider.id), {
    invalidates,
    onSuccess: () => {
      setAccount(null);
      setConfirmingDelete(false);
    },
  });

  const busy = save.isPending || verify.isPending || remove.isPending;
  // A failed deletion is shown in its confirmation dialog.
  const failure = save.error ?? verify.error;
  const clearErrors = () => {
    save.reset();
    verify.reset();
    remove.reset();
  };

  function submit(event: FormEvent) {
    event.preventDefault();
    if (key.trim() === "" || busy) return;
    clearErrors();
    save.mutate(key);
  }

  const message =
    provider.hasKey && provider.status !== "Connected"
      ? t(`settings.providers.message.${provider.status}`, { provider: provider.displayName })
      : null;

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
        {provider.hasKey ? (
          <p className="flex items-center gap-1.5 font-mono text-muted-foreground">
            <KeyRound className="size-3.5" aria-hidden="true" />
            {t("settings.providers.keyStored")}
          </p>
        ) : (
          <p className="text-muted-foreground">{t("settings.providers.noKey")}</p>
        )}
        {provider.hasKey ? (
          <p className="text-xs text-muted-foreground">
            {provider.lastVerifiedAt
              ? t("settings.providers.lastVerified", {
                  date: formatDateTime(provider.lastVerifiedAt, i18n.language),
                })
              : t("settings.providers.neverVerified")}
          </p>
        ) : null}
        {account ? <AccountLines account={account} /> : null}
        {message ? (
          <p
            className={cn(
              "mt-1 text-sm",
              provider.status === "InvalidKey" ? "text-destructive" : "text-warning",
              provider.status === "Unknown" && "text-muted-foreground",
            )}
          >
            {message}
          </p>
        ) : null}
      </div>

      <form onSubmit={submit} className="flex flex-col gap-2">
        <label htmlFor={inputId} className="text-xs font-medium text-muted-foreground">
          {t("settings.providers.keyLabel")}
        </label>
        <Input
          id={inputId}
          type="password"
          value={key}
          onChange={(event) => setKey(event.target.value)}
          placeholder={t(
            provider.hasKey
              ? "settings.providers.replacePlaceholder"
              : "settings.providers.keyPlaceholder",
          )}
          autoComplete="off"
          autoCorrect="off"
          autoCapitalize="off"
          spellCheck={false}
          disabled={busy}
          className="font-mono placeholder:font-sans"
        />
        <div className="flex flex-wrap gap-2">
          <Button type="submit" size="sm" disabled={key.trim() === "" || busy}>
            {save.isPending ? <Loader2 className="animate-spin" aria-hidden="true" /> : null}
            {t("settings.providers.saveAndVerify")}
          </Button>
          {provider.hasKey ? (
            <>
              <Button
                type="button"
                variant="outline"
                size="sm"
                disabled={busy}
                onClick={() => {
                  clearErrors();
                  verify.mutate();
                }}
              >
                {verify.isPending ? (
                  <Loader2 className="animate-spin" aria-hidden="true" />
                ) : (
                  <RefreshCw aria-hidden="true" />
                )}
                {t("settings.providers.verify")}
              </Button>
              <Button
                type="button"
                variant="destructive"
                size="sm"
                disabled={busy}
                onClick={() => {
                  clearErrors();
                  setConfirmingDelete(true);
                }}
              >
                <Trash2 aria-hidden="true" />
                {t("settings.providers.delete")}
              </Button>
            </>
          ) : null}
        </div>
      </form>

      {failure ? (
        <p role="alert" className="text-sm text-destructive">
          {errorMessage(t, failure)}
        </p>
      ) : null}

      <Dialog open={confirmingDelete} onOpenChange={setConfirmingDelete}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>
              {t("settings.providers.deleteDialog.title", { provider: provider.displayName })}
            </DialogTitle>
            <DialogDescription>{t("settings.providers.deleteDialog.body")}</DialogDescription>
          </DialogHeader>
          {remove.error ? (
            <p role="alert" className="text-sm text-destructive">
              {errorMessage(t, remove.error)}
            </p>
          ) : null}
          <DialogFooter>
            <Button variant="outline" onClick={() => setConfirmingDelete(false)}>
              {t("common.cancel")}
            </Button>
            <Button
              variant="destructive"
              disabled={remove.isPending}
              onClick={() => remove.mutate()}
            >
              {remove.isPending ? <Loader2 className="animate-spin" aria-hidden="true" /> : null}
              {t("settings.providers.deleteDialog.confirm")}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </Card>
  );
}
