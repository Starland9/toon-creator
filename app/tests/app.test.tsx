import { render, screen } from "@testing-library/react";
import { App } from "@/App";
import i18n from "@/i18n";
import en from "@/i18n/en.json";
import fr from "@/i18n/fr.json";

describe("App", () => {
  afterEach(async () => {
    await i18n.changeLanguage("fr");
  });

  it("renders the app title through i18n (fr)", () => {
    render(<App />);
    expect(screen.getByRole("heading", { level: 1, name: fr.app.title })).toBeInTheDocument();
    expect(screen.getByText(fr.app.tagline)).toBeInTheDocument();
  });

  it("follows the active language (en)", async () => {
    await i18n.changeLanguage("en");
    render(<App />);
    expect(screen.getByRole("heading", { level: 1, name: en.app.title })).toBeInTheDocument();
    expect(screen.getByText(en.app.tagline)).toBeInTheDocument();
  });
});
