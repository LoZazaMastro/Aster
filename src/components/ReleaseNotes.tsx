import { Fragment, type ReactNode } from "react";
import { Lexer, type Token, type Tokens } from "marked";

/* A release's notes as GitHub shows them, drawn with React elements only: the Markdown is parsed (GitHub
   flavour: tables, task lists, strikethrough) and every piece becomes text or a plain element. Raw HTML in the
   notes is shown as its text, links as text that can't be followed, so nothing in a release can run or take
   the focus. */

const decoder = typeof DOMParser === "undefined" ? null : new DOMParser();
/** «&amp;», «&#8217;» and the like as the characters they stand for. */
function decode(text: string) {
  if (!text.includes("&") || !decoder) return text;
  return decoder.parseFromString(`<!doctype html><body>${text.replace(/</g, "&lt;")}`, "text/html").body.textContent ?? text;
}

function stripTags(html: string) {
  return decode(html.replace(/<br\s*\/?>/gi, "\n").replace(/<[^>]*>/g, ""));
}

function inline(tokens: readonly Token[] | undefined, key = ""): ReactNode[] {
  return (tokens ?? []).map((token, index) => {
    const id = `${key}${index}`;
    switch (token.type) {
      case "strong": return <strong key={id}>{inline((token as Tokens.Strong).tokens, id + ".")}</strong>;
      case "em": return <em key={id}>{inline((token as Tokens.Em).tokens, id + ".")}</em>;
      case "del": return <del key={id}>{inline((token as Tokens.Del).tokens, id + ".")}</del>;
      case "codespan": return <code key={id}>{decode((token as Tokens.Codespan).text)}</code>;
      case "br": return <br key={id} />;
      case "link": return <span key={id} className="release-notes-link">{inline((token as Tokens.Link).tokens, id + ".")}</span>;
      case "image": return <span key={id} className="release-notes-link">{decode((token as Tokens.Image).text)}</span>;
      case "html": return <Fragment key={id}>{stripTags((token as Tokens.HTML).text)}</Fragment>;
      case "escape": return <Fragment key={id}>{(token as Tokens.Escape).text}</Fragment>;
      case "text": {
        const text = token as Tokens.Text;
        return <Fragment key={id}>{text.tokens?.length ? inline(text.tokens, id + ".") : decode(text.text)}</Fragment>;
      }
      default: return <Fragment key={id}>{"text" in token && typeof token.text === "string" ? decode(token.text) : ""}</Fragment>;
    }
  });
}

function blocks(tokens: readonly Token[], key = ""): ReactNode[] {
  return tokens.map((token, index) => {
    const id = `${key}${index}`;
    switch (token.type) {
      case "space": case "def": return null;
      case "heading": {
        const heading = token as Tokens.Heading;
        const Tag = heading.depth <= 2 ? "h3" : "h4";
        return <Tag key={id}>{inline(heading.tokens, id + ".")}</Tag>;
      }
      case "paragraph": return <p key={id}>{inline((token as Tokens.Paragraph).tokens, id + ".")}</p>;
      case "text": {
        const text = token as Tokens.Text;
        return <p key={id}>{text.tokens?.length ? inline(text.tokens, id + ".") : decode(text.text)}</p>;
      }
      case "hr": return <hr key={id} />;
      case "code": return <pre key={id}><code>{(token as Tokens.Code).text}</code></pre>;
      case "blockquote": return <blockquote key={id}>{blocks((token as Tokens.Blockquote).tokens, id + ".")}</blockquote>;
      case "list": {
        const list = token as Tokens.List;
        const items = list.items.map((item, at) => <li key={at} className={item.task ? "is-task" : undefined}>
          {item.task && <span className={`release-notes-tick${item.checked ? " is-on" : ""}`} aria-hidden="true" />}
          {/* A tight list item holds text tokens: shown inline, without paragraph spacing. */}
          {list.loose ? blocks(item.tokens.filter((part) => part.type !== "checkbox"), `${id}.${at}.`)
            : item.tokens.filter((part) => part.type !== "checkbox").map((part, n) => part.type === "text"
              ? <Fragment key={n}>{(part as Tokens.Text).tokens?.length ? inline((part as Tokens.Text).tokens, `${id}.${at}.${n}.`) : decode((part as Tokens.Text).text)}</Fragment>
              : blocks([part], `${id}.${at}.${n}.`))}
        </li>);
        return list.ordered
          ? <ol key={id} start={typeof list.start === "number" && list.start !== 1 ? list.start : undefined}>{items}</ol>
          : <ul key={id}>{items}</ul>;
      }
      case "table": {
        const table = token as Tokens.Table;
        const align = (at: number) => table.align[at] ?? undefined;
        return <div key={id} className="release-notes-table"><table>
          <thead><tr>{table.header.map((cell, at) => <th key={at} style={{ textAlign: align(at) }}>{inline(cell.tokens, `${id}.h${at}.`)}</th>)}</tr></thead>
          <tbody>{table.rows.map((row, r) => <tr key={r}>{row.map((cell, at) =>
            <td key={at} style={{ textAlign: align(at) }}>{inline(cell.tokens, `${id}.${r}.${at}.`)}</td>)}</tr>)}</tbody>
        </table></div>;
      }
      case "html": {
        const text = stripTags((token as Tokens.HTML).text).trim();
        return text ? <p key={id}>{text}</p> : null;
      }
      default: return null;
    }
  });
}

export function releaseNotesTokens(markdown: string) {
  return Lexer.lex(markdown.replace(/\r\n?/g, "\n"), { gfm: true });
}

export function ReleaseNotes({ markdown }: { markdown: string }) {
  return <div className="release-notes-body">{blocks(releaseNotesTokens(markdown))}</div>;
}
