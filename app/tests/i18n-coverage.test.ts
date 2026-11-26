/**
 * The interface is fully available in French and in English (FR-037, T066).
 *
 * Static checks, in four parts:
 *
 * 1. `fr.json` and `en.json` describe the same messages: same keys at every depth, no empty value,
 *    the same `{{placeholders}}`, complete plural groups.
 * 2. Every key the code asks for exists: the literal keys of the sources, and the keys built from
 *    an enum of the bindings (`jobs.state.${state}`).
 * 3. No screen writes a sentence in its source: the texts of `features/**` and `components/**`
 *    (but `components/ui/**`, the generic building blocks) go through `t()`.
 * 4. The detector of part 3 is itself tested, so that it cannot go quiet unnoticed.
 *
 * The keys and violation codes the Rust backend emits are checked by `src/i18n_check.rs` (Rust
 * tests of the shell), and the language switch by `i18n-switch.test.tsx`.
 */
import { readdirSync, readFileSync } from "node:fs";
import { join, relative } from "node:path";
import ts from "typescript";
import en from "@/i18n/en.json";
import fr from "@/i18n/fr.json";

const SRC = join(import.meta.dirname, "../src");

// ------------------------------------------------------------------------------- messages

/** The strings of a language file by key path (`settings.general.language.label`). */
function flatten(node: unknown, path = ""): Map<string, unknown> {
  const out = new Map<string, unknown>();
  if (typeof node === "object" && node !== null && !Array.isArray(node)) {
    for (const [name, child] of Object.entries(node)) {
      const childPath = path === "" ? name : `${path}.${name}`;
      for (const [key, value] of flatten(child, childPath)) out.set(key, value);
    }
  } else {
    out.set(path, node);
  }
  return out;
}

const FR = flatten(fr);
const EN = flatten(en);

/** The `{{names}}` a message interpolates, sorted. */
function placeholders(message: string): string[] {
  return [...message.matchAll(/\{\{\s*([^}\s]+)\s*\}\}/g)].map((match) => match[1] ?? "").sort();
}

const PLURAL_SUFFIX = /_(zero|one|two|few|many|other)$/;

/** Whether `key` is a message, or a plural group (`key_one` / `key_other`) the UI asks for as `key`. */
function hasMessage(messages: Map<string, unknown>, key: string): boolean {
  return messages.has(key) || messages.has(`${key}_one`) || messages.has(`${key}_other`);
}

describe("fr.json and en.json", () => {
  it("have the same keys at every depth, in the same order", () => {
    const frKeys = [...FR.keys()];
    const enKeys = [...EN.keys()];

    expect(
      frKeys.filter((key) => !EN.has(key)),
      "keys missing from en.json",
    ).toEqual([]);
    expect(
      enKeys.filter((key) => !FR.has(key)),
      "keys missing from fr.json",
    ).toEqual([]);
    // Same order: a reviewer can lay the two files side by side.
    expect(enKeys).toEqual(frKeys);
  });

  it("only hold non-empty strings", () => {
    for (const [language, messages] of [
      ["fr", FR],
      ["en", EN],
    ] as const) {
      const invalid = [...messages]
        .filter(([, value]) => typeof value !== "string" || value.trim() === "")
        .map(([key]) => key);
      expect(invalid, `empty or non-string values in ${language}.json`).toEqual([]);
    }
  });

  it("interpolate the same placeholders in both languages", () => {
    const differing: string[] = [];
    for (const [key, frValue] of FR) {
      const enValue = EN.get(key);
      if (typeof frValue !== "string" || typeof enValue !== "string") continue;
      const inFr = placeholders(frValue);
      const inEn = placeholders(enValue);
      if (inFr.join() !== inEn.join()) {
        differing.push(`${key}: fr {{${inFr.join(", ")}}} / en {{${inEn.join(", ")}}}`);
      }
    }

    expect(differing).toEqual([]);
  });

  it("have complete plural groups: every _one has its _other, in both languages", () => {
    const incomplete: string[] = [];
    for (const [language, messages] of [
      ["fr", FR],
      ["en", EN],
    ] as const) {
      for (const key of messages.keys()) {
        const match = PLURAL_SUFFIX.exec(key);
        if (!match) continue;
        const base = key.slice(0, match.index);
        for (const required of ["_one", "_other"]) {
          if (!messages.has(`${base}${required}`)) {
            incomplete.push(`${language}.json: ${base}${required}`);
          }
        }
      }
    }

    expect([...new Set(incomplete)]).toEqual([]);
  });

  it("do not copy a sentence from one language to the other (a cognate word may be the same)", () => {
    // « Image », « Style » or « {{duration}} s » are the same in both languages; a message of
    // four words or more that is identical in both was almost certainly not translated.
    const words = (message: string) =>
      message.replace(/\{\{[^}]*\}\}/g, " ").match(/[A-Za-zÀ-ÿ]{2,}/g);
    const copied = [...FR]
      .filter(([key, value]) => typeof value === "string" && EN.get(key) === value)
      .filter(([, value]) => (words(value as string)?.length ?? 0) >= 4)
      .map(([key]) => key);

    expect(copied, "sentences identical in fr.json and en.json").toEqual([]);
  });
});

// ------------------------------------------------------------------------------- the code

/** Every `.ts` / `.tsx` file under `dir` (the generated bindings and the language files apart). */
function sourceFiles(dir: string): string[] {
  const files: string[] = [];
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) files.push(...sourceFiles(path));
    else if (/\.tsx?$/.test(entry.name) && entry.name !== "bindings.ts") files.push(path);
  }
  return files.sort();
}

function parse(path: string, text: string): ts.SourceFile {
  const kind = path.endsWith("x") ? ts.ScriptKind.TSX : ts.ScriptKind.TS;
  return ts.createSourceFile(path, text, ts.ScriptTarget.Latest, true, kind);
}

function visit(node: ts.Node, callback: (node: ts.Node) => void) {
  callback(node);
  ts.forEachChild(node, (child) => visit(child, callback));
}

function lineOf(file: ts.SourceFile, node: ts.Node): number {
  return file.getLineAndCharacterOfPosition(node.getStart(file)).line + 1;
}

const TOP_LEVEL_NAMESPACES = new Set(Object.keys(fr));

/** A string that is shaped like a key of the language files (`jobs.state.running`). */
function looksLikeKey(text: string): boolean {
  const namespace = /^([A-Za-z]+)\./.exec(text)?.[1];
  return (
    namespace !== undefined &&
    TOP_LEVEL_NAMESPACES.has(namespace) &&
    /^[A-Za-z0-9_.-]+$/.test(text) &&
    !text.endsWith(".")
  );
}

/** The members of a union of string literals exported by the generated bindings. */
function unionMembers(typeName: string): string[] {
  const bindings = readFileSync(join(SRC, "bindings.ts"), "utf8");
  const start = bindings.indexOf(`export type ${typeName} =`);
  expect(start, `type ${typeName} in bindings.ts`).toBeGreaterThanOrEqual(0);
  const body = bindings.slice(start, bindings.indexOf(";", start)).replace(/\/\*[\s\S]*?\*\//g, "");
  return [...body.matchAll(/"([^"]+)"/g)].map((match) => match[1] ?? "");
}

describe("the keys the code asks for", () => {
  it("all exist in fr.json (literal keys of the sources)", () => {
    const missing: string[] = [];
    let checked = 0;
    for (const path of sourceFiles(SRC)) {
      const text = readFileSync(path, "utf8");
      const file = parse(path, text);
      visit(file, (node) => {
        if (!ts.isStringLiteralLike(node) || ts.isImportDeclaration(node.parent)) return;
        if (!looksLikeKey(node.text)) return;
        checked += 1;
        if (!hasMessage(FR, node.text)) {
          missing.push(`${relative(SRC, path)}:${lineOf(file, node)} ${node.text}`);
        }
      });
    }

    // A scan that finds nothing would pass for the wrong reason.
    expect(checked).toBeGreaterThan(400);
    expect(missing).toEqual([]);
  });

  it("all exist for every value of the enum they are built from", () => {
    const families: Array<{ prefix: string; suffix?: string; values: string[] }> = [
      { prefix: "capabilities.", values: unionMembers("Capability") },
      { prefix: "jobs.state.", values: unionMembers("JobState") },
      { prefix: "episode.stages.", values: unionMembers("EpisodeStage") },
      { prefix: "episode.script.framing.", values: unionMembers("Framing") },
      { prefix: "settings.status.", values: unionMembers("ConnectionStatus") },
      { prefix: "settings.general.language.", values: unionMembers("UiLanguage") },
      { prefix: "settings.models.steps.", suffix: ".title", values: unionMembers("Capability") },
      { prefix: "settings.models.steps.", suffix: ".hint", values: unionMembers("Capability") },
    ];

    const missing = families.flatMap(({ prefix, suffix = "", values }) =>
      values.map((value) => `${prefix}${value}${suffix}`).filter((key) => !hasMessage(FR, key)),
    );

    expect(missing).toEqual([]);
  });
});

// ------------------------------------------------------------------- hard-coded strings

/** Words and symbols that are the same in every language: names, units, technical tokens. */
const ALLOWED_WORDS = [
  "Toon Creator",
  "fal.ai",
  "OpenRouter",
  "ElevenLabs",
  "TikTok",
  "ffmpeg",
  "FFmpeg",
  "ffprobe",
  "dB",
  "LUFS",
  "USD",
  "FR",
  "EN",
  "MP3",
  "WAV",
  "M4A",
  "PNG",
  "JPG",
  "WebP",
];

/** The attributes whose value is read by the user (or a screen reader). */
const TEXT_ATTRIBUTES = new Set([
  "placeholder",
  "title",
  "alt",
  "aria-label",
  "aria-description",
  "aria-placeholder",
  "aria-roledescription",
  "aria-valuetext",
]);

/** Object properties that carry a label, in a table of options for instance. */
const TEXT_PROPERTIES = new Set([
  "label",
  "title",
  "description",
  "placeholder",
  "tooltip",
  "hint",
  "caption",
  "heading",
  "ariaLabel",
]);

/** Calls whose first argument is shown to the user as is. */
const NOTIFICATION_CALL = /^(toast|sonner)(\.(success|error|warning|info|message|loading))?$/;

/** The part of `text` that is not an allowed name or unit. */
function withoutAllowedWords(text: string): string {
  let remaining = text;
  for (const word of [...ALLOWED_WORDS].sort((a, b) => b.length - a.length)) {
    const escaped = word.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    remaining = remaining.replace(
      new RegExp(`(?<![A-Za-zÀ-ÿ])${escaped}(?![A-Za-zÀ-ÿ])`, "g"),
      " ",
    );
  }
  return remaining;
}

/** Whether `text` reads as a word of a human language (two letters in a row, once allowed names go). */
function isProse(text: string): boolean {
  return /[A-Za-zÀ-ÿ]{2,}/.test(withoutAllowedWords(text));
}

/** A string that reads as a label or a sentence (a capital, a space), not as a class or a key. */
function isLabelLike(text: string): boolean {
  return isProse(text) && /(\p{Lu}\p{Ll}|\s)/u.test(withoutAllowedWords(text));
}

/** The texts a source writes for the user without going through `t()`. */
function findHardCodedStrings(path: string, text: string): string[] {
  const file = parse(path, text);
  const found: string[] = [];
  const report = (node: ts.Node, what: string, value: string) =>
    found.push(`${path}:${lineOf(file, node)} ${what} ${JSON.stringify(value.trim())}`);

  /**
   * The texts an expression can evaluate to: itself, the branches of a condition, the right of
   * `&&` / `||` / `??`, the pieces of a template. Anything else (a call, a comparison, an
   * element) is not text written for the user; `t(...)` is a call, so it passes.
   */
  const literalsOf = (node: ts.Node): ts.Node[] => {
    if (ts.isParenthesizedExpression(node) || ts.isAsExpression(node)) {
      return literalsOf(node.expression);
    }
    if (ts.isConditionalExpression(node)) {
      return [...literalsOf(node.whenTrue), ...literalsOf(node.whenFalse)];
    }
    if (ts.isBinaryExpression(node)) {
      const kind = node.operatorToken.kind;
      if (kind === ts.SyntaxKind.AmpersandAmpersandToken) return literalsOf(node.right);
      if (kind === ts.SyntaxKind.BarBarToken || kind === ts.SyntaxKind.QuestionQuestionToken) {
        return [...literalsOf(node.left), ...literalsOf(node.right)];
      }
      return [];
    }
    if (ts.isStringLiteralLike(node)) return [node];
    if (ts.isTemplateExpression(node)) {
      return [node.head, ...node.templateSpans.map((span) => span.literal)];
    }
    return [];
  };

  visit(file, (node) => {
    // <p>Some text</p>
    if (ts.isJsxText(node) && isProse(node.text)) report(node, "JSX text", node.text);

    // <p>{"Some text"}</p>, <p>{cond ? "A" : "B"}</p>
    if (
      ts.isJsxExpression(node) &&
      node.expression &&
      (ts.isJsxElement(node.parent) || ts.isJsxFragment(node.parent))
    ) {
      for (const literal of literalsOf(node.expression)) {
        const value = (literal as ts.StringLiteralLike).text;
        if (isProse(value)) report(literal, "JSX string", value);
      }
    }

    // <input placeholder="Some text" aria-label={"Some text"} />
    if (
      ts.isJsxAttribute(node) &&
      node.initializer &&
      TEXT_ATTRIBUTES.has(node.name.getText(file))
    ) {
      const name = node.name.getText(file);
      const expression = ts.isJsxExpression(node.initializer)
        ? node.initializer.expression
        : node.initializer;
      for (const literal of expression ? literalsOf(expression) : []) {
        const value = (literal as ts.StringLiteralLike).text;
        if (isProse(value)) report(literal, `${name}=`, value);
      }
    }

    // { label: "Some text" }
    if (
      ts.isPropertyAssignment(node) &&
      TEXT_PROPERTIES.has(node.name.getText(file)) &&
      ts.isStringLiteralLike(node.initializer) &&
      isLabelLike(node.initializer.text)
    ) {
      report(node.initializer, `${node.name.getText(file)}:`, node.initializer.text);
    }

    // toast.error("Some text")
    if (ts.isCallExpression(node) && NOTIFICATION_CALL.test(node.expression.getText(file))) {
      const [first] = node.arguments;
      if (first && ts.isStringLiteralLike(first) && isProse(first.text)) {
        report(first, "notification", first.text);
      }
    }
  });
  return found;
}

/** The screens and their parts: everything under `features/` and `components/` but `components/ui/`. */
function screenFiles(): string[] {
  const uiDir = join(SRC, "components", "ui");
  return [
    ...sourceFiles(join(SRC, "features")),
    ...sourceFiles(join(SRC, "components")).filter((path) => !path.startsWith(uiDir)),
    join(SRC, "App.tsx"),
    join(SRC, "router.tsx"),
  ];
}

describe("hard-coded texts", () => {
  it("do not appear in the screens: every text goes through t()", () => {
    const files = screenFiles();
    const offenders = files.flatMap((path) =>
      findHardCodedStrings(relative(SRC, path), readFileSync(path, "utf8")),
    );

    expect(files.length).toBeGreaterThan(50);
    expect(offenders).toEqual([]);
  });
});

describe("the detector of hard-coded texts", () => {
  const detect = (source: string) => findHardCodedStrings("Example.tsx", source);

  it("finds a text in JSX, an expression, an attribute, a label and a notification", () => {
    const offenders = detect(`
      export function Example({ ok }: { ok: boolean }) {
        toast.error("Something failed");
        const options = [{ label: "Save the file" }];
        return (
          <section>
            <h1>Series list</h1>
            <p>{"Nothing yet"}</p>
            <p>{ok ? "Done" : "Not done"}</p>
            <input placeholder="Name of the series" aria-label="Series name" />
            <img alt="A cartoon character" title={\`Hello \${name}\`} />
          </section>
        );
      }
    `);

    expect(offenders).toHaveLength(10);
    expect(offenders.join("\n")).toContain('JSX text "Series list"');
    expect(offenders.join("\n")).toContain('placeholder= "Name of the series"');
    expect(offenders.join("\n")).toContain('notification "Something failed"');
    expect(offenders.join("\n")).toContain('label: "Save the file"');
  });

  it("lets translated texts, symbols, units, brand names and technical values through", () => {
    const offenders = detect(`
      export function Example({ job, cap }: { job: Job; cap: number }) {
        const { t } = useTranslation();
        const style = { label: "text-muted-foreground", name: "series.files.images" };
        return (
          <section className="flex gap-2" data-testid="example">
            <h1>{t("pages.series.title")}</h1>
            <p>{cap} s · {cap} dB · $ {cap} · {cap} LUFS</p>
            <p>Toon Creator, TikTok, fal.ai / OpenRouter / ElevenLabs</p>
            <button type="button" aria-label={t("common.close")} title={\`\${job.provider} · \${job.model}\`}>
              ×
            </button>
            <input placeholder={t("series.create.namePlaceholder")} />
            <p>{" "}</p>
          </section>
        );
      }
    `);

    expect(offenders).toEqual([]);
  });
});
