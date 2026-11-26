import { type ComponentProps, useEffect, useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Input } from "@/components/ui/input";
import { useDraft } from "@/features/series/parts";
import { formatNumber } from "@/features/series/violations";

/** How long a slider waits after its last move before it saves (the engine writes the episode). */
export const SLIDER_COMMIT_DELAY_MS = 400;

interface DbSliderProps {
  label: string;
  /** The saved value, in dB. */
  value: number;
  min: number;
  max: number;
  step?: number;
  disabled?: boolean;
  /** The value, once the user stopped moving the slider. */
  onCommit: (value: number) => void;
}

/** A gain in dB: the value follows the thumb at once and is saved when it stops. */
export function DbSlider({ label, value, min, max, step = 1, disabled, onCommit }: DbSliderProps) {
  const { t, i18n } = useTranslation();
  const id = useId();
  const [draft, setDraft] = useState(value);
  const latest = useRef(onCommit);
  useEffect(() => {
    latest.current = onCommit;
  });
  // The saved value changed under us (another edit, a reload): follow it.
  useEffect(() => setDraft(value), [value]);
  useEffect(() => {
    if (draft === value) return undefined;
    const timer = setTimeout(() => latest.current(draft), SLIDER_COMMIT_DELAY_MS);
    return () => clearTimeout(timer);
  }, [draft, value]);

  return (
    <div className="flex flex-col gap-1">
      <div className="flex items-baseline justify-between gap-2">
        <label htmlFor={id} className="text-sm font-medium">
          {label}
        </label>
        <output htmlFor={id} className="text-xs tabular-nums text-muted-foreground">
          {t("episode.edit.mix.db", { value: formatNumber(draft, i18n.language) })}
        </output>
      </div>
      <input
        id={id}
        type="range"
        min={min}
        max={max}
        step={step}
        value={draft}
        disabled={disabled}
        onChange={(event) => setDraft(Number(event.target.value))}
        className="w-full accent-primary disabled:opacity-50"
      />
    </div>
  );
}

type InputProps = Omit<ComponentProps<typeof Input>, "value" | "onChange" | "onBlur">;

interface CommitInputProps extends InputProps {
  /** The saved text: the field follows it when it changes. */
  saved: string;
  /** What was typed, when the field is left or Enter is pressed and it differs from `saved`. */
  onCommit: (text: string) => void;
}

/** A text field that saves when it is left (or on Enter), not on every key. */
export function CommitInput({ saved, onCommit, onKeyDown, ...props }: CommitInputProps) {
  const [text, setText, dirty] = useDraft(saved);

  function commit() {
    if (dirty) onCommit(text);
  }

  return (
    <Input
      {...props}
      value={text}
      onChange={(event) => setText(event.target.value)}
      onBlur={commit}
      onKeyDown={(event) => {
        onKeyDown?.(event);
        if (event.key === "Enter" && !event.defaultPrevented) {
          event.preventDefault();
          commit();
        }
      }}
    />
  );
}
