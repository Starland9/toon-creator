import { Mic, Sparkles } from "lucide-react";
import { useTranslation } from "react-i18next";
import { commands } from "@/bindings";
import { Button } from "@/components/ui/button";

/**
 * Whether the shell offers a command. A voice created from a description or cloned from samples
 * (US2 scenarios 5 and 6, T036-T038) has its commands added later: until they exist in the
 * bindings, the screen does not offer what it cannot do.
 */
function hasCommand(name: string): boolean {
  return name in commands;
}

/**
 * Where « Créer une voix » and « Cloner une voix » go, next to the choice of a voice of the
 * library. Each button appears when its command exists in the bindings **and** the screen that
 * owns the matching dialog gives its handler; without either, nothing is rendered.
 */
export function VoiceCreationSlot({
  onDesign,
  onClone,
}: {
  onDesign?: () => void;
  onClone?: () => void;
}) {
  const { t } = useTranslation();
  const design = onDesign && hasCommand("voiceDesignPreviews") ? onDesign : undefined;
  const clone = onClone && hasCommand("voiceClone") ? onClone : undefined;
  if (!design && !clone) return null;
  return (
    <>
      {design ? (
        <Button type="button" size="sm" variant="outline" onClick={design}>
          <Sparkles aria-hidden="true" />
          {t("series.voice.design")}
        </Button>
      ) : null}
      {clone ? (
        <Button type="button" size="sm" variant="outline" onClick={clone}>
          <Mic aria-hidden="true" />
          {t("series.voice.clone")}
        </Button>
      ) : null}
    </>
  );
}
