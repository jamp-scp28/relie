export type ReplyOption = {
  key: string;
  label: string;
};

/** Strip fenced code blocks and URLs so `?` in code or query strings doesn't count as a question to the user. */
function stripCodeAndUrls(text: string): string {
  return text
    .replace(/```[\s\S]*?```/g, ' ')
    .replace(/`[^`\n]+`/g, ' ')
    .replace(/https?:\/\/\S+/gi, ' ');
}

/** True when prose asks a question or explicitly prompts the user to pick/reply. */
function hasQuestionOrPrompt(text: string): boolean {
  const prose = stripCodeAndUrls(text).trim();
  if (!prose) return false;
  if (/\?(?:\s|$|["'”’)])/.test(prose)) return true;
  return /\b(waiting for (?:your )?(?:reply|orders|input|confirmation|answer)|let me know|which (?:option|one|approach|kind)|what (?:kind|would you like)|how would you like|please (?:confirm|choose|pick|clarify))\b/i.test(
    prose
  );
}

/**
 * Extracts explicit choice options from an agent's reply (e.g. `[1] ...`, `- [2] ...`, `[A] ...`,
 * or `1. ...` when the reply also asks a question) so the user can answer with one tap.
 */
export function extractReplyOptions(text?: string | null): ReplyOption[] {
  if (!text) return [];
  const cleaned = text.replace(/```[\s\S]*?```/g, '');
  const bracketed: ReplyOption[] = [];
  const numbered: ReplyOption[] = [];

  for (const rawLine of cleaned.split(/\r?\n/)) {
    const line = rawLine.trim();
    if (!line) continue;

    // Matches `- [1] Option text`, `* [A] Option text`, `[1] Option text`
    const b = line.match(/^(?:[-*•]\s*)?\[([A-Za-z0-9]{1,2})\]\s+(.+)$/);
    if (b) {
      const label = b[2].replace(/\s+$/, '');
      if (label.length > 0 && !/^(immediate|next|verify|optional|done|gate|review|follow-up)$/i.test(b[1])) {
        bracketed.push({ key: b[1], label });
        continue;
      }
    }

    // Matches `1. Option text`, `1) Option text`, `A) Option text`
    const n = line.match(/^(?:[-*•]\s*)?(\d+|[A-C])[.)]\s+(.+)$/);
    if (n) {
      const label = n[2].replace(/\s+$/, '');
      if (label.length > 0 && label.length <= 160) {
        numbered.push({ key: n[1], label });
      }
    }
  }

  if (bracketed.length >= 2 && bracketed.length <= 6) return bracketed;
  if (numbered.length >= 2 && numbered.length <= 6 && hasQuestionOrPrompt(cleaned)) {
    return numbered;
  }
  return [];
}

/**
 * True when an idle agent reply is asking the user a question or presenting choices
 * rather than simply reporting completed work.
 */
export function replyNeedsInput(text?: string | null): boolean {
  if (!text || !text.trim()) return false;
  if (extractReplyOptions(text).length >= 2) return true;
  return hasQuestionOrPrompt(text);
}
