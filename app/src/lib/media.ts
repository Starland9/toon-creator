import { commands } from "@/bindings";
import { queryKeys, useCommandQuery } from "@/lib/ipc";

/**
 * The URL of a workspace file: `base` is `http://127.0.0.1:<port>/<token>/` (`media_base_url`),
 * `workspaceRelativePath` a path relative to the workspace with `/` separators
 * (`series/<slug>/episodes/<slug>/clip.mp4`). Each segment is percent-encoded (spaces, `#`, `?`,
 * `%`, accents...), the separators are kept.
 *
 * Empty and `.` segments are dropped. A `..` segment is refused: the browser would resolve it
 * out of the token's folder (the shell refuses it too, but a path of the core never has one).
 *
 * @throws RangeError when the path contains a `..` segment.
 */
export function mediaUrl(base: string, workspaceRelativePath: string): string {
  const segments: string[] = [];
  for (const segment of workspaceRelativePath.split("/")) {
    if (segment === "" || segment === ".") continue;
    if (segment === "..") {
      throw new RangeError(`media path leaves the workspace: ${workspaceRelativePath}`);
    }
    segments.push(encodeURIComponent(segment));
  }
  return `${base.replace(/\/+$/, "")}/${segments.join("/")}`;
}

/**
 * The prefix of the media URLs, `undefined` until the shell answered. Asked once and kept for the
 * whole session: the media server and its token live as long as the app.
 */
export function useMediaBaseUrl(): string | undefined {
  const query = useCommandQuery(queryKeys.mediaBaseUrl(), () => commands.mediaBaseUrl(), {
    staleTime: Number.POSITIVE_INFINITY,
    gcTime: Number.POSITIVE_INFINITY,
  });
  return query.data;
}

/**
 * The URL of a workspace file for an `<img>`, `<audio>` or `<video>`, `undefined` while the base
 * is unknown or when there is no path.
 */
export function useMediaUrl(workspaceRelativePath: string | null | undefined): string | undefined {
  const base = useMediaBaseUrl();
  if (!base || !workspaceRelativePath) return undefined;
  return mediaUrl(base, workspaceRelativePath);
}
