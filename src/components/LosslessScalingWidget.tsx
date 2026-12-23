import { useEffect, useMemo, useRef, useState } from "react";
import { useGridColumns } from "../hooks";
import { useInput } from "../input";
import { sliderJump } from "../rightStick";
import { sliderSound } from "../sound";
import { resumeGameWindow } from "../store";
import { AsterIcon } from "./AsterIcon";
import { useHints, type Hint } from "./Hints";
import { PreferenceDropdown, type PreferenceOption, type PreferenceTrigger } from "./PreferenceDropdown";
import { SetupScroll } from "./SetupScroll";
import { VolumeSlider } from "./VolumeSlider";
import {
  lsLabel,
  profileSummaryText,
  useLosslessScaling,
  type LosslessControl,
} from "./losslessScaling";
import "./lossless-scaling-widget.css";

type LeaveCenter = (action: () => void, restore?: boolean, showMain?: boolean) => void;

type PageItem =
  | { id: string; label: string; icon: string; detail?: string; kind: "action"; active?: boolean; run: () => void }
  | { id: string; label: string; icon: string; detail?: string; kind: "toggle"; checked: boolean; run: () => void }
  | { id: string; label: string; icon: string; detail?: string; kind: "choice"; value: string; options: readonly PreferenceOption[]; select: (id: string) => void }
  | {
    id: string;
    label: string;
    icon: string;
    kind: "slider";
    value: number;
    scale: { max: number; step: number; text: (value: number) => string };
    set: (value: number) => void;
    adjust: (direction: -1 | 1) => void;
  };

function controlIcon(control: LosslessControl): string {
  switch (control.field) {
    case "frameGeneration":
    case "lsfgMode":
    case "lsfgMultiplier":
    case "lsfgTarget":
    case "lsfgFlowScale":
    case "lsfgPerformance":
      return "refreshRate";
    case "scalingType":
    case "sharpness":
      return "lossless";
    case "drawFps":
      return "activity";
    case "autoScale":
    case "autoScaleDelay":
      return "clock";
    default:
      return "video";
  }
}

export function LosslessScalingPreview({
  leave,
  expand,
}: {
  active?: boolean;
  leave: LeaveCenter;
  expand: () => void;
}) {
  const { status, session, profile, busy, toggleScale, setField } = useLosslessScaling(true);

  if (!status.installed) {
    return (
      <div className="cc-widget-state">
        <p>{lsLabel("Lossless Scaling is not installed")}</p>
      </div>
    );
  }

  const stateLabel = status.scalingActive
    ? lsLabel("Scaling active")
    : status.running
      ? lsLabel("Ready")
      : lsLabel("Not running");
  const profileLabel = profile.title === "Default" ? lsLabel("Global") : profile.title;
  const fgOn = profile.frameGeneration !== "Off";

  const handleScale = () => {
    if (session?.running.detected) {
      const gameId = session.game.id;
      leave(() => {
        void resumeGameWindow(gameId);
        void toggleScale(300);
      }, false);
      return;
    }
    leave(() => {
      void toggleScale(260);
    }, false);
  };

  return (
    <div className="cc-ls-preview">
      <div className="cc-ls-status-row">
        <span className={`cc-ls-pill${status.scalingActive ? " is-live" : status.running ? " is-ready" : ""}`}>
          <i aria-hidden="true" />
          {stateLabel}
        </span>
        <span className="cc-ls-profile-tag" title={profileLabel}>{profileLabel}</span>
      </div>

      <p className="cc-ls-summary" title={profileSummaryText(profile)}>
        {profileSummaryText(profile)}
      </p>

      {status.elevatedMismatch && (
        <p className="cc-ls-warning">{lsLabel("Run without administrator privileges to control scaling from Aster.")}</p>
      )}

      <div className="cc-ls-preview-actions">
        <button
          type="button"
          className={`cc-ls-btn cc-ls-btn-primary${status.scalingActive ? " is-active" : ""}`}
          data-cc-widget-control="lossless-scale"
          disabled={busy || status.elevatedMismatch}
          onClick={handleScale}
        >
          <AsterIcon name="lossless" />
          <span>{lsLabel(status.scalingActive ? "Stop scaling" : "Scale now")}</span>
        </button>

        <button
          type="button"
          className={`cc-ls-btn${fgOn ? " is-active" : ""}`}
          data-cc-widget-control="lossless-fg"
          disabled={busy || status.elevatedMismatch}
          aria-pressed={fgOn}
          onClick={() => setField("frameGeneration", fgOn ? "Off" : "LSFG3")}
        >
          <AsterIcon name="refreshRate" />
          <span>{fgOn ? `${profile.frameGeneration === "LSFG3" ? "LSFG 3" : profile.frameGeneration}` : lsLabel("Off")}</span>
        </button>

        <button
          type="button"
          className="cc-ls-btn cc-ls-btn-expand"
          data-cc-widget-control="lossless-options"
          onClick={expand}
        >
          <AsterIcon name="settings" />
          <span>{lsLabel("Profile")}</span>
        </button>
      </div>
    </div>
  );
}

export function LosslessScalingWidget({
  back,
  leave,
  priority,
}: {
  back: () => void;
  leave: LeaveCenter;
  priority: number;
}) {
  const {
    status,
    session,
    profile,
    selectedProfile,
    setSelectedProfile,
    controls,
    busy,
    toggleScale,
    launch,
    close,
  } = useLosslessScaling(true);

  const [focus, setFocus] = useState("lossless:scale");
  const [edit, setEdit] = useState<string | null>(null);
  const [choiceId, setChoiceId] = useState<string | undefined>();
  const [optionFocus, setOptionFocus] = useState("");
  const gridRef = useRef<HTMLDivElement>(null);
  const columns = useGridColumns(gridRef, selectedProfile);

  const items = useMemo<PageItem[]>(() => {
    const profileOptions: PreferenceOption[] = status.profiles.map((entry) => ({
      id: entry.title,
      label: entry.title === "Default" ? lsLabel("Global") : entry.title,
    }));

    const base: PageItem[] = [
      {
        id: "lossless:scale",
        label: lsLabel(status.scalingActive ? "Stop scaling" : "Scale now"),
        detail: status.hotkey,
        icon: "lossless",
        kind: "action",
        active: status.scalingActive,
        run: () => {
          if (session?.running.detected) {
            const gameId = session.game.id;
            leave(() => {
              void resumeGameWindow(gameId);
              void toggleScale(300);
            }, false);
          } else {
            leave(() => {
              void toggleScale(260);
            }, false);
          }
        },
      },
      {
        id: "lossless:app",
        label: lsLabel(status.running ? "Close app" : "Start app"),
        detail: lsLabel(status.scalingActive ? "Scaling active" : status.running ? "Ready" : "Not running"),
        icon: "play",
        kind: "action",
        run: () => {
          void (status.running ? close() : launch());
        },
      },
    ];

    if (profileOptions.length > 1) {
      base.push({
        id: "lossless:profile",
        label: lsLabel("Profile"),
        detail: selectedProfile === "Default" ? lsLabel("Global") : selectedProfile,
        icon: "gamepad",
        kind: "choice",
        value: selectedProfile,
        options: profileOptions,
        select: setSelectedProfile,
      });
    }

    const mapped: PageItem[] = controls.map((control) => {
      if (control.kind === "toggle") {
        return {
          id: control.id,
          label: control.label,
          icon: controlIcon(control),
          kind: "toggle",
          checked: control.value,
          run: () => control.set(!control.value),
        };
      }
      if (control.kind === "choice") {
        return {
          id: control.id,
          label: control.label,
          detail: control.options.find((o) => o.id === control.value)?.label ?? control.value,
          icon: controlIcon(control),
          kind: "choice",
          value: control.value,
          options: control.options,
          select: control.select,
        };
      }
      return {
        id: control.id,
        label: control.label,
        icon: controlIcon(control),
        kind: "slider",
        value: control.value,
        scale: control.scale,
        set: control.set,
        adjust: control.adjust,
      };
    });

    return [...base, ...mapped];
  }, [status, session, selectedProfile, setSelectedProfile, controls, leave, toggleScale, launch, close]);

  const index = Math.max(0, items.findIndex((item) => item.id === focus));
  const selected = items[index];
  const editing = selected?.kind === "slider" && edit === selected.id;
  const openChoice = items.find((item): item is Extract<PageItem, { kind: "choice" }> =>
    item.kind === "choice" && item.id === choiceId,
  );

  useEffect(() => {
    if (!openChoice) return;
    setOptionFocus(
      openChoice.options.some((opt) => opt.id === openChoice.value)
        ? openChoice.value
        : openChoice.options[0]?.id ?? "",
    );
  }, [openChoice]);

  const dismissChoice = () => {
    const id = choiceId;
    setChoiceId(undefined);
    if (id) {
      gridRef.current?.querySelector<HTMLButtonElement>(`[data-ls-option="${CSS.escape(id)}"]`)?.focus({ preventScroll: true });
    }
    return "silent" as const;
  };

  const applyChoice = (value: string) => {
    openChoice?.select(value);
    return dismissChoice();
  };

  const activate = (item: PageItem) => {
    if (busy) return;
    if (item.kind === "slider") {
      setEdit(edit === item.id ? null : item.id);
    } else if (item.kind === "choice") {
      if (choiceId === item.id) {
        dismissChoice();
      } else {
        setChoiceId(item.id);
      }
    } else {
      item.run();
    }
  };

  // Choice popover input layer
  useInput((action) => {
    if (action === "home") return false;
    if (!openChoice) return "silent";
    if (action === "b") return dismissChoice();
    if (action === "a") return applyChoice(optionFocus);
    if (action === "up" || action === "down") {
      const pos = openChoice.options.findIndex((opt) => opt.id === optionFocus);
      const next = openChoice.options[pos + (action === "up" ? -1 : 1)];
      return next ? setOptionFocus(next.id) : "edge";
    }
    return "silent";
  }, priority + 1, !!openChoice);
  useHints([["a", "Select"], ["b", "Back"], ["home", "Close"]], priority + 1, !!openChoice);

  // Main grid input layer
  useInput((action) => {
    if (action === "home") return false;
    if (action === "b") return editing ? setEdit(null) : back();
    if (action === "a" && selected) {
      activate(selected);
      return;
    }
    if (editing && selected?.kind === "slider") {
      const next = sliderJump(action, selected.value, 0, selected.scale.max, selected.scale.step);
      if (next !== undefined) {
        if (selected.value !== next) {
          sliderSound(selected.value, next, selected.scale.max);
          selected.set(next);
        }
        return "silent";
      }
      if (action === "left" || action === "right") {
        const dir = action === "left" ? -1 : 1;
        sliderSound(selected.value, selected.value + dir * selected.scale.step, selected.scale.max);
        selected.adjust(dir);
        return "silent";
      }
      return "silent";
    }
    if (action === "up" || action === "down" || action === "left" || action === "right") {
      const col = index % columns;
      const nextIdx = action === "up"
        ? index - columns
        : action === "down"
          ? index + columns
          : action === "left"
            ? (col > 0 ? index - 1 : -1)
            : (col + 1 < columns ? index + 1 : -1);
      const target = items[nextIdx];
      if (!target) return "edge";
      setFocus(target.id);
      const el = gridRef.current?.querySelector<HTMLButtonElement>(`[data-ls-option="${CSS.escape(target.id)}"]`);
      el?.focus({ preventScroll: true });
      el?.scrollIntoView({ block: "nearest", inline: "nearest" });
      return;
    }
    return "silent";
  }, priority, !openChoice);

  const hints: Hint[] = editing
    ? [["dpad", "Adjust", true], ["b", "Done"], ["home", "Close"]]
    : [["a", selected?.kind === "slider" ? "Edit" : "Select"], ["b", "Back"], ["home", "Close"]];
  useHints(hints, priority, !openChoice);

  const stateLabel = status.scalingActive
    ? lsLabel("Scaling active")
    : status.running
      ? lsLabel("Ready")
      : lsLabel("Not running");

  return (
    <section className="cc-widget-page cc-ls-page" aria-label="Lossless Scaling">
      <div className="cc-widget-heading cc-ls-heading">
        <div>
          <h2>Lossless Scaling</h2>
          <p className="cc-ls-sub">{profileSummaryText(profile)}</p>
        </div>
        <div className="cc-ls-badges">
          <span className={`cc-ls-pill${status.scalingActive ? " is-live" : status.running ? " is-ready" : ""}`}>
            <i aria-hidden="true" />
            {stateLabel}
          </span>
          <span className="cc-ls-hotkey">{status.hotkey}</span>
        </div>
      </div>

      {status.elevatedMismatch && (
        <p className="cc-ls-banner" role="alert">
          {lsLabel("Lossless Scaling is running as administrator")}
        </p>
      )}

      <SetupScroll label="Lossless Scaling" className="cc-ls-scroll" frameClassName="is-panel-list">
        <div className="cc-quick-settings-grid cc-ls-grid" ref={gridRef}>
          {items.map((item, pos) => {
            const isFocused = pos === index;
            const isEditing = item.kind === "slider" && edit === item.id;
            const valueText = item.kind === "slider" ? item.scale.text(item.value) : undefined;
            const renderTile = (trigger?: PreferenceTrigger) => (
              <div
                className={`cc-quick-tile${item.kind === "slider" ? " is-level" : ""}${isEditing ? " is-editing" : ""}`}
                data-live-slider={item.kind === "slider" || undefined}
              >
                <button
                  type="button"
                  className={`cc-quick-control${isFocused ? " is-focused" : ""}${item.kind === "action" && item.active ? " is-ls-active" : ""}`}
                  data-ls-option={item.id}
                  role={item.kind === "toggle" ? "switch" : undefined}
                  aria-checked={item.kind === "toggle" ? item.checked : undefined}
                  aria-pressed={item.kind === "slider" ? isEditing : undefined}
                  disabled={busy || (status.elevatedMismatch && item.id !== "lossless:profile")}
                  onFocus={() => {
                    setFocus(item.id);
                    if (edit !== item.id) setEdit(null);
                  }}
                  onClick={() => {
                    setFocus(item.id);
                    activate(item);
                  }}
                  {...trigger}
                >
                  <AsterIcon name={item.icon} />
                  <strong>{item.label}</strong>
                  {item.kind === "slider" ? (
                    <output>{valueText}</output>
                  ) : item.kind === "toggle" ? (
                    <span aria-hidden="true" className={`switch${item.checked ? " on" : ""}`}><span /></span>
                  ) : item.detail ? (
                    <span className="cc-quick-detail" title={item.detail}>{item.detail}</span>
                  ) : null}
                  {item.kind === "choice" && (
                    <svg className="cc-quick-choice-caret" viewBox="0 0 20 20" fill="none" stroke="currentColor" strokeWidth="1.7" aria-hidden="true">
                      <path d="m5 7 5 5 5-5" />
                    </svg>
                  )}
                </button>
                {item.kind === "slider" && (
                  <VolumeSlider
                    className="cc-quick-slider-track"
                    label={item.label}
                    onDirectChange={item.set}
                    data-aster-navigation
                    value={item.value}
                    tabIndex={-1}
                    focused={isEditing}
                    max={item.scale.max}
                    step={item.scale.step}
                    aria-valuetext={valueText}
                    onFocus={() => {
                      setFocus(item.id);
                      setEdit(item.id);
                    }}
                    onChange={(value) => item.set(value)}
                  />
                )}
              </div>
            );

            return item.kind === "choice" ? (
              <PreferenceDropdown
                key={item.id}
                id={item.id}
                label={item.label}
                selected={item.value}
                options={item.options}
                open={choiceId === item.id}
                focused={isFocused}
                optionFocus={optionFocus}
                onFocusOption={setOptionFocus}
                onFocus={() => setFocus(item.id)}
                onOpen={() => {
                  setFocus(item.id);
                  activate(item);
                }}
                onSelect={applyChoice}
                onDismiss={dismissChoice}
                trigger={renderTile}
              />
            ) : (
              <div key={item.id}>{renderTile()}</div>
            );
          })}
        </div>
      </SetupScroll>
    </section>
  );
}
