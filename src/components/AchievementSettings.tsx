import { useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { achievementLinks, linkRetroAchievements, RETRO_HOMEPAGE, setRpcs3TrophyFolder, type AchievementLinks } from "../achievementLinks";
import { api, isTauri } from "../api";
import { discoverEmulators } from "../emulator";
import { errorText, t } from "../i18n";
import { Layer, useInput } from "../input";
import { AccountCard, type AccountAction } from "./AccountCard";
import { FolderPicker } from "./FolderPicker";
import { useHints } from "./Hints";
import { InlineKeyboard } from "./InlineKeyboard";
import { SettingsServiceIcon } from "./SettingsServiceIcons";
import "./achievement-settings.css";

const credentialPriority = Layer.modal + 1;
type Field = "account" | "key" | "password";

function controls(wrapper: HTMLElement | null) {
  const dialog = wrapper?.closest('[role="dialog"]');
  return Array.from(dialog?.querySelectorAll<HTMLElement>(".achievement-credentials input, .keyflow-steps button:not(:disabled)") ?? []);
}

export function AchievementSettings({ provider, onClose }: { provider: "retro" | "rpcs3"; onClose: () => void }) {
  const retro = provider === "retro";
  const [status, setStatus] = useState<AchievementLinks>();
  const [field, setField] = useState<Field | null>(null);
  const [targetField, setTargetField] = useState<Field | null>("account");
  const [pickingFolder, setPickingFolder] = useState(false);
  const [account, setAccount] = useState("");
  const [key, setKey] = useState("");
  const [password, setPassword] = useState("");
  const [busy, setBusy] = useState<"save" | "discover" | null>(null);
  const [error, setError] = useState("");
  const [folders, setFolders] = useState<string[] | null>(null);
  const operation = useRef(false);
  const form = useRef<HTMLDivElement>(null);
  const username = useRef<HTMLInputElement>(null);
  const apiKey = useRef<HTMLInputElement>(null);
  const passwordField = useRef<HTMLInputElement>(null);
  const fieldId = useId();

  useEffect(() => {
    let open = true;
    void achievementLinks().then((value) => {
      if (!open) return;
      setStatus(value);
      if (value.retroUser) setAccount((current) => current || value.retroUser);
    }, (reason) => { if (open) setError(errorText(reason)); });
    return () => { open = false; };
  }, []);

  useLayoutEffect(() => {
    if (!retro || !form.current) return;
    const wrapper = form.current;
    const dialog = wrapper.closest<HTMLElement>('[role="dialog"]');
    const priorFocus = document.activeElement;
    username.current?.focus({ preventScroll: true });
    const keydown = (event: KeyboardEvent) => {
      if (event.key !== "Tab") return;
      event.preventDefault();
      event.stopPropagation();
      if (wrapper.querySelector("[data-aster-inline-field]")) return;
      const nodes = controls(wrapper);
      if (!nodes.length) return;
      const from = nodes.indexOf(document.activeElement as HTMLElement);
      nodes[(from + (event.shiftKey ? -1 : 1) + nodes.length) % nodes.length]?.focus({ preventScroll: true });
    };
    dialog?.addEventListener("keydown", keydown, true);
    return () => {
      dialog?.removeEventListener("keydown", keydown, true);
      if (priorFocus instanceof HTMLElement && priorFocus.isConnected) priorFocus.focus({ preventScroll: true });
    };
  }, [retro]);

  const save = async (work: () => Promise<unknown>) => {
    if (operation.current) return;
    operation.current = true;
    setBusy("save");
    setError("");
    try {
      await work();
      const next = await achievementLinks();
      setStatus(next);
      if (retro) { setAccount(next.retroUser); setKey(""); setPassword(""); }
    } catch (reason) {
      setError(errorText(reason));
    } finally {
      operation.current = false;
      setBusy(null);
    }
  };

  // Andrea, 11 Dec (E59): the password, once, signs the emulators in too. With the account already connected it is
  // enough on its own; Aster keeps only the emulators' login token, never the password.
  const sameAccount = !!status?.retroKeySaved && !!status.retroUser && status.retroUser.toLowerCase() === account.trim().toLowerCase();
  const submit = () => {
    if (!account.trim() || (!key.trim() && !(sameAccount && password))) {
      setError(t("Enter your RetroAchievements username and Web API key"));
      (account.trim() ? apiKey : username).current?.focus({ preventScroll: true });
      return;
    }
    void save(() => linkRetroAchievements(account.trim(), key.trim(), password));
  };

  const findTrophies = async () => {
    if (operation.current) return;
    operation.current = true;
    setBusy("discover");
    setError("");
    setFolders(null);
    try {
      const { rpcs3Folders } = await discoverEmulators();
      setFolders(rpcs3Folders);
    } catch (reason) {
      setError(errorText(reason));
    } finally {
      operation.current = false;
      setBusy(null);
    }
  };

  useInput((action) => {
    if (busy) return "silent";
    if (action === "b") return onClose();
    const nodes = controls(form.current);
    const active = nodes.indexOf(document.activeElement as HTMLElement);
    if (action === "a") {
      const target = nodes[Math.max(0, active)];
      if (target === username.current) return setField("account");
      if (target === apiKey.current) return setField("key");
      if (target === passwordField.current) return setField("password");
      if (target) { target.click(); return; }
      return "edge";
    }
    if (action !== "up" && action !== "down") return "silent";
    const next = nodes[active + (action === "up" ? -1 : 1)];
    if (!next) return "edge";
    next.focus({ preventScroll: true });
    next.scrollIntoView({ block: "nearest" });
  }, credentialPriority, retro && !field);
  useHints(busy ? [] : [["a", targetField ? "Edit" : "Select"], ["b", "Back"]], credentialPriority, retro && !field);

  const retroActions: AccountAction[] = [
    ...(isTauri ? [{ id: "login", icon: "signin" as const, label: t(status?.retroUser ? "Change RetroAchievements account" : "Sign in to RetroAchievements"), run: submit }] : []),
    { id: "website", icon: "back", label: t("Open {site}", { site: "retroachievements.org" }),
      run: () => { void api.openUrl(RETRO_HOMEPAGE).catch((reason) => setError(errorText(reason))); } },
    ...(isTauri && status?.retroUser ? [{ id: "disconnect", icon: "signout" as const, label: t("Disconnect RetroAchievements"),
      run: () => void save(() => linkRetroAchievements("", "")) }] : []),
  ];
  const trophyActions: AccountAction[] = isTauri ? [
    { id: "choose", icon: "signin", label: t("Choose RPCS3 trophy folder"), run: () => setPickingFolder(true) },
    { id: "discover", icon: "sync", label: t("Find RPCS3 trophy folders"), run: () => void findTrophies(), pending: busy === "discover" },
    ...(folders ?? []).filter((path) => path !== status?.rpcs3Folder).map((path) => ({
      id: path, icon: "signin" as const, label: t("Use this trophy folder") + " · " + path,
      run: () => void save(() => setRpcs3TrophyFolder(path)),
    })),
    ...(status?.rpcs3Folder ? [{ id: "remove", icon: "trash" as const, label: t("Remove RPCS3 trophy folder"),
      run: () => void save(() => setRpcs3TrophyFolder("")) }] : []),
  ] : [];

  return createPortal(<>
    <AccountCard service={retro ? "RetroAchievements" : "RPCS3"}
      title={retro ? "RetroAchievements" : t("RPCS3 trophies")}
      intro={t(retro ? "Sign in with your RetroAchievements account." : "Read PlayStation 3 trophies from the RPCS3 trophy folder.")}
      artwork={<div className="achievement-portrait"><SettingsServiceIcon service={retro ? "retro-achievements" : "rpcs3-trophies"} /></div>}
      status={busy ? t(busy === "discover" ? "Scanning…" : "Saving…")
        : retro ? (!status?.retroKeySaved ? t("Not connected") : status.retroUser ? t("Connected as {name}", { name: status.retroUser }) : t("Connected"))
        : t(status?.rpcs3Folder ? "Configured" : "Not configured")}
      connected={retro ? Boolean(status?.retroKeySaved) : Boolean(status?.rpcs3Folder)}
      actions={retro ? retroActions : trophyActions} busy={!!busy} active={!pickingFolder} onClose={onClose} feedback={error}>
      {retro && <div className="achievement-credentials" ref={form} onBlur={(event) => {
        if (!event.currentTarget.contains(event.relatedTarget)) setTargetField(null);
      }}>
        <label htmlFor={fieldId + "-account"}>{t("Username")}
          <input id={fieldId + "-account"} className="prompt-input" autoComplete="username" maxLength={40} readOnly={!isTauri || !!busy}
            ref={username} value={account} onFocus={() => setTargetField("account")} onChange={(event) => setAccount(event.target.value)}
            onKeyDown={(event) => {
              if (event.key !== "Enter" || event.nativeEvent.isComposing || field) return;
              event.preventDefault(); event.stopPropagation(); apiKey.current?.focus();
            }} />
        </label>
        <label htmlFor={fieldId + "-key"}>{t("Web API key")}
          <input id={fieldId + "-key"} className="prompt-input" type="password" autoComplete="off" maxLength={128} readOnly={!isTauri || !!busy}
            ref={apiKey} value={key} onFocus={() => setTargetField("key")} onChange={(event) => setKey(event.target.value)}
            onKeyDown={(event) => {
              if (event.key !== "Enter" || event.nativeEvent.isComposing || field) return;
              event.preventDefault(); event.stopPropagation(); passwordField.current?.focus();
            }} />
        </label>
        <p className="keyflow-note">{t("Find this key in your RetroAchievements account settings.")}</p>
        <label htmlFor={fieldId + "-password"}>{t("Password for the emulators")}
          <input id={fieldId + "-password"} className="prompt-input" type="password" autoComplete="current-password" maxLength={256} readOnly={!isTauri || !!busy}
            ref={passwordField} value={password} onFocus={() => setTargetField("password")} onChange={(event) => setPassword(event.target.value)}
            onKeyDown={(event) => {
              if (event.key !== "Enter" || event.nativeEvent.isComposing || !isTauri || field) return;
              event.preventDefault(); event.stopPropagation(); submit();
            }} />
        </label>
        <p className="keyflow-note">{t(status?.retroEmulators
          ? "Your emulators are signed in to RetroAchievements too."
          : "Aster signs RetroArch, DuckStation, PCSX2, Dolphin and PPSSPP in for you. The password is sent once to RetroAchievements and never saved.")}</p>
      </div>}
      {!retro && status?.rpcs3Folder && <p className="achievement-trophy-path">{status.rpcs3Folder}</p>}
      {!retro && folders?.length === 0 && !busy && !error && <p className="keyflow-note">{t("No RPCS3 trophy folders found")}</p>}
    </AccountCard>
    {field && <InlineKeyboard field={field === "account" ? username : field === "key" ? apiKey : passwordField}
      value={field === "account" ? account : field === "key" ? key : password}
      onChange={field === "account" ? setAccount : field === "key" ? setKey : setPassword}
      maxLength={field === "account" ? 40 : field === "key" ? 128 : 256}
      onConfirm={() => setField(null)} onCancel={() => setField(null)} />}
    {pickingFolder && <FolderPicker title={t("RPCS3 trophy folder")} initial={status?.rpcs3Folder}
      onDone={(path) => { setPickingFolder(false); if (path) void save(() => setRpcs3TrophyFolder(path)); }} />}
  </>, document.querySelector(".app") ?? document.body);
}
