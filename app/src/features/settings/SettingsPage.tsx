import { useTranslation } from "react-i18next";
import { GeneralSection } from "./GeneralSection";
import { ModelsSection } from "./ModelsSection";
import { ProvidersSection } from "./ProvidersSection";

/**
 * `/settings` (US1): connect the AI services with the user's own keys, choose the default model
 * of each step, and set the language, the spending cap, ffmpeg and the job queue.
 */
export function SettingsPage() {
  const { t } = useTranslation();

  return (
    <div className="mx-auto flex w-full max-w-6xl flex-col gap-10 p-6">
      <header className="flex flex-col gap-1">
        <h1 className="text-2xl font-semibold tracking-tight">{t("pages.settings.title")}</h1>
        <p className="text-muted-foreground">{t("settings.intro")}</p>
      </header>
      <ProvidersSection />
      <ModelsSection />
      <GeneralSection />
    </div>
  );
}
