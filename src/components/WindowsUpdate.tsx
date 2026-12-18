import { invoke } from "@tauri-apps/api/core";
import { useCallback, useEffect, useRef, useState } from "react";
import { errorText, t } from "../i18n";
import { requestShellPowerAction } from "../shellPower";
import { installWindowsUpdates, resumeWindowsUpdateInstall, useWindowsUpdateInstall } from "../windowsUpdateInstall";
import { AsterIcon } from "./AsterIcon";
import { SettingsShortcutIcon } from "./SettingsShortcutIcon";
import { AsterLoader } from "./AsterLoader";
import { PanelList, type PanelRow } from "./PanelList";
import "./windows-update.css";

type Update = { id: string; title: string; driver: boolean; provider: string | null; article: string | null };
type Status = { updates: Update[]; restartRequired: boolean };

export function WindowsUpdate({ onClose }: { onClose: () => void }) {
  const [status, setStatus] = useState<Status | null>(null);
  const [checking, setChecking] = useState(true);
  const [checkError, setCheckError] = useState("");
  const [installError, setInstallError] = useState("");
  const error = installError || checkError;
  const [drivers, setDrivers] = useState<ReadonlySet<string>>(new Set());
  const { progress, active } = useWindowsUpdateInstall();
  const request = useRef<Promise<Status> | null>(null);

  const check = useCallback(async () => {
    if (request.current) return;
    setChecking(true);
    setCheckError("");
    const waiting = invoke<Status>("windows_update_status");
    request.current = waiting;
    try {
      const result = await waiting;
      if (request.current === waiting) setStatus(result);
    } catch (failure) {
      if (request.current === waiting) setCheckError(errorText(failure));
    } finally {
      if (request.current === waiting) {
        request.current = null;
        setChecking(false);
      }
    }
  }, []);

  // Entering the page is the search: nothing to press first.
  useEffect(() => {
    let current = true;
    void resumeWindowsUpdateInstall().then(() => {
      if (current && !useWindowsUpdateInstall.getState().active) void check();
    });
    return () => { current = false; request.current = null; };
  }, [check]);

  // The list is stale the moment an install ends.
  const wasActive = useRef(active);
  useEffect(() => {
    if (wasActive.current && !active) void check();
    wasActive.current = active;
  }, [active, check]);

  const windows = status?.updates.filter((update) => !update.driver) ?? [];
  const optional = status?.updates.filter((update) => update.driver) ?? [];
  const chosen = optional.filter((update) => drivers.has(update.id));
  const count = windows.length + chosen.length;
  const restart = !active && (status?.restartRequired || progress?.restartRequired);

  function install() {
    setInstallError("");
    installWindowsUpdates(chosen.map((update) => update.id)).catch((failure) => setInstallError(errorText(failure)));
  }

  const rows: PanelRow[] = [];
  if (active) {
    rows.push({ id: "installing", readOnly: true, leading: <AsterIcon name="download" />,
      label: progress?.total
        ? t("Update {index} of {total}", { index: progress.index, total: progress.total }) : t("Preparing the updates"),
      detail: progress?.title || undefined,
      meter: progress?.total ? Math.round(((progress.index - (progress.phase === "install" ? .4 : .9)) / progress.total) * 100) : undefined });
  } else if (!checking) {
    if (restart) rows.push({ id: "restart", label: t("Restart now"), leading: <AsterIcon name="libraryRefresh" />,
      detail: t("Windows finishes installing while it restarts."), run: () => requestShellPowerAction("restart") });
    if (count) rows.push({ id: "install", leading: <AsterIcon name="download" />,
      label: t("Download and install all"), detail: t("Windows asks for your consent once, then Aster does the rest."), run: install });
    if (error) rows.push({ id: "retry", label: t("Retry"), leading: <AsterIcon name="libraryRefresh" />, run: () => {
      setInstallError("");
      void check();
    } });
  }
  if (!checking || status) {
    windows.forEach((update, index) => rows.push({
      id: `windows:${update.id}`, label: update.title, readOnly: true, detail: update.article ?? undefined,
      sectionTitle: index === 0 ? t("Windows updates · {count}", { count: windows.length }) : undefined,
    }));
    optional.forEach((update, index) => {
      const selected = drivers.has(update.id);
      rows.push({
        id: `driver:${update.id}`, label: update.title, pressed: selected, disabled: active,
        detail: update.provider ?? undefined, leading: <AsterIcon name="memoryModule" />,
        value: <span className={`windows-update-tick${selected ? " is-on" : ""}`} aria-hidden="true" />,
        sectionTitle: index === 0 ? t("Driver updates · {count} · optional", { count: optional.length }) : undefined,
        run: () => setDrivers((current) => {
          const next = new Set(current);
          if (!next.delete(update.id)) next.add(update.id);
          return next;
        }),
      });
    });
  }

  const phase = active ? "installing" : checking ? "searching" : error ? "error"
    : restart && !count ? "restart" : status?.updates.length ? "ready" : "current";
  const headline = active ? t("Installing Windows updates")
    : checking ? t("Looking for Windows updates")
    : checkError ? t("Windows Update did not answer")
    : restart && !count ? t("Restart to finish the updates")
    : !status?.updates.length ? t("Windows is up to date")
    : windows.length ? t(windows.length === 1 ? "1 update is ready" : "{count} updates are ready", { count: windows.length })
    : t("Only optional drivers are waiting");
  const note = active ? t("You can leave this page: Aster tells you when it has finished.")
    : checking ? null
    : error ? error
    : optional.length && !active ? t("Drivers stay out unless you tick them.") : null;

  return <PanelList title={t("Windows Update")} onClose={onClose} themedScroll syncFocus focusEmpty rows={rows}>
    <div className={`windows-update-hero${active || checking ? " is-busy" : ""}`} role="status" aria-atomic="true" data-phase={phase}>
      <span className="windows-update-emblem" aria-hidden="true">
        {active || checking
          ? <AsterLoader decorative micro={false} size="2.15rem" delay={0} />
          : <SettingsShortcutIcon key={phase} id={"windows-" + phase} />}
      </span>
      <div key={phase} className="windows-update-result">
        <h2>{headline}</h2>
        {note && <p role={error && !active && !checking ? "alert" : undefined}>{note}</p>}
      </div>
    </div>
  </PanelList>;
}
