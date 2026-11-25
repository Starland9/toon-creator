import { useEffect } from "react";
import { commands } from "@/bindings";
import i18n from "@/i18n";
import { queryKeys, useCommandQuery } from "@/lib/ipc";

/**
 * Applies the language saved in the settings when the app starts (FR-037): the UI opens in the
 * default language, then switches as soon as the settings are read. Renders nothing. If the
 * settings cannot be read the default language stays.
 */
export function UiLanguageSync() {
  const settings = useCommandQuery(queryKeys.settings(), () => commands.settingsGet());
  const language = settings.data?.uiLanguage;

  useEffect(() => {
    if (language && language !== i18n.language) void i18n.changeLanguage(language);
  }, [language]);

  return null;
}
