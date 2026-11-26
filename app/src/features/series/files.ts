import { getCurrentWebview } from "@tauri-apps/api/webview";
import { open } from "@tauri-apps/plugin-dialog";
import { type RefObject, useEffect, useRef, useState } from "react";
import i18n from "@/i18n";
import { isTauri } from "@/lib/events";

/** What the engine accepts as an image (PNG, JPEG, WebP). */
export const IMAGE_EXTENSIONS = ["png", "jpg", "jpeg", "webp"];
/** What the engine accepts as an audio file. */
export const AUDIO_EXTENSIONS = ["mp3", "wav", "m4a"];
/** What the engine accepts as a video clip (a shot's own clip, FR-019a; an intro or an end card, FR-008c). */
export const VIDEO_EXTENSIONS = ["mp4", "mov", "webm"];

/** The kinds of file the dialog can ask for, with the extensions and the name of the filter. */
const FILE_KINDS = {
  image: { extensions: IMAGE_EXTENSIONS, name: "series.files.images" },
  audio: { extensions: AUDIO_EXTENSIONS, name: "series.files.audio" },
  video: { extensions: VIDEO_EXTENSIONS, name: "series.files.videos" },
  /** An image or a video: the intro and the end card of the branding. */
  media: {
    extensions: [...IMAGE_EXTENSIONS, ...VIDEO_EXTENSIONS],
    name: "series.files.media",
  },
} as const;

/**
 * Whether a file (a path, or an asset path of a series) is a video, from its extension (MP4, MOV
 * or WebM, whatever the case): the engine tells an image from a video the same way.
 */
export function isVideoPath(path: string): boolean {
  const dot = path.lastIndexOf(".");
  if (dot < 0) return false;
  return VIDEO_EXTENSIONS.includes(path.slice(dot + 1).toLowerCase());
}

/**
 * Asks the user for files with the native dialog. The paths are absolute: the engine copies the
 * files into the series. Cancelling gives `[]`.
 */
export async function pickFiles(
  kind: keyof typeof FILE_KINDS,
  multiple: boolean,
): Promise<string[]> {
  const { name, extensions } = FILE_KINDS[kind];
  const picked = await open({
    multiple,
    directory: false,
    filters: [{ name: i18n.t(name), extensions: [...extensions] }],
  });
  if (picked === null) return [];
  return Array.isArray(picked) ? picked : [picked];
}

/** `true` when the window position (physical pixels) is over the element. */
function isOver(element: HTMLElement | null, position: { x: number; y: number }): boolean {
  if (!element) return false;
  const ratio = window.devicePixelRatio || 1;
  const x = position.x / ratio;
  const y = position.y / ratio;
  const rect = element.getBoundingClientRect();
  return x >= rect.left && x <= rect.right && y >= rect.top && y <= rect.bottom;
}

/**
 * Lets the user drop files from the file manager onto an element: the window of the application
 * reports the paths of what was dropped and where (the web view itself gets no paths). `over` is
 * true while a drag is above the element. Outside the application (tests, a browser) nothing
 * happens: the file dialog is always there.
 */
export function useFileDrop(
  onFiles: (paths: string[]) => void,
  enabled = true,
): { ref: RefObject<HTMLDivElement | null>; over: boolean } {
  const ref = useRef<HTMLDivElement | null>(null);
  const [over, setOver] = useState(false);
  const latest = useRef(onFiles);
  useEffect(() => {
    latest.current = onFiles;
  });

  useEffect(() => {
    if (!enabled || !isTauri()) return;
    let cancelled = false;
    let unlisten: (() => void) | undefined;
    getCurrentWebview()
      .onDragDropEvent((event) => {
        const payload = event.payload;
        if (payload.type === "leave") {
          setOver(false);
          return;
        }
        const inside = isOver(ref.current, payload.position);
        if (payload.type === "drop") {
          setOver(false);
          if (inside && payload.paths.length > 0) latest.current(payload.paths);
        } else {
          setOver(inside);
        }
      })
      .then((stop) => {
        if (cancelled) stop();
        else unlisten = stop;
      })
      .catch(() => {
        // No drag and drop in this window: the dialog still works.
      });
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, [enabled]);

  return { ref, over };
}
