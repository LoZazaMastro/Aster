import { useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { useIsPresent } from "motion/react";
import { achievementLinks, linkRetroAchievements, RETRO_HOMEPAGE } from "../achievementLinks";
import { api, isTauri } from "../api";
import { errorText, t } from "../i18n";
import { Layer, navigationScrollBehavior, useInput } from "../input";
import { AsterLoader } from "./AsterLoader";
import { useHints, type Hint } from "./Hints";
import { SettingsShortcutIcon } from "./SettingsShortcutIcon";
import { SetupAction } from "./SetupAction";
import { credentialNavigation } from "./credentialNavigation";
import { TextPrompt } from "./TextPrompt";
import "./setup-extras.css";

type Field = "account" | "key" | "password";
const FIELDS: Field[] = ["account", "key", "password"];
const LIMIT: Record<Field, number> = { account: 40, key: 128, password: 256 };

/**
 * Andrea, 11 Dec (E74): RetroAchievements in setup, after Emulation and whether or not games were found. Drawn as
 * the SteamGridDB page: the fields, the row of commands, Continue; Y skips it like every other optional step.
 */
export function SetupRetroAchievements({ onBack, onNext }: { onBack: () => void; onNext: () => void }) {
  const present = useIsPresent();
  const fieldId = useId();
  const [connectedAs, setConnectedAs] = useState("");
  const [values, setValues] = useState<Record<Field, string>>({ account: "", key: "", password: "" });
  const [editing, setEditing] = useState<Field | null>(null);
  const [selection, setSelection] = useState(0);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const working = useRef(false);
  const section = useRef<HTMLElement>(null);
  const restoreFocus = useRef<HTMLElement | null>(null);
  const priority = Layer.setup + 1;
  const active = present && !editing;

  useLayoutEffect(() => {
    if (!active || !restoreFocus.current) return;
    restoreFocus.current.focus({ preventScroll: true });
    restoreFocus.current = null;
  }, [active]);

  useEffect(() => {
    let live = true;
    void achievementLinks().then(status => {
      if (!live) return;
      setConnectedAs(status.retroKeySaved ? status.retroUser : "");
      if (status.retroKeySaved && status.retroUser) setValues(current => current.account ? current : { ...current, account: status.retroUser });
    }, () => {});
    return () => { live = false; };
  }, []);

  async function perform(operation: () => Promise<void>) {
    if (working.current) return;
    working.current = true;
    setError("");
    setBusy(true);
    try { await operation(); }
    catch (reason) { setError(errorText(reason)); }
    finally { working.current = false; setBusy(false); }
  }

  const sameAccount = !!connectedAs && connectedAs.toLowerCase() === values.account.trim().toLowerCase();
  const commands = [
    { id: "open", title: t("Open {site}", { site: "retroachievements.org" }), run: () => {
      setError("");
      void api.openUrl(RETRO_HOMEPAGE).catch(reason => setError(errorText(reason)));
    } },
    { id: "paste", title: t("Paste key"), run: () => void perform(async () => {
      const value = (await api.readClipboard().catch(() => "")).trim();
      if (!value) throw t("The clipboard is empty. Copy the key first.");
      setValues(current => ({ ...current, key: value }));
    }) },
    // Disconnecting lives in Settings only (Andrea, 16 Dec): setup offers to sign in, not to sign out.
  ];
  const firstCommand = FIELDS.length;
  const last = firstCommand + commands.length;
  const position = Math.min(selection, last);

  const finish = () => {
    const { account, key, password } = values;
    const typed = account.trim() !== (connectedAs || "") || key.trim() || password;
    // Nothing new typed: as with every optional step, Continue just goes on.
    if (!typed) return onNext();
    if (!account.trim() || (!key.trim() && !(sameAccount && password))) {
      setError(t("Enter your RetroAchievements username and Web API key"));
      moveFocus(account.trim() ? 1 : 0);
      return;
    }
    if (!isTauri) return onNext();
    void perform(async () => {
      await linkRetroAchievements(account.trim(), key.trim(), password);
      const status = await achievementLinks();
      setConnectedAs(status.retroKeySaved ? status.retroUser : "");
      setValues({ account: status.retroUser, key: "", password: "" });
      onNext();
    });
  };

  const rowMemory = useRef(firstCommand);
  const focusAction = (index: number) => {
    setSelection(index);
    if (index >= firstCommand && index < firstCommand + 2) rowMemory.current = index;
  };
  const moveFocus = (index: number) => {
    focusAction(index);
    const form = section.current;
    const control = form?.querySelectorAll<HTMLElement>("[data-extra-action]")[index];
    if (!control) return;
    if (form?.contains(document.activeElement)) control.focus({ preventScroll: true });
    const reduced = matchMedia("(prefers-reduced-motion: reduce)").matches;
    control.scrollIntoView({ block: "nearest", inline: "nearest", behavior: navigationScrollBehavior(reduced) });
  };
  const select = (index: number) => {
    focusAction(index);
    if (index < firstCommand) {
      const current = document.activeElement;
      const form = section.current;
      if (form?.contains(current)) restoreFocus.current = form.querySelectorAll<HTMLElement>("[data-extra-action]")[index] ?? null;
      return setEditing(FIELDS[index]);
    }
    if (index === last) return finish();
    commands[index - firstCommand]?.run();
  };

  useInput((action) => {
    if (busy) return "silent";
    if (action === "b") return onBack();
    if (action === "y") return onNext();
    if (action === "a") return select(position);
    const next = credentialNavigation(action, position, firstCommand, last, rowMemory.current, true);
    if (typeof next !== "number") return next;
    moveFocus(next);
  }, priority, active);
  const hints: Hint[] = busy ? [] : [["a", position < firstCommand ? "Edit" : "Select"], ["b", "Back"], ["y", "Skip", true]];
  useHints(hints, priority, active);

  const label: Record<Field, string> = {
    account: t("Username"), key: t("Web API key"), password: t("Password for the emulators"),
  };
  const field = (name: Field, index: number) => <div key={name} className="setup-input-row">
    <label className="setup-input-label" htmlFor={`${fieldId}-${name}`}>{label[name]}</label>
    <div className="setup-input-field">
      <span className="setup-input-icon" aria-hidden="true"><SettingsShortcutIcon id={`field-${name === "account" ? "username" : name}`} /></span>
      <input id={`${fieldId}-${name}`} type={name === "account" ? "text" : "password"} readOnly autoComplete="off" spellCheck={false}
        className={`prompt-input setup-input ${position === index ? "is-focused" : ""}`} data-extra-action={name} data-aster-navigation
        placeholder={name === "key" && sameAccount ? "••••••••••••••••" : t("Type here")} value={values[name]} disabled={busy}
        onFocus={() => focusAction(index)} onClick={() => select(index)} />
    </div>
  </div>;

  return <>
    <section ref={section} className="setup-extra setup-extra-artwork setup-extra-retro" aria-label="RetroAchievements" inert={!active}>
      <div className="setup-extra-heading">
        <span className="setup-artwork-logo" aria-hidden="true"><span className="setup-retro-logo" /></span>
        <h1>RetroAchievements</h1>
        <p>{t("Sign in with your RetroAchievements account.")} {t("Find this key in your RetroAchievements account settings.")}</p>
      </div>
      <div className="setup-artwork-form setup-input-row">
        <div className="setup-retro-fields">{FIELDS.map(field)}</div>
        <p className="setup-cover-note">{t("Aster signs RetroArch, DuckStation, PCSX2, Dolphin and PPSSPP in for you. The password is sent once to RetroAchievements and never saved.")}</p>
        <div className="setup-artwork-commands setup-credential-commands">
          {commands.map((command, index) => <SetupAction key={command.id} compact focused={position === firstCommand + index}
            data-extra-action={command.id} disabled={busy} onFocus={() => focusAction(firstCommand + index)}
            onClick={() => select(firstCommand + index)}>{command.title}</SetupAction>)}
        </div>
        <p className="setup-extra-saved" role="status">{connectedAs && !busy && <><span aria-hidden="true">✓</span>{t("Connected as {name}", { name: connectedAs })}</>}</p>
      </div>
      {busy && <span className="setup-extra-status"><AsterLoader delay={200} /></span>}
      {error && <p className="setup-extra-status is-error" role="alert">{error}</p>}
      <div className="setup-extra-actions">
        <SetupAction focused={position === last} data-extra-action="next" disabled={busy}
          onFocus={() => setSelection(last)} onClick={() => select(last)}>{t("Continue")}</SetupAction>
      </div>
    </section>
    {present && editing && <TextPrompt presentation="onboarding" title={label[editing]} hint="" initial={values[editing]}
      masked={editing !== "account"} onDone={(value) => {
        const name = editing;
        setEditing(null);
        if (value !== null) setValues(current => ({ ...current, [name]: value.slice(0, LIMIT[name]) }));
      }} />}
  </>;
}
