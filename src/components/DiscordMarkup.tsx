import type { ReactNode } from "react";
import type { DiscordRefs } from "../discord";
import { locale, t } from "../i18n";

/* Discord's message markup drawn in Aster: mentions of people, roles and channels with their names, server
   emoji as pictures, timestamps in the player's language, masked and bare links, and the common markdown
   (bold, italic, underline, strike, spoilers, inline code, code blocks, quotes, headings, small text, lists).
   Links are drawn as links but stay text: the pad reaches the message, not each link inside it. */

const INLINE = new RegExp([
  "(?<ticks>`+)(?<code>[^`][\\s\\S]*?)\\k<ticks>",
  "\\*\\*(?<bold>[\\s\\S]+?)\\*\\*",
  "__(?<under>[\\s\\S]+?)__",
  "\\*(?<em>[^*\\s](?:[\\s\\S]*?[^*\\s])?)\\*(?!\\*)",
  "(?<![\\w])_(?<em2>[^_\\s](?:[\\s\\S]*?[^_\\s])?)_(?![\\w])",
  "~~(?<strike>[\\s\\S]+?)~~",
  "\\|\\|(?<spoiler>[\\s\\S]+?)\\|\\|",
  "<@!?(?<user>\\d{16,20})>",
  "<@&(?<role>\\d{16,20})>",
  "<#(?<channel>\\d{16,20})>",
  "<(?<animated>a?):(?<emoji>[\\w~]{1,32}):(?<emojiId>\\d{16,20})>",
  "<t:(?<stamp>-?\\d{1,13})(?::(?<style>[tTdDfFR]))?>",
  "@(?<everyone>everyone|here)\\b",
  "\\[(?<label>[^\\]\\n]{1,200})\\]\\(<?(?<href>https?:\\/\\/[^\\s)>]+)>?\\)",
  "<?(?<url>https?:\\/\\/[^\\s<>]*[^\\s<>.,:;\"')\\]!?])>?",
].join("|"), "g");

function timestamp(seconds: number, style = "f") {
  const date = new Date(seconds * 1000);
  if (Number.isNaN(date.getTime())) return "";
  const language = locale();
  if (style === "R") {
    const diff = (date.getTime() - Date.now()) / 1000;
    const units: [Intl.RelativeTimeFormatUnit, number][] = [["year", 31_536_000], ["month", 2_592_000], ["day", 86_400], ["hour", 3600], ["minute", 60], ["second", 1]];
    const [unit, size] = units.find(([, span]) => Math.abs(diff) >= span) ?? ["second", 1];
    return new Intl.RelativeTimeFormat(language, { numeric: "auto" }).format(Math.round(diff / size), unit);
  }
  const options: Record<string, Intl.DateTimeFormatOptions> = {
    t: { hour: "2-digit", minute: "2-digit" }, T: { hour: "2-digit", minute: "2-digit", second: "2-digit" },
    d: { day: "2-digit", month: "2-digit", year: "numeric" }, D: { day: "numeric", month: "long", year: "numeric" },
    f: { day: "numeric", month: "long", year: "numeric", hour: "2-digit", minute: "2-digit" },
    F: { weekday: "long", day: "numeric", month: "long", year: "numeric", hour: "2-digit", minute: "2-digit" },
  };
  return date.toLocaleString(language, options[style] ?? options.f);
}

function inline(text: string, refs: DiscordRefs | undefined, key: string): ReactNode[] {
  const out: ReactNode[] = [];
  let last = 0, index = 0;
  for (const match of text.matchAll(INLINE)) {
    const at = match.index ?? 0;
    if (at > last) out.push(text.slice(last, at));
    last = at + match[0].length;
    const g = match.groups ?? {};
    const k = key + ":" + index++;
    if (g.code !== undefined) out.push(<code key={k} className="dc-md-code">{g.code}</code>);
    else if (g.bold !== undefined) out.push(<strong key={k}>{inline(g.bold, refs, k)}</strong>);
    else if (g.under !== undefined) out.push(<u key={k}>{inline(g.under, refs, k)}</u>);
    else if (g.em !== undefined || g.em2 !== undefined) out.push(<em key={k}>{inline(g.em ?? g.em2, refs, k)}</em>);
    else if (g.strike !== undefined) out.push(<s key={k}>{inline(g.strike, refs, k)}</s>);
    else if (g.spoiler !== undefined) out.push(<span key={k} className="dc-spoiler" title={t("Spoiler")}>{inline(g.spoiler, refs, k)}</span>);
    else if (g.user) out.push(<span key={k} className="dc-ping">@{refs?.users?.[g.user] ?? t("unknown user")}</span>);
    else if (g.role) {
      const role = refs?.roles?.[g.role];
      out.push(<span key={k} className="dc-ping is-role" style={role?.color ? { "--dc-role": role.color } as React.CSSProperties : undefined}>@{role?.name ?? t("unknown role")}</span>);
    }
    else if (g.channel) out.push(<span key={k} className="dc-ping is-channel">#{refs?.channels?.[g.channel] ?? t("unknown channel")}</span>);
    else if (g.emojiId) out.push(<img key={k} className="dc-emoji-inline" alt={":" + g.emoji + ":"} title={":" + g.emoji + ":"} draggable={false}
      src={`https://cdn.discordapp.com/emojis/${g.emojiId}.${g.animated ? "gif" : "webp"}?size=48`}
      onError={(event) => { event.currentTarget.replaceWith(document.createTextNode(":" + g.emoji + ":")); }} />);
    else if (g.stamp) out.push(<time key={k} className="dc-md-time" dateTime={new Date(Number(g.stamp) * 1000).toISOString()}>{timestamp(Number(g.stamp), g.style)}</time>);
    else if (g.everyone) out.push(<span key={k} className="dc-ping">@{g.everyone}</span>);
    else if (g.href) out.push(<span key={k} className="dc-link" title={g.href}>{inline(g.label, refs, k)}</span>);
    else if (g.url) out.push(<span key={k} className="dc-link">{g.url}</span>);
    else out.push(match[0]);
  }
  if (last < text.length) out.push(text.slice(last));
  return out;
}

/** Lines: quotes, headings, small text and lists; the rest stays as written, line breaks included. */
function lines(text: string, refs: DiscordRefs | undefined, key: string): ReactNode[] {
  const out: ReactNode[] = [];
  const rows = text.split("\n");
  let quote: string[] = [];
  let plain: string[] = [];
  const flushPlain = () => { if (plain.length) { out.push(<span key={key + ":p" + out.length}>{inline(plain.join("\n"), refs, key + ":p" + out.length)}</span>); plain = []; } };
  const flushQuote = () => {
    if (!quote.length) return;
    out.push(<span key={key + ":q" + out.length} className="dc-md-quote">{lines(quote.join("\n"), refs, key + ":q" + out.length)}</span>);
    quote = [];
  };
  for (const row of rows) {
    const quoted = /^>>?>? ?(.*)$/.exec(row);
    if (quoted && row.startsWith(">")) { flushPlain(); quote.push(quoted[1]); continue; }
    flushQuote();
    const heading = /^(#{1,3}) (.+)$/.exec(row);
    const small = /^-# (.+)$/.exec(row);
    const bullet = /^(\s*)[-*] (.+)$/.exec(row);
    if (heading) { flushPlain(); out.push(<span key={key + ":h" + out.length} className={"dc-md-heading is-h" + heading[1].length}>{inline(heading[2], refs, key + ":h" + out.length)}</span>); }
    else if (small) { flushPlain(); out.push(<span key={key + ":s" + out.length} className="dc-md-small">{inline(small[1], refs, key + ":s" + out.length)}</span>); }
    else if (bullet) { flushPlain(); out.push(<span key={key + ":l" + out.length} className="dc-md-item" style={{ paddingInlineStart: (1 + Math.min(3, bullet[1].length / 2)) + "em" }}>{inline(bullet[2], refs, key + ":l" + out.length)}</span>); }
    else plain.push(row);
  }
  flushPlain();
  flushQuote();
  return out;
}

export function DiscordMarkup({ text, refs }: { text: string; refs?: DiscordRefs }) {
  const out: ReactNode[] = [];
  let last = 0, index = 0;
  for (const match of text.matchAll(/```(?:([\w+#-]{1,20})\n)?([\s\S]*?)```/g)) {
    const at = match.index ?? 0;
    if (at > last) out.push(...lines(text.slice(last, at).replace(/\n$/, ""), refs, "b" + index));
    out.push(<code key={"c" + index} className="dc-md-block">{match[2].replace(/\n$/, "")}</code>);
    last = at + match[0].length;
    if (text[last] === "\n") last++;
    index++;
  }
  if (last < text.length) out.push(...lines(text.slice(last), refs, "e" + index));
  return <>{out}</>;
}

/** The text of a message without its markup, for labels and quotes. */
export function discordPlainText(text: string, refs?: DiscordRefs) {
  return text.replace(/<@!?(\d{16,20})>/g, (_, id) => "@" + (refs?.users?.[id] ?? t("unknown user")))
    .replace(/<@&(\d{16,20})>/g, (_, id) => "@" + (refs?.roles?.[id]?.name ?? t("unknown role")))
    .replace(/<#(\d{16,20})>/g, (_, id) => "#" + (refs?.channels?.[id] ?? t("unknown channel")))
    .replace(/<a?:([\w~]{1,32}):\d{16,20}>/g, ":$1:")
    .replace(/<t:(-?\d{1,13})(?::([tTdDfFR]))?>/g, (_, stamp, style) => timestamp(Number(stamp), style))
    .replace(/\[([^\]\n]{1,200})\]\(<?https?:\/\/[^\s)>]+>?\)/g, "$1")
    .replace(/```(?:[\w+#-]{1,20}\n)?|\*\*|__|~~|\|\||`/g, "")
    .replace(/^(?:>{1,3} |#{1,3} |-# )/gm, "");
}
