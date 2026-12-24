import { useMemo, useRef, useState } from "react";
import { isControlCenterDetached } from "../controlCenterWindow";
import { useGridColumns } from "../hooks";
import { useInput } from "../input";
import { sliderJump } from "../rightStick";
import { sliderSound } from "../sound";
import { resumeGameWindow } from "../store";
import { AsterIcon } from "./AsterIcon";
import { useHints, type Hint } from "./Hints";
import { PreferenceDropdown, type PreferenceOption, type PreferenceTrigger } from "./PreferenceDropdown";
import { VolumeSlider } from "./VolumeSlider";
import {
  formatProfileTitle,
  lsLabel,
  profileSummaryText,
  triggerLosslessToggle,
  useLosslessScaling,
  type LosslessControl,
} from "./losslessScaling";
import "./quick-settings-board.css";
import "./lossless-scaling-widget.css";

type LeaveCenter = (action: () => void, restore?: boolean, showMain?: boolean) => void;

type PageItem =
  | { id: string; label: string; icon: string; detail?: string; kind: "action"; active?: boolean; disabled?: boolean; run: () => void }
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
    case "lsfg2Mode":
    case "lsfgMultiplier":
    case "lsfgTarget":
    case "lsfgFlowScale":
    case "lsfgPerformance":
      return "refreshRate";
    case "scalingType":
    case "sharpness":
      return "lossless";
    case "drawFps":
    case "debugHud":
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
  const { status, session, profile, busy, installDll } = useLosslessScaling(true);

  if (!status.installed) {
    return (
      <div className="cc-ls-preview cc-ls-preview-missing">
        <div className="cc-ls-info">
          <p className="cc-ls-summary">{lsLabel("Lossless Scaling is not installed")}</p>
          <p className="cc-ls-borderless-note">{lsLabel("Requires Borderless Windowed mode (not Fullscreen)")}</p>
        </div>
        <button
          type="button"
          className="cc-ls-btn cc-ls-btn-primary"
          data-cc-widget-control="lossless-install"
          disabled={busy}
          onClick={() => void installDll()}
        >
          <AsterIcon name="lossless" />
          <span>{lsLabel("Install Lossless.dll")}</span>
        </button>
      </div>
    );
  }

  const hasGame = !!session?.running.detected;
  const canToggle = status.scalingActive || hasGame;
  const stateLabel = lsLabel(status.scalingActive ? "Active" : "Inactive");
  const profileLabel = formatProfileTitle(profile.title);

  const handleScale = () => {
    if (!canToggle) return;
    const targetActive = !status.scalingActive;
    const gameId = session?.running.detected ? session.game.id : undefined;
    if (!targetActive) {
      // Stop scaling immediately before closing Control Center so restoreGuide(true)
      // returns focus cleanly to the game without auto-resuming scaling.
      void triggerLosslessToggle(0, false);
      leave(() => {}, true);
      return;
    }
    // If Control Center was opened inside Aster's main window (not detached over the game),
    // switch focus to the running game FIRST so Lossless.dll doesn't see fg=aster.exe.
    if (!isControlCenterDetached() && gameId) {
      leave(() => {
        void (async () => {
          await resumeGameWindow(gameId);
          await triggerLosslessToggle(600, true, gameId);
        })();
      }, false);
      return;
    }
    // Restore focus to the running game FIRST (same battle-tested restore=true path as Home/B),
    // then activate Lossless.dll once the game is foreground and actively presenting frames.
    leave(() => {
      void triggerLosslessToggle(500, true, gameId);
    }, true);
  };

  return (
    <div className={`cc-ls-preview${status.scalingActive ? " is-scaling" : ""}`}>
      <div className="cc-ls-status-row">
        <span className={`cc-ls-pill${status.scalingActive ? " is-live" : " is-off"}`}>
          <i aria-hidden="true" />
          {status.scalingActive && status.captureSize ? `${stateLabel} · ${status.captureSize}` : stateLabel}
        </span>
        <span className="cc-ls-profile-tag" title={profileLabel}>{profileLabel}</span>
      </div>

      <div className="cc-ls-info">
        <p className="cc-ls-summary" title={profileSummaryText(profile)}>
          {profileSummaryText(profile)}
        </p>
        {status.elevatedMismatch ? (
          <p className="cc-ls-warning">{lsLabel("Run without administrator privileges to control scaling from Aster.")}</p>
        ) : status.exclusiveFullscreen ? (
          <p className="cc-ls-warning">{lsLabel("Game is in Exclusive Fullscreen — switch to Borderless")}</p>
        ) : (
          <>
            <p className="cc-ls-borderless-note" title={lsLabel("Games must run in Borderless Windowed mode (not Exclusive Fullscreen).")}>
              {lsLabel("Requires Borderless Windowed mode (not Fullscreen)")}
            </p>
            {!canToggle ? (
              <p className="cc-ls-hint">{lsLabel("Launch a game to scale")}</p>
            ) : null}
          </>
        )}
      </div>

      <div className="cc-ls-preview-actions">
        <button
          type="button"
          className={`cc-ls-btn cc-ls-btn-primary${status.scalingActive ? " is-active" : ""}`}
          data-cc-widget-control="lossless-scale"
          disabled={busy || status.elevatedMismatch || !canToggle}
          aria-pressed={status.scalingActive}
          onClick={handleScale}
        >
          <AsterIcon name="lossless" />
          <span>{lsLabel(status.scalingActive ? "Disable" : "Enable")}</span>
        </button>

        <button
          type="button"
          className="cc-ls-btn cc-ls-btn-expand"
          data-cc-widget-control="lossless-options"
          onClick={expand}
        >
          <AsterIcon name="settings" />
          <span>{lsLabel("Options")}</span>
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
  const [focus, setFocus] = useState("lossless:scale");
  const [edit, setEdit] = useState<string | null>(null);
  const [choiceId, setChoiceId] = useState<string | undefined>();
  const [optionFocus, setOptionFocus] = useState("");
  const gridRef = useRef<HTMLDivElement>(null);

  const {
    status,
    session,
    profile,
    selectedProfile,
    setSelectedProfile,
    quickControls,
    busy,
    installDll,
  } = useLosslessScaling(true, !!choiceId);

  const columns = useGridColumns(gridRef, selectedProfile);
  const hasGame = !!session?.running.detected;
  const canToggle = status.scalingActive || hasGame;

  const items = useMemo<PageItem[]>(() => {
    if (!status.installed) {
      return [
        {
          id: "lossless:install",
          label: lsLabel("Install Lossless.dll"),
          detail: lsLabel("Requires Borderless Windowed mode (not Fullscreen)"),
          icon: "lossless",
          kind: "action",
          run: () => void installDll(),
        },
      ];
    }

    const profileOptions: PreferenceOption[] = status.profiles.map((entry) => ({
      id: entry.title,
      label: formatProfileTitle(entry.title),
    }));

    const base: PageItem[] = [
      {
        id: "lossless:scale",
        label: lsLabel(status.scalingActive ? "Stop scaling" : "Scale now"),
        detail: status.scalingActive
          ? lsLabel("Active")
          : canToggle
            ? lsLabel("Inactive")
            : lsLabel("Launch a game to scale"),
        icon: "lossless",
        kind: "action",
        active: status.scalingActive,
        disabled: !canToggle,
        run: () => {
          if (!canToggle) return;
          const targetActive = !status.scalingActive;
          const gameId = session?.running.detected ? session.game.id : undefined;
          if (!targetActive) {
            void triggerLosslessToggle(0, false);
            leave(() => {}, true);
            return;
          }
          if (!isControlCenterDetached() && gameId) {
            leave(() => {
              void (async () => {
                await resumeGameWindow(gameId);
                await triggerLosslessToggle(600, true, gameId);
              })();
            }, false);
            return;
          }
          leave(() => {
            void triggerLosslessToggle(500, true, gameId);
          }, true);
        },
      },
    ];

    if (profileOptions.length > 1) {
      base.push({
        id: "lossless:profile",
        label: lsLabel("Profile"),
        detail: formatProfileTitle(selectedProfile),
        icon: "gamepad",
        kind: "choice",
        value: selectedProfile,
        options: profileOptions,
        select: setSelectedProfile,
      });
    }

    const mapped: PageItem[] = quickControls.map((control) => {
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
  }, [status, session, canToggle, selectedProfile, setSelectedProfile, quickControls, leave, installDll]);

  const index = Math.max(0, items.findIndex((item) => item.id === focus));
  const selected = items[index];
  const editing = selected?.kind === "slider" && edit === selected.id;
  const openChoice = items.find((item): item is Extract<PageItem, { kind: "choice" }> =>
    item.kind === "choice" && item.id === choiceId,
  );

  const dismissChoice = () => {
    const id = choiceId;
    setChoiceId(undefined);
    if (id) {
      gridRef.current?.querySelector<HTMLButtonElement>(`[data-ls-option="${CSS.escape(id)}"]`)?.focus({ preventScroll: true });
    }
    return "silent" as const;
  };

  const openChoiceMenu = (item: Extract<PageItem, { kind: "choice" }>) => {
    setChoiceId(item.id);
    setOptionFocus(
      item.options.some((opt) => opt.id === item.value)
        ? item.value
        : item.options[0]?.id ?? "",
    );
    return "silent" as const;
  };

  const applyChoice = (value: string) => {
    openChoice?.select(value);
    return dismissChoice();
  };

  const activate = (item: PageItem) => {
    if (busy || (item.kind === "action" && item.disabled)) return;
    if (item.kind === "slider") {
      setEdit(edit === item.id ? null : item.id);
    } else if (item.kind === "choice") {
      if (choiceId === item.id) {
        dismissChoice();
      } else {
        openChoiceMenu(item);
      }
    } else {
      item.run();
    }
  };

  // Choice popover input layer (matches QuickSettingsControls' useQuickChoice)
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

  const stateLabel = lsLabel(status.scalingActive ? "Active" : "Inactive");

  return (
    <section className="cc-widget-page cc-ls-page" aria-label="Lossless Scaling">
      <div className="cc-widget-heading cc-ls-heading">
        <div>
          <h2>Lossless Scaling</h2>
          <p className="cc-ls-sub">{profileSummaryText(profile)}</p>
        </div>
        <div className="cc-ls-badges">
          <span className={`cc-ls-pill${status.scalingActive ? " is-live" : " is-off"}`}>
            <i aria-hidden="true" />
            {status.scalingActive && status.captureSize ? `${stateLabel} · ${status.captureSize}` : stateLabel}
          </span>
          {status.hotkey && <span className="cc-ls-hotkey">{status.hotkey}</span>}
        </div>
      </div>

      {status.elevatedMismatch ? (
        <p className="cc-ls-banner" role="alert">
          {lsLabel("Lossless Scaling is running as administrator")}
        </p>
      ) : status.exclusiveFullscreen ? (
        <p className="cc-ls-banner" role="alert">
          {lsLabel("Game is in Exclusive Fullscreen — switch to Borderless")}
        </p>
      ) : (
        <p className="cc-ls-banner is-info">
          {lsLabel("Games must run in Borderless Windowed mode (not Exclusive Fullscreen).")}
        </p>
      )}

      <div className="cc-quick-settings-grid cc-ls-grid" ref={gridRef}>
        {items.map((item, pos) => {
          const isFocused = pos === index;
          const isEditing = item.kind === "slider" && edit === item.id;
          const valueText = item.kind === "slider" ? item.scale.text(item.value) : undefined;
          const isDisabled = busy
            || (status.elevatedMismatch && item.id !== "lossless:profile")
            || (item.kind === "action" && !!item.disabled);
          const onItemFocus = () => {
            setFocus(item.id);
            if (edit !== item.id) setEdit(null);
          };
          const onItemActivate = () => {
            setFocus(item.id);
            activate(item);
          };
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
                aria-pressed={item.kind === "slider" ? isEditing : item.kind === "action" ? item.active : undefined}
                disabled={isDisabled}
                onFocus={onItemFocus}
                onClick={onItemActivate}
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
              onFocus={onItemFocus}
              onOpen={onItemActivate}
              onSelect={applyChoice}
              onDismiss={dismissChoice}
              trigger={renderTile}
            />
          ) : (
            <div key={item.id}>{renderTile()}</div>
          );
        })}
      </div>
    </section>
  );
}
