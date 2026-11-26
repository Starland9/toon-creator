import { cn } from "cn";

interface ClipPlayerProps {
  /** The URL of the clip (the media server of the workspace), `undefined` while it is not known. */
  src: string | undefined;
  /** The picture shown before the clip plays: the key image of the shot. */
  poster?: string;
  /** What the player is called for assistive technology (`Clip du plan 2`). */
  label: string;
  className?: string;
}

/**
 * A player for a clip of the workspace, vertical like the final video (9:16). The browser decodes
 * it from the local media server; nothing is sent anywhere.
 */
export function ClipPlayer({ src, poster, label, className }: ClipPlayerProps) {
  return (
    <div
      className={cn("relative aspect-[9/16] w-full overflow-hidden rounded-lg bg-muted", className)}
    >
      {/* biome-ignore lint/a11y/useMediaCaption: an animated clip has no captions: the subtitles are made at the montage */}
      <video
        aria-label={label}
        src={src}
        poster={poster}
        controls
        playsInline
        preload="metadata"
        className="size-full object-cover"
      />
    </div>
  );
}
