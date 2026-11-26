import { cn } from "cn";
import { Check } from "lucide-react";
import { useTranslation } from "react-i18next";
import type { EpisodeStage } from "@/bindings";
import { currentStep, STEPS, type StepId } from "./script";

interface StageStepperProps {
  /** Where the episode is in the pipeline. */
  stage: EpisodeStage | undefined;
  /** The step whose view is on screen. */
  selected: StepId;
  /** The user picked a step they can look at (the one the pipeline is at, or one behind it). */
  onSelect: (step: StepId) => void;
}

/**
 * The steps of an episode: Idea, Script, Storyboard, Video, Montage, Export. The step the pipeline
 * is at is marked (`aria-current="step"`), the ones behind it are done and can be looked at again,
 * the ones ahead cannot be opened yet.
 */
export function StageStepper({ stage, selected, onSelect }: StageStepperProps) {
  const { t } = useTranslation();
  const current = currentStep(stage);
  const currentIndex = STEPS.indexOf(current);

  return (
    <nav aria-label={t("episode.steps.label")}>
      <ol className="flex flex-wrap gap-2">
        {STEPS.map((step, index) => {
          const isCurrent = step === current;
          const done = index < currentIndex;
          const ahead = index > currentIndex;
          return (
            <li key={step} className="min-w-0 flex-1 basis-28">
              <button
                type="button"
                aria-current={isCurrent ? "step" : undefined}
                disabled={ahead}
                data-selected={step === selected}
                onClick={() => onSelect(step)}
                className={cn(
                  "flex w-full items-center gap-2 rounded-lg border px-3 py-2 text-left text-sm font-medium transition-colors",
                  "focus-visible:outline-2 focus-visible:outline-ring",
                  isCurrent && "border-primary bg-primary/10 text-foreground",
                  done && "border-border text-foreground hover:bg-muted",
                  ahead && "cursor-not-allowed border-dashed text-muted-foreground opacity-60",
                  step === selected && !isCurrent && "bg-muted",
                )}
              >
                <span
                  aria-hidden="true"
                  className={cn(
                    "flex size-5 shrink-0 items-center justify-center rounded-full text-xs",
                    isCurrent ? "bg-primary text-primary-foreground" : "bg-muted",
                    done && "bg-success/20 text-success",
                  )}
                >
                  {done ? <Check className="size-3" /> : index + 1}
                </span>
                <span className="truncate">{t(`episode.steps.${step}`)}</span>
              </button>
            </li>
          );
        })}
      </ol>
    </nav>
  );
}
