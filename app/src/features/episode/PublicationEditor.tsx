import { X } from "lucide-react";
import { type KeyboardEvent, useId, useState } from "react";
import { useTranslation } from "react-i18next";
import type { Publication } from "@/bindings";
import { Badge } from "@/components/ui/badge";
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";
import { CharCount, Field, Section } from "@/features/series/parts";
import { CAPTION_MAX, HASHTAGS_MAX, parseHashtag, SUMMARY_MAX } from "./script";

interface PublicationEditorProps {
  publication: Publication;
  /** The one-sentence summary of the episode (the memory of the series, FR-010a). */
  summary: string;
  onCaption: (caption: string) => void;
  onHashtags: (hashtags: string[]) => void;
  onSummary: (summary: string) => void;
}

/**
 * The text that goes with the video on TikTok (FR-010): the caption, the hashtags, and the
 * one-sentence summary that the next scripts of the series are told about (FR-010a).
 */
export function PublicationEditor({
  publication,
  summary,
  onCaption,
  onHashtags,
  onSummary,
}: PublicationEditorProps) {
  const { t } = useTranslation();
  const ids = { summary: useId(), caption: useId(), hashtag: useId() };
  const [typed, setTyped] = useState("");
  const [invalid, setInvalid] = useState(false);
  const hashtags = publication.hashtags ?? [];
  const full = hashtags.length >= HASHTAGS_MAX;

  function add() {
    const parsed = parseHashtag(typed);
    if ("error" in parsed) {
      setInvalid(parsed.error === "invalid");
      return;
    }
    setInvalid(false);
    setTyped("");
    const exists = hashtags.some((tag) => tag.toLowerCase() === parsed.tag.toLowerCase());
    if (!exists) onHashtags([...hashtags, parsed.tag]);
  }

  function onKeyDown(event: KeyboardEvent<HTMLInputElement>) {
    if (event.key === "Enter" || event.key === ",") {
      event.preventDefault();
      add();
    }
  }

  return (
    <Section title={t("episode.publication.title")} description={t("episode.publication.intro")}>
      <Field
        label={t("episode.publication.summary")}
        htmlFor={ids.summary}
        hint={t("episode.publication.summaryHint")}
      >
        <Textarea
          id={ids.summary}
          value={summary}
          rows={2}
          onChange={(event) => onSummary(event.target.value)}
        />
        <CharCount value={summary} max={SUMMARY_MAX} />
      </Field>

      <Field label={t("episode.publication.caption")} htmlFor={ids.caption}>
        <Textarea
          id={ids.caption}
          value={publication.caption ?? ""}
          rows={3}
          onChange={(event) => onCaption(event.target.value)}
        />
        <CharCount value={publication.caption ?? ""} max={CAPTION_MAX} />
      </Field>

      <Field
        label={t("episode.publication.hashtags")}
        htmlFor={ids.hashtag}
        hint={invalid ? undefined : t("episode.publication.hashtagHint")}
      >
        {hashtags.length > 0 ? (
          <ul className="flex flex-wrap gap-1.5">
            {hashtags.map((tag) => (
              <li key={tag}>
                <Badge variant="secondary" className="h-6 gap-1 pr-1">
                  {tag}
                  <button
                    type="button"
                    aria-label={t("episode.publication.removeHashtag", { tag })}
                    onClick={() => onHashtags(hashtags.filter((other) => other !== tag))}
                    className="rounded-full p-0.5 hover:bg-foreground/10 focus-visible:outline-2 focus-visible:outline-ring"
                  >
                    <X aria-hidden="true" />
                  </button>
                </Badge>
              </li>
            ))}
          </ul>
        ) : null}
        <Input
          id={ids.hashtag}
          value={typed}
          disabled={full}
          aria-label={t("episode.publication.addHashtag")}
          aria-invalid={invalid}
          placeholder={t("episode.publication.hashtagPlaceholder")}
          autoComplete="off"
          className="max-w-xs"
          onChange={(event) => {
            setTyped(event.target.value);
            setInvalid(false);
          }}
          onKeyDown={onKeyDown}
        />
        {invalid ? (
          <p className="text-xs text-destructive">{t("episode.publication.hashtagInvalid")}</p>
        ) : null}
        <span className="text-xs tabular-nums text-muted-foreground">
          {hashtags.length} / {HASHTAGS_MAX}
        </span>
      </Field>

      <p className="text-xs text-muted-foreground">{t("episode.publication.aiLabel")}</p>
    </Section>
  );
}
