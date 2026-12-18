import { PanelSection } from "./PanelSection";
import { AsterLoader } from "./AsterLoader";
import { useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { useIsPresent } from "motion/react";
import { api, isTauri } from "../api";
import { invoke, setArtworkProviderKey } from "../asterApi";
import { IidbLogo } from "./IidbLogo";
import { errorText, t } from "../i18n";
import { Layer, navigationScrollBehavior, useInput } from "../input";
import { saveSettings, useStore } from "../store";
import { useHints, type Hint } from "./Hints";
import { SetupAction } from "./SetupAction";
import { credentialNavigation } from "./credentialNavigation";
import { TextPrompt } from "./TextPrompt";
import "./setup-extras.css";

import { ArtworkAccountPanel } from "./ArtworkAccountPanel";

export function ArtworkSourcesSettings({ onClose, onContinue, provider = "steamgriddb" }: {
  provider?: "steamgriddb" | "iidb";
  onClose: () => void;
  onContinue?: () => void;
}) {
  const present = useIsPresent();
  const steamKey = useStore((state) => !!state.settings?.steamgriddbKey);
  const iidb = provider === "iidb";
  const [protectedKey, setProtectedKey] = useState(false);
  useEffect(() => {
    if (provider === "steamgriddb" || !isTauri) return;
    let live = true;
    void invoke<string[]>("artwork_provider_keys").then(keys => {
      if (live && Array.isArray(keys)) setProtectedKey(keys.includes(`${provider}:key`));
    }).catch(() => {});
    return () => { live = false; };
  }, [provider]);
  const hasKey = provider === "steamgriddb" ? steamKey : protectedKey;
  const fieldId = useId();
  const field = useRef<HTMLInputElement>(null);
  const formRoot = useRef<HTMLElement>(null);
  const restoreFocus = useRef(false);
  const [draft, setDraft] = useState("");
  const [editing, setEditing] = useState(false);
  const [selection, setSelection] = useState(0);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const onboarding = !!onContinue;
  const priority = onboarding ? Layer.setup + 1 : Layer.modal + 1;
  const [browsing, setBrowsing] = useState(false);
  const active = present && !editing && !browsing;
  const title = t(iidb ? "iiDB API key" : "SteamGridDB API key");
  const fieldLabel = t("{service} key", { service: iidb ? "iiDB" : "SteamGridDB" });
  const finishLabel = t(onboarding ? "Continue" : "Done");
  const rememberFocus = () => {
    if (onboarding && formRoot.current?.contains(document.activeElement)) restoreFocus.current = true;
  };

  async function perform(operation: () => Promise<void>) {
    rememberFocus();
    setError("");
    setBusy(true);
    try { await operation(); }
    catch (reason) { setError(errorText(reason)); }
    finally { setBusy(false); }
  }

  async function updateKey(input: string, remove = false) {
    const key = input.trim();
    if (provider !== "steamgriddb") {
      if (!remove && !key) return;
      await setArtworkProviderKey(provider, "key", remove ? "" : key);
      setProtectedKey(!remove);
      setDraft("");
      return;
    }
    if (!remove && !/^[0-9a-f]{32}$/i.test(key)) {
      throw t("That doesn't look like a SteamGridDB key (32 letters and digits).");
    }
    const previous = useStore.getState().settings;
    const saving = saveSettings({ steamgriddbKey: remove ? "" : key });
    const attempted = useStore.getState().settings;
    try { await saving; }
    catch (reason) {
      const persisted = await api.getSettings().catch(() => previous);
      if (attempted && persisted && useStore.getState().settings === attempted) {
        useStore.setState({ settings: { ...attempted, steamgriddbKey: persisted.steamgriddbKey } });
      }
      throw reason;
    }
    setDraft("");
  }

  const commands = [
    { id: "open", title: t("Open {site}", { site: iidb ? "accounts.iisu.network" : "steamgriddb.com" }), run: () => {
      setError("");
      setBrowsing(true);
    } },
    { id: "paste", title: t("Paste key"), run: () => void perform(async () => {
      const value = await api.readClipboard().catch(() => "");
      if (!value.trim()) throw t("The clipboard is empty. Copy the key first.");
      await updateKey(value);
    }) },
    ...(!onboarding && hasKey ? [{ id: "disconnect", title: t("Remove key"), run: () => {
      setSelection(0);
      void perform(() => updateKey("", true));
    } }] : []),
  ];
  const last = commands.length + 1;
  const position = Math.min(selection, last);
  useLayoutEffect(() => {
    if (!active || busy || !restoreFocus.current) return;
    restoreFocus.current = false;
    const root = formRoot.current;
    if (root?.closest("[inert]") || (document.activeElement !== document.body && !root?.contains(document.activeElement))) return;
    root?.querySelectorAll<HTMLElement>("[data-extra-action]")[position]?.focus({ preventScroll: true });
  }, [active, busy, position]);
  const finish = () => {
    const complete = onContinue ?? onClose;
    if (!draft.trim()) return complete();
    void perform(async () => { await updateKey(draft); complete(); });
  };
  const edit = () => { rememberFocus(); setSelection(0); setEditing(true); };
  const confirmEdit = (value: string | null) => {
    setEditing(false);
    if (value === null) return;
    setDraft(value);
    if (value) void perform(() => updateKey(value));
  };
  const rowMemory = useRef(1);
  const focusAction = (index: number) => {
    setSelection(index);
    if (index > 0 && index < (onboarding ? 3 : last)) rowMemory.current = index;
  };
  const select = (index: number) => {
    focusAction(index);
    if (index === 0) return edit();
    if (index === last) return finish();
    commands[index - 1]?.run();
  };

  useInput((action) => {
    if (busy) return "silent";
    if (action === "b") return onClose();
    if (action === "y" && onContinue) return onContinue();
    if (action === "a") return select(position);
    const next = credentialNavigation(action, position, 1, last, rowMemory.current, onboarding);
    if (typeof next !== "number") return next;
    const root = formRoot.current;
    const control = onboarding ? root?.querySelectorAll<HTMLElement>("[data-extra-action]")[next] : undefined;
    if (control && root?.contains(document.activeElement)) control.focus({ preventScroll: true });
    else if (action === "down") field.current?.blur();
    focusAction(next);
    if (control) {
      const reduced = matchMedia("(prefers-reduced-motion: reduce)").matches;
      control.scrollIntoView({ block: "nearest", inline: "nearest", behavior: navigationScrollBehavior(reduced) });
    }
  }, priority, active);
  const hints: Hint[] = busy ? [] : [["a", "Select"], ["b", "Back"]];
  if (onboarding && !busy) hints.push(["y", "Skip", true]);
  useHints(hints, priority, active);

  const form = <section ref={formRoot} className="setup-extra setup-extra-artwork" aria-label={title} inert={!active}>
    <div className="setup-extra-heading">
      <span className="setup-artwork-logo" aria-hidden="true">{iidb ? <IidbLogo /> : <span className="setup-artwork-illustration" />}</span>
      <h1>{title}</h1>
      <p>{t(iidb ? "Game artwork from the iiSU database. Sign in to iiSU Accounts, open Connections and select Generate, copy the key and select Paste key." : "Covers, backgrounds, logos and icons made by the community. Sign in to SteamGridDB, open Preferences › API, copy the key and select Paste key.")}</p>
    </div>
    <div className="setup-artwork-form setup-input-row">
      <label className="setup-input-label" htmlFor={fieldId}>{fieldLabel}</label>
      <div className="setup-input-field">
        <span className="setup-input-icon setup-artwork-key-icon" aria-hidden="true" />
        <input id={fieldId} ref={field} type="password" autoComplete="off" spellCheck={false}
          className={`prompt-input setup-input ${position === 0 ? "is-focused" : ""}`} data-extra-action="artwork"
          placeholder={hasKey ? "••••••••••••••••" : t("Type here")} value={draft} disabled={busy}
          onFocus={() => setSelection(0)} onClick={edit}
          onChange={(event) => { setDraft(event.target.value); setError(""); }}
          onKeyDown={(event) => {
            if (event.key !== "Enter" || event.nativeEvent.isComposing) return;
            event.preventDefault();
            event.stopPropagation();
            if (draft.trim()) void perform(() => updateKey(draft));
            else edit();
          }} />
      </div>
      <div className={`setup-artwork-commands${onboarding ? " setup-credential-commands" : ""}`}>
        {commands.map((command, index) => <SetupAction key={command.id} compact focused={position === index + 1}
          data-extra-action={command.id} disabled={busy} onFocus={() => focusAction(index + 1)}
          onClick={() => select(index + 1)}>{command.title}</SetupAction>)}
      </div>
      <p className="setup-extra-saved" role="status">{hasKey && !busy && !draft && <><span aria-hidden="true">✓</span>{t("Key saved")}</>}</p>
    </div>
    {busy && <span className="setup-extra-status"><AsterLoader delay={200} /></span>}
    {error && <p className="setup-extra-status is-error" role="alert">{error}</p>}
    <div className="setup-extra-actions">
      <SetupAction focused={position === last} data-extra-action="next" disabled={busy}
        onFocus={() => setSelection(last)} onClick={() => select(last)}>{finishLabel}</SetupAction>
    </div>
  </section>;

  return <>
    {onboarding ? form : <PanelSection className="aster-modal aster-artwork-settings" aria-modal="true" role="dialog"
      aria-label={title}>{form}</PanelSection>}
    {present && browsing && <ArtworkAccountPanel provider={provider} onClose={reason => {
      setBrowsing(false);
      if (reason) setError(errorText(reason));
    }} />}
    {present && editing && <TextPrompt presentation={onboarding ? "onboarding" : undefined} title={fieldLabel}
      hint="" initial={draft} masked onDone={confirmEdit} />}
  </>;
}
