import { Clapperboard } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Toaster } from "@/components/ui/sonner";
import { TooltipProvider } from "@/components/ui/tooltip";

export function App() {
  const { t } = useTranslation();

  return (
    <TooltipProvider>
      <div className="flex min-h-screen flex-col items-center justify-center gap-4 bg-background text-foreground">
        <Clapperboard className="size-12 text-primary" aria-hidden="true" />
        <h1 className="text-3xl font-semibold tracking-tight">{t("app.title")}</h1>
        <p className="text-muted-foreground">{t("app.tagline")}</p>
      </div>
      <Toaster />
    </TooltipProvider>
  );
}
