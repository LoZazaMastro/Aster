import { useEffect, useRef, useState, type MutableRefObject, type RefObject } from "react";
import { discordNotifySettings, discordSettings, changeDiscordStatus, setDiscordNotify, type DiscordNotifySettings } from "../discord";
import { discordCached, discordVoiceVolume, keys, type DiscordVoiceState } from "../discordData";
import { notify } from "../notifications";
import { useStore } from "../store";
import type { DiscordStatus, DiscordWidgetState, VoiceControl } from "../discord";
import { DiscordAvatar as Avatar, DiscordIcon as Icon, type DiscordIconName } from "../components/DiscordParts";
import { PanelRowButton } from "../components/PanelList";
import { PreferenceDropdown } from "../components/PreferenceDropdown";
import { VolumeSlider } from "../components/VolumeSlider";
import { SettingsContext } from "../components/SettingsContext";
import { SetupScroll } from "../components/SetupScroll";
import { AsterState, ToggleMark } from "../design";
import { useDeviceControls } from "../useDeviceControls";
import { t } from "../i18n";
import { toast } from "../store";
import "./aster-settings.css";

/* Discord's user settings in Aster: only what works from the pad and is worth changing on the couch.
   «My account» is drawn from Discord's own account panel; «Voice» works the microphone and the
   headphones of Discord's panel and the Windows devices Discord's page uses (it follows the Windows
   defaults); «Aster notifications» are Aster's own. Discord's other pages (appearance, keybinds…) are not
   brought in: they are made for a mouse, and many cannot be read from the hidden page at all. */

export type SettingsPageId = "account" | "voice" | "aster";
export const SETTINGS_PAGES: readonly [SettingsPageId, string, DiscordIconName][] = [
  ["account", "My account", "user"], ["voice", "Voice", "headphones"], ["aster", "Aster notifications", "bell"],
];
type Presence = "online" | "idle" | "dnd" | "invisible";
const PRESENCES: readonly [Presence, string][] = [["online", "Online"], ["idle", "Idle"], ["dnd", "Do Not Disturb"], ["invisible", "Invisible"]];
const presenceOf = (status?: DiscordStatus): Presence => status === "offline" ? "invisible" : status ?? "online";
export const presenceLabel = (status?: DiscordStatus) => PRESENCES.find(([id]) => id === presenceOf(status))![1];

/** The dropdown open in the page, worked by the tab's pad handler. */
export type SettingsDropdown = { open: boolean; move: (step: -1 | 1) => void; choose: () => void; close: () => void };

type Props = {
  active: boolean; state: DiscordWidgetState | null; page: SettingsPageId; setPage: (page: SettingsPageId) => void;
  voice: (id: VoiceControl) => void; focusLater: (col: string, key?: string) => void;
  dropdownRef: MutableRefObject<SettingsDropdown | null>; adjustRef: MutableRefObject<((key: string, step: -1 | 1) => boolean) | null>;
  prompt: (title: string, initial: string, done: (value: string) => void) => void; popupHost: RefObject<HTMLElement | null>;
};
type Choice = { id: string; label: string; icon: string; leading: DiscordIconName; options: string[]; value: number; help: string; pick: (index: number) => void };

// DiscordTab already follows useDiscordVoiceRead. Keep its one poll, and serialize only the
// writes for each control. Never replay a queued adjustment on a new call or a Windows endpoint.
function useCallLevel(call: DiscordVoiceState | undefined, direction: "input" | "output") {
  const raw = direction === "input" ? call?.inputVolume : call?.outputVolume;
  const channel = call?.channelId;
  const level = raw != null && Number.isFinite(raw) && raw >= 0 && raw <= 100 ? Math.round(raw) : null;
  const writing = useRef<{ channel: string; value: number } | null>(null);
  const [preview, setPreview] = useState<{ channel: string; value: number } | null>(null);
  const available = !!channel && level != null;
  useEffect(() => {
    setPreview(null);
    return () => { writing.current = null; };
  }, [channel, available]);
  function set(value: number, relative = false) {
    if (!channel || level == null || discordCached<DiscordVoiceState>(keys.voice())?.channelId !== channel) return;
    const pending = writing.current?.channel === channel ? writing.current : null;
    const from = pending?.value ?? level;
    const to = Math.max(0, Math.min(100, Math.round(relative ? from + value : value)));
    if (to === from) return;
    setPreview({ channel, value: to });
    if (pending) { pending.value = to; return; }
    const work = { channel, value: to };
    writing.current = work;
    void (async () => {
      while (writing.current === work && discordCached<DiscordVoiceState>(keys.voice())?.channelId === work.channel) {
        const requested = work.value;
        const ok = await discordVoiceVolume(work.channel, direction, requested).catch(() => false);
        if (writing.current !== work) return;
        if (work.value !== requested) continue;
        if (!ok) toast(t("Discord did not answer"), "warn");
        break;
      }
      if (writing.current === work) { writing.current = null; setPreview(null); }
    })();
  }
  return { level: available && preview?.channel === channel ? preview.value : level, set };
}

export function DiscordSettings({ active, state, page, setPage, voice, focusLater, dropdownRef, adjustRef, prompt, popupHost }: Props) {
  const notifySaved = useStore((store) => store.settings?.aster?.discordNotify);
  const notifyNow = { ...discordNotifySettings(), ...notifySaved } as DiscordNotifySettings;
  const devices = useDeviceControls(active && page === "voice");
  const [loggingOut, setLoggingOut] = useState(0);
  const [dropdown, setDropdown] = useState<{ id: string; focus: number } | null>(null);
  const [context, setContext] = useState<{ id: string; label: string; description?: string; icon?: string } | null>(null);
  useEffect(() => { setDropdown(null); setContext(null); }, [active, page]);

  // ---- Choices: presence, devices and Aster's notifications open a list of options ----
  const presenceNow = presenceOf(state?.accountStatus);
  const audio = devices.audio;
  const inputs = audio?.inputs ?? [], outputs = audio?.outputs ?? [];
  const choices: Record<string, Choice> = {
    presence: { id: "presence", label: t("Status"), icon: "activity", leading: "smile", options: PRESENCES.map(([, label]) => t(label)),
      value: PRESENCES.findIndex(([value]) => value === presenceNow), help: t("Choose how friends see you: online, idle, do not disturb or invisible."),
      pick: (index) => {
        const [value] = PRESENCES[index];
        void changeDiscordStatus("presence", value);
      } },
    input: { id: "input", label: t("Microphone"), icon: "micInput", leading: "mic", options: inputs.map((device) => device.name),
      value: inputs.findIndex((device) => device.id === audio?.currentInput),
      help: t("The microphone Discord uses in Aster. Discord follows the Windows default microphone, so this changes it for Windows too."),
      pick: (index) => { const device = inputs[index]; if (device) devices.selectAudio("input", device.id); } },
    output: { id: "output", label: t("Output device"), icon: "audioOutput", leading: "headphones", options: outputs.map((device) => device.name),
      value: outputs.findIndex((device) => device.id === audio?.currentOutput),
      help: t("Where you hear your friends. Discord follows the Windows default output, so this changes it for Windows too."),
      pick: (index) => { const device = outputs[index]; if (device) devices.selectAudio("output", device.id); } },
    "aster-servers": { id: "aster-servers", label: t("Server messages"), icon: "notifications", leading: "message",
      options: [t("All messages"), t("Only mentions"), t("Nothing")], value: ["all", "mentions", "none"].indexOf(notifyNow.servers),
      help: t("Choose which server messages Aster tells you about: all new messages, only when you are mentioned, or none."),
      pick: (index) => void setDiscordNotify({ servers: (["all", "mentions", "none"] as const)[index] }) },
    "aster-online": { id: "aster-online", label: t("Friends coming online"), icon: "accounts", leading: "users",
      options: [t("All friends"), t("Only pinned friends"), t("Nobody")], value: ["all", "favorites", "none"].indexOf(notifyNow.online),
      help: t("A notification when a friend comes online. Pinned conversations are your favourites."),
      pick: (index) => void setDiscordNotify({ online: (["all", "favorites", "none"] as const)[index] }) },
  };
  function choose(index: number) {
    if (!dropdown) return;
    const choice = choices[dropdown.id];
    setDropdown(null);
    focusLater("pane", "set:" + dropdown.id);
    choice?.pick(index);
  }
  dropdownRef.current = dropdown ? {
    open: true,
    move: (step) => setDropdown((current) => current && { ...current, focus: Math.max(0, Math.min((choices[current.id]?.options.length ?? 1) - 1, current.focus + step)) }),
    choose: () => choose(dropdown.focus),
    close: () => { setDropdown(null); focusLater("pane", "set:" + dropdown.id); },
  } : null;

  // The device and the voice call have independent gains.
  const cached = active && page === "voice" && state?.inCall ? discordCached<DiscordVoiceState>(keys.voice()) : undefined;
  const call = cached?.available && cached.channelId && !cached.connecting ? cached : undefined;
  const input = useCallLevel(call, "input");
  const output = useCallLevel(call, "output");
  const level = audio?.microphone;
  adjustRef.current = (key, step) => {
    if (key === "set:call-input" && input.level != null) { input.set(step, true); return true; }
    if (key === "set:call-output" && output.level != null) { output.set(step, true); return true; }
    if (key !== "set:mic-level" || level == null) return false;
    devices.setLevel("microphone", step, true);
    return true;
  };

  // ---- Rows: every one an Aster settings row, full width, with its icon and its explanation ----
  const leading = (icon: DiscordIconName, off?: boolean) => <span className={"dc-setting-icon" + (off ? " is-off" : "")}><Icon name={icon} /></span>;
  const explain = (id: string, label: string, icon: string, description: string) => () => setContext({ id: "dc-" + id, label, icon, description });
  function choiceRow(choice: Choice) {
    const open = dropdown?.id === choice.id;
    const value = choice.options[choice.value] ?? "—";
    return <div key={choice.id} className="setup-input-row setup-news-region-row dc-setting-row">
      <span className="setup-input-label"><span className="settings-label-with-icon">{leading(choice.leading)}{choice.label}</span></span>
      <PreferenceDropdown id={"dc-" + choice.id} label={choice.label} selected={String(choice.value)}
      options={(open ? choice.options : []).map((label, index) => ({ id: String(index), label }))}
      open={open} focused={false} optionFocus={open ? String(dropdown.focus) : ""} popupHost={popupHost}
      onOpen={() => { if (choice.options.length) setDropdown({ id: choice.id, focus: Math.max(0, choice.value) }); }}
      onFocusOption={(id) => setDropdown((current) => current && { ...current, focus: Number(id) })}
      onSelect={(id) => choose(Number(id))} onDismiss={() => setDropdown(null)}
      trigger={(attributes) => <button {...attributes} type="button" className="prompt-input setup-input setup-news-select"
        data-dc-item data-dc-key={"set:" + choice.id} data-dc-hint="Select" disabled={!choice.options.length}
        aria-label={choice.label + " · " + value} onFocus={explain(choice.id, choice.label, choice.icon, choice.help)}>
        <span>{value}</span><svg viewBox="0 0 20 20" fill="none" stroke="currentColor" strokeWidth="1.7" aria-hidden="true"><path d="m5 7 5 5 5-5" /></svg>
      </button>} />
    </div>;
  }
  function levelRow(id: string, label: string, icon: DiscordIconName, amount: number | null | undefined, set: (value: number) => void, help: string) {
    return <label className="setting dc-setting-row aster-settings-volume">
      <span className="aster-settings-copy">{leading(icon)}<strong>{label}</strong></span>
      <VolumeSlider label={label} value={amount ?? 0} disabled={amount == null} onChange={set}
        data-dc-item data-dc-key={"set:" + id} data-dc-adjust="" data-aster-navigation=""
        onFocus={explain(id, label, icon === "speaker" ? "audioOutput" : "micLevel", help)} />
      <output>{amount == null ? "—" : amount + "%"}</output>
    </label>;
  }
  function switchRow(id: string, label: string, icon: DiscordIconName, on: boolean, run: () => void, helpIcon: string, help: string, offIcon?: DiscordIconName) {
    return <PanelRowButton key={id} className="dc-setting-row" role="switch" aria-checked={on} row={{ label, value: <ToggleMark on={on} /> }}
      leading={leading(!on && offIcon ? offIcon : icon, !on && !!offIcon)} data-dc-item data-dc-key={"set:" + id} data-dc-hint={on ? "Turn off" : "Turn on"}
      onFocus={explain(id, label, helpIcon, help)} onClick={run} />;
  }

  const muted = !!state?.muted || !!state?.deafened;
  const panel = state?.panelControls ?? state?.controls.filter((id) => id !== "leave") ?? [];
  const title = t(SETTINGS_PAGES.find(([id]) => id === page)![1]);
  return <>
    <nav className="dc-col dc-settings-nav" data-dc-col="nav" data-dc-index={0} aria-label={t("User settings")}>
      <h2 className="dc-col-label">{t("User settings")}</h2>
      <SetupScroll label={t("User settings")} frameClassName="is-panel-list dc-scroll-frame" className="dc-scroll dc-settings-list">
        {SETTINGS_PAGES.map(([id, label, icon]) => <PanelRowButton key={id} className="dc-setting-tab" row={{ label: t(label) }}
          leading={leading(icon)} aria-current={page === id || undefined} data-dc-item data-dc-key={"page:" + id} data-dc-hint="Open"
          onFocus={() => { setPage(id); setContext(null); }} onClick={() => { setPage(id); focusLater("pane"); }} />)}
      </SetupScroll>
    </nav>
    <section className="dc-col dc-settings-pane" data-dc-col="pane" data-dc-index={1} aria-label={title}>
      <h2 className="dc-pane-title">{title}</h2>
      <SetupScroll label={title} frameClassName="is-panel-list dc-scroll-frame" className="dc-scroll dc-pane-scroll aster-settings-rows">
        {page === "account" ? <>
          <div className="dc-profile">
            <span className="dc-profile-banner" aria-hidden="true" />
            <span className="dc-profile-who">
              <Avatar name={state?.accountName ?? "Discord"} src={state?.accountAvatar} size="xl" status={presenceNow === "invisible" ? "offline" : presenceNow} />
              <span className="dc-profile-copy"><strong>{state?.accountName ?? "Discord"}</strong>
                <small>{t(presenceLabel(presenceNow === "invisible" ? "offline" : presenceNow))}</small></span>
            </span>
          </div>
          {choiceRow(choices.presence)}
          <PanelRowButton className="dc-setting-row" row={{ label: t("Custom status"), value: (state?.accountNote) || t("None") }}
            leading={leading("edit")} data-dc-item data-dc-key="custom" data-dc-hint="Edit"
            onFocus={explain("custom", t("Custom status"), "language", t("A short line your friends see under your name. Leave it empty to clear it."))}
            onClick={() => prompt(t("Custom status"), state?.accountNote ?? "", (text) => {
              void changeDiscordStatus("custom-status", text);
            })} />
          <PanelRowButton className="dc-setting-row is-danger" row={{ label: t(loggingOut === 1 ? "Press again to log out" : "Log out of Discord") }}
            leading={leading("logout")} data-dc-item data-dc-key="logout" data-dc-hint={loggingOut === 1 ? "Log out" : "Log out of Discord"}
            onFocus={explain("logout", t("Log out of Discord"), "accounts", t("Logs out of Discord in Aster. Sign in again from the Discord section."))}
            onBlur={() => setLoggingOut((step) => step === 1 ? 0 : step)}
            onClick={() => {
              if (loggingOut !== 1) { setLoggingOut(1); return; }
              setLoggingOut(2);
              void discordSettings<boolean>("logout", 8).then((done) => { setLoggingOut(0); if (done !== true) toast(t("Discord did not answer"), "warn"); });
            }} />
        </> : page === "voice" ? <>
          {state?.inCall && <p className="dc-pane-note"><span className="dc-live-dot" aria-hidden="true" />
            {[t("Voice connected"), ...(state.voiceChannel ?? "").split(" / ").filter(Boolean)].join(" · ")}</p>}
          {panel.includes("mic") && switchRow("mic", t("Microphone on"), "mic", !muted, () => voice("mic"), "micInput",
            t("Mutes or unmutes your microphone in Discord, in a call and out of it."), "mic-off")}
          {panel.includes("sound") && switchRow("sound", t("Discord audio"), "headphones", !state?.deafened, () => voice("sound"), "audioOutput",
            t("Turns off everything you hear from Discord (deafen). Turning it back on also turns your microphone back on."), "headphones-off")}
          {!panel.length && <AsterState kind="empty" compact title={t("Discord is still loading")} body={t("Microphone and audio appear here as soon as Discord is ready.")} />}
          {choiceRow(choices.input)}
          {levelRow("mic-level", t("Microphone level") + " · Windows", "signal", level, (value) => devices.setLevel("microphone", value),
            t("How loud your microphone is for Windows and for Discord. Use left and right to adjust it."))}
          {input.level != null && levelRow("call-input", t("Microphone level") + " · Discord", "mic", input.level, input.set,
            t("Adjusts your microphone volume in Discord only."))}
          {choiceRow(choices.output)}
          {output.level != null && levelRow("call-output", t("Call volume"), "speaker", output.level, output.set,
            t("Adjusts the call volume in Discord only."))}
        </> : <>
          <p className="dc-pane-note">{t("Aster tells you about Discord even when the Discord section is closed.")}</p>
          {switchRow("aster-dms", t("Direct messages"), "message", notifyNow.dms, () => void setDiscordNotify({ dms: !notifyNow.dms }), "notifications",
            t("A notification from Aster for every new direct message."))}
          {choiceRow(choices["aster-servers"])}
          {choiceRow(choices["aster-online"])}
          {switchRow("aster-sound", t("Notification sound"), "speaker", notifyNow.sound, () => void setDiscordNotify({ sound: !notifyNow.sound }), "interfaceSounds",
            t("Play a sound with Discord notifications."))}
          {switchRow("aster-game", t("Quiet while playing"), "gamepad", notifyNow.gameQuiet, () => void setDiscordNotify({ gameQuiet: !notifyNow.gameQuiet }), "gamepad",
            t("No Discord notifications while a game is running."))}
          <PanelRowButton className="dc-setting-row" row={{ label: t("Try a notification") }} leading={leading("bell")}
            data-dc-item data-dc-key="aster-try" data-dc-hint="Try"
            onFocus={explain("try", t("Try a notification"), "notifications", t("Shows a sample message and a friend coming online."))}
            onClick={() => {
              notify({ key: "New message from {name}", vars: { name: "Giulia" } }, "info", "discord", false, { icon: state?.accountAvatar ?? null, detail: "Giulia", kind: "message" });
              window.setTimeout(() => notify({ key: "{name} is online", vars: { name: "Marco" } }, "good", "discord", false, { detail: "Marco", kind: "friend" }), 1200);
            }} />
        </>}
      </SetupScroll>
    </section>
    <div className="dc-settings-help">{context && <SettingsContext item={context} />}</div>
  </>;
}
