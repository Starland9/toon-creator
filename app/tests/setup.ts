import "@testing-library/jest-dom/vitest";
import { cleanup } from "@testing-library/react";
import { afterEach } from "vitest";
import i18n from "../src/i18n";

afterEach(async () => {
  cleanup();
  // Every test starts in the default language.
  await i18n.changeLanguage("fr");
});
