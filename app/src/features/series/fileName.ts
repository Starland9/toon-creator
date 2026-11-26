/** The name of a file without its folder, for the paths of the dialog (`/` or `\`). */
export function baseName(path: string): string {
  return path.split(/[\\/]/).at(-1) ?? path;
}

/** A file name without its extension (`jingle.mp3` becomes `jingle`). */
export function withoutExtension(name: string): string {
  const dot = name.lastIndexOf(".");
  return dot > 0 ? name.slice(0, dot) : name;
}
