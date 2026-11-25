import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import en from "./en.json";
import fr from "./fr.json";

export const SUPPORTED_LANGUAGES = ["fr", "en"] as const;
export type Language = (typeof SUPPORTED_LANGUAGES)[number];
export const DEFAULT_LANGUAGE: Language = "fr";

export const resources = {
  fr: { translation: fr },
  en: { translation: en },
} as const;

void i18n.use(initReactI18next).init({
  resources,
  lng: DEFAULT_LANGUAGE,
  fallbackLng: "en",
  supportedLngs: SUPPORTED_LANGUAGES,
  interpolation: { escapeValue: false },
  // Resources are bundled, so initialisation is synchronous.
  initAsync: false,
});

// Keep <html lang> in sync with the UI language (accessibility, hyphenation).
i18n.on("languageChanged", (lng) => {
  document.documentElement.lang = lng;
});

export default i18n;
