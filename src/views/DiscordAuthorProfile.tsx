import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { motion, useIsPresent, useReducedMotion } from "motion/react";
import { api } from "../api";
import { DiscordAvatar, DiscordIcon } from "../components/DiscordParts";
import { useHints } from "../components/Hints";
import { SetupAction } from "../components/SetupAction";
import type { DiscordStatus } from "../discord";
import { discordApi, discordErrorCode, discordErrorText } from "../discordData";
import { t } from "../i18n";
import { useInput } from "../input";
import { toast } from "../store";
import "./discord-author.css";

type Profile = {
  id: string; name: string; username: string; avatar?: string; banner?: string; color?: string;
  status?: DiscordStatus; customStatus?: string; about?: string;
  relationship: "none" | "friend" | "pending" | "incoming" | "blocked" | "self" | "bot" | "unknown";
};
export type AuthorTarget = {
  host: HTMLElement; account?: string; guild: string; channel: string; message: string;
  id: string; name: string; avatar?: string;
};

function biography(text: string) {
  return text.split(/(https?:\/\/[^\s<>"\u0000-\u001f]+)/ig).map((part, i) => {
    if (i % 2 === 0) return part;
    const label = part.replace(/[.,;!?)\]]+$/, "");
    const url = URL.parse(label);
    if (!url || url.username || url.password || !["http:", "https:"].includes(url.protocol)) return part;
    return <span key={i}><button type="button" className="dc-author-link"
      onClick={() => void api.openUrl(url.href).catch(() => toast(t("Could not open link"), "warn"))}>{label}</button>{part.slice(label.length)}</span>;
  });
}

export function DiscordAuthorProfile({ target, priority, close, openDm }: {
  target: AuthorTarget; priority: number; close: () => void; openDm: (id: string) => void;
}) {
  const panel = useRef<HTMLDivElement>(null);
  const present = useIsPresent();
  const reduced = useReducedMotion();
  const [profile, setProfile] = useState<Profile>();
  const [error, setError] = useState("");
  const [attempt, retry] = useState(0);
  const [busy, setBusy] = useState<"friend" | "dm">();
  const pending = useRef(false);
  const alive = useRef(false);
  const { guild, channel, message, id, host } = target;
  useLayoutEffect(() => {
    alive.current = present;
    return () => { alive.current = false; };
  }, [present]);
  useEffect(() => {
    if (!present) return;
    let live = true;
    void discordApi<Profile>("author-profile", { guild, channel, message }).then(result => {
      if (!live) return;
      if (result?.id !== id) { setError("Profile unavailable"); return; }
      setProfile(result);
    }).catch(() => { if (live) setError("Profile unavailable"); });
    return () => { live = false; };
  }, [guild, channel, message, id, attempt, present]);

  async function act(kind: "friend" | "dm") {
    if (!profile || !alive.current || pending.current) return;
    pending.current = true;
    setBusy(kind);
    try {
      const args = { guild, channel, message };
      if (kind === "friend") {
        const result = await discordApi<Pick<Profile, "relationship">>("author-friend", args);
        if (!["friend", "pending"].includes(result?.relationship)) throw new Error();
        if (alive.current) setProfile({ ...profile, relationship: result.relationship });
      } else {
        const result = await discordApi<{ channel: string }>("author-dm", args);
        if (!/^\d{16,20}$/.test(result?.channel)) throw new Error();
        if (alive.current) openDm(result.channel);
      }
    } catch (reason) {
      if (alive.current) {
        const code = discordErrorCode(reason);
        toast(t(code !== "failed" ? discordErrorText(code)
          : kind === "dm" ? "Discord did not open the conversation" : "Friend request not confirmed"), "warn");
      }
    } finally {
      pending.current = false;
      if (alive.current) setBusy(undefined);
    }
  }

  const controls = () => Array.from(panel.current?.querySelectorAll<HTMLButtonElement>("button") ?? []);
  const focus = (button?: HTMLButtonElement) => {
    const node = button ?? panel.current;
    node?.focus({ preventScroll: true });
    if (button) button.scrollIntoView({ block: "nearest", inline: "nearest" });
  };
  useLayoutEffect(() => {
    const el = panel.current;
    if (present && el && (el.ownerDocument.activeElement === el || !el.contains(el.ownerDocument.activeElement)))
      focus(el.querySelector<HTMLButtonElement>('[data-dc-key="author:dm"]') ?? controls()[0]);
  }, [present, profile, error]);

  useInput(action => {
    const el = panel.current;
    if (!el) return "silent";
    if (action === "b") { close(); return; }
    const buttons = controls(), index = buttons.findIndex(b => b === el.ownerDocument.activeElement);
    if (action === "a") { buttons[index]?.click(); return "silent"; }
    if (action === "up" || action === "down" || action === "left" || action === "right") {
      const step = action === "up" || action === "left" ? -1 : 1;
      const next = index < 0 ? buttons[0] : buttons[index + step];
      if (next) focus(next);
      else if (action === "up" || action === "down")
        el.scrollBy({ top: step * el.clientHeight * .55, behavior: reduced ? "instant" : "smooth" });
      return;
    }
    return "silent";
  }, priority + 1, present);


  const name = profile?.name || target.name;
  const status = profile?.status;
  const label = status === "dnd" ? "Do Not Disturb" : status === "idle" ? "Idle" : status === "online" ? "Online" : "Offline";
  const relation = profile?.relationship;
  const canChat = relation && !["blocked", "self", "bot", "unknown"].includes(relation);
  const about = profile?.about && biography(profile.about);
  useHints(canChat || error || about && about.some(node => typeof node !== "string") ? [["a", "Select"], ["b", "Close"]] : [["b", "Close"]], priority + 1, present);
  const color = /^#[\da-f]{6}$/i.test(profile?.color ?? "") ? profile?.color : undefined;
  return createPortal(<motion.div className="dc-author-overlay" inert={!present}
    onClick={event => { if (event.target === event.currentTarget) close(); }}
    onContextMenu={event => { event.preventDefault(); event.stopPropagation(); close(); }}
    initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={{ duration: reduced ? 0 : .16 }}>
    <motion.div ref={panel} tabIndex={-1} role="dialog" aria-modal="true" aria-label={name} className="dc-author-profile"
      initial={{ y: reduced ? 0 : 14 }} animate={{ y: 0 }} exit={{ y: reduced ? 0 : 8 }}
      transition={{ duration: reduced ? 0 : .2, ease: [.22, .76, .23, 1] }}>
      <div className="dc-author-banner" style={{ backgroundColor: color }}>
        {profile?.banner && <img src={profile.banner} alt="" onError={event => { event.currentTarget.hidden = true; }} />}
      </div>
      <div className="dc-author-body">
        <div className="dc-author-portrait">
          <DiscordAvatar size="xl" name={name} src={profile?.avatar || target.avatar} status={status} />
          {profile?.customStatus && <span className="dc-author-note">{profile.customStatus}</span>}
        </div>
        <h2>{name}</h2>
        <div className="dc-author-meta">
          {profile?.username && <span>{profile.username}</span>}
          {status && <span>{t(label)}</span>}
        </div>
        {!profile && !error && <div className="dc-author-wait" role="status">{t("Loading")}</div>}
        {error && <div className="dc-author-actions"><span>{t(error)}</span>
          <SetupAction compact onClick={() => { setError(""); retry(n => n + 1); }}>{t("Try again")}</SetupAction></div>}
        {canChat && <div className="dc-author-actions" aria-busy={!!busy}>
          {relation === "none" && <SetupAction compact data-dc-key="author:friend" aria-disabled={!!busy} onClick={() => void act("friend")}>
            <DiscordIcon name="user-add" />{t("Add friend")}
          </SetupAction>}
          {relation === "pending" && <span role="status">{t("Friend request sent")}</span>}
          <SetupAction compact data-dc-key="author:dm" aria-label={t("Message")} aria-disabled={!!busy} onClick={() => void act("dm")}>
            <DiscordIcon name="message" />{relation !== "none" && t("Message")}
          </SetupAction>
        </div>}
        {about && <div className="dc-author-about">{about}</div>}
      </div>
    </motion.div>
  </motion.div>, host);
}

