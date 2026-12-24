import { t } from "../i18n";
import type { Achievements, InstallProgress } from "../types";
import { installSizeStat, speedText, timeLeft } from "../util";

export function Stat({ value, unit, label }: { value: string; unit?: string; label: string }) {
  return (
    <div className="stat">
      <div className="stat-value">
        {value}
        {unit && <span className="stat-unit">{unit}</span>}
      </div>
      <div className="stat-label">{label}</div>
    </div>
  );
}

/** How much of an install has come down. */
export function InstallStat({ install, total }: { install: InstallProgress; total?: number | null }) {
  const { shown, all } = installSizeStat(install, total);
  const left = all && install.speed && all > install.downloaded ? (all - install.downloaded) / install.speed : 0;
  return (
    <>
      {shown && <Stat value={shown.value} label={shown.label} />}
      {install.state === "downloading" && !!install.speed && <Stat value={speedText(install.speed)} label={left ? timeLeft(left) : t("Downloading")} />}
    </>
  );
}

/** Unlocked out of total, or a percentage when the store gives no total (most newer Xbox titles). */
export function AchievementsStat({ a, onOpen }: { a: Achievements; onOpen?: () => void }) {
  const [value, unit] = a.total > 0 ? [a.unlocked, `/${a.total}`] : [a.percent, "%"];
  const Wrapper = onOpen ? "button" : "div";
  return (
    <Wrapper className="stat stat-achievements" {...(onOpen ? { type: "button", onClick: onOpen } : {})}>
      <span className="stat-value">
        {value}
        <span className="stat-unit">{unit}</span>
      </span>
      <span className="stat-label">{t("Achievements")}</span>
      <span className="stat-meter">
        <span style={{ width: `${a.percent}%` }} />
      </span>
    </Wrapper>
  );
}
