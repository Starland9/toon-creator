import { useTranslation } from "react-i18next";

/** A screen that a later task fills in: its title and a note. */
export function PlaceholderPage({ titleKey }: { titleKey: string }) {
  const { t } = useTranslation();
  return (
    <section className="flex flex-col gap-2 p-6">
      <h1 className="text-2xl font-semibold tracking-tight">{t(titleKey)}</h1>
      <p className="text-muted-foreground">{t("pages.comingSoon")}</p>
    </section>
  );
}
