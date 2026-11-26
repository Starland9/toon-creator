import { cn } from "cn";
import type { CSSProperties, ReactNode } from "react";

/** The horizontal position and size of something that lasts `durationS` from `startS`. */
export function span(startS: number, durationS: number, pxPerSecond: number): CSSProperties {
  return { left: startS * pxPerSecond, width: Math.max(2, durationS * pxPerSecond) };
}

interface TimelineTrackProps {
  /** What the track is (`Vidéo`, `Voix`...). */
  label: string;
  /** Width of the lane, in pixels. */
  width: number;
  /** Height of the lane, in pixels. */
  height?: number;
  /** Said over the lane when nothing is on it. */
  empty?: string;
  className?: string;
  /** What is on the lane: items placed with [`span`]. */
  children?: ReactNode;
}

/**
 * One horizontal track of the timeline. Its items are positioned by their time (`span`); the label
 * stays visible at the left edge while the lane scrolls.
 */
export function TimelineTrack({
  label,
  width,
  height = 44,
  empty,
  className,
  children,
}: TimelineTrackProps) {
  return (
    // A `<fieldset>` would be the semantic element, but the inner box of a fieldset does not take
    // its height: the absolutely positioned items of the lane would collapse.
    // biome-ignore lint/a11y/useSemanticElements: see above
    <div
      role="group"
      aria-label={label}
      className={cn("relative rounded-md bg-muted/50", className)}
      style={{ width, height }}
    >
      <span className="sticky left-1 top-0.5 z-10 inline-block rounded bg-background/80 px-1 text-[10px] font-medium text-muted-foreground">
        {label}
      </span>
      {empty ? (
        <span className="absolute inset-0 flex items-center justify-center text-xs text-muted-foreground">
          {empty}
        </span>
      ) : null}
      {children}
    </div>
  );
}
