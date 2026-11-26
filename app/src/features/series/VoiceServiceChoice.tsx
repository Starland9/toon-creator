import { useTranslation } from "react-i18next";
import type { ProviderInfo } from "@/bindings";
import { Button } from "@/components/ui/button";

interface VoiceServiceChoiceProps {
  providers: readonly ProviderInfo[];
  /** The id of the service in use. */
  value: string;
  onChange: (providerId: string) => void;
}

/**
 * Which voice service to take voices from, when several can speak (ElevenLabs and the local
 * service): one button per service, the one in use pressed. Nothing is shown for a single one.
 */
export function VoiceServiceChoice({ providers, value, onChange }: VoiceServiceChoiceProps) {
  const { t } = useTranslation();
  if (providers.length < 2) return null;
  return (
    <fieldset className="flex min-w-0 flex-wrap gap-2">
      <legend className="sr-only">{t("series.voiceService.choose")}</legend>
      {providers.map((provider) => (
        <Button
          key={provider.id}
          type="button"
          size="sm"
          variant={provider.id === value ? "default" : "outline"}
          aria-pressed={provider.id === value}
          onClick={() => onChange(provider.id)}
        >
          {provider.displayName}
        </Button>
      ))}
    </fieldset>
  );
}
