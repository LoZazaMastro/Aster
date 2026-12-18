import { motion, type Variants } from "motion/react";
import { useId, type ComponentPropsWithoutRef, type CSSProperties } from "react";
import { ACCENTS } from "../aster";
import { t } from "../i18n";
import type { ThemeMode } from "../types";
import "./setup-extras.css";

export const appearanceThemes = [["dark", "Dark"], ["light", "Light"]] as const;
export const appearanceAccents = [...ACCENTS.filter(([, color]) => color === ""), ...ACCENTS.filter(([, color]) => color !== "")];
export const themeChoice = (theme: ThemeMode) => `theme:${theme}`;
export const accentChoice = (color: string) => `accent:${color}`;

type Binding = Pick<ComponentPropsWithoutRef<"button">, "className" | "onClick" | "onFocus" | "onPointerMove">;
type Controls = { bind: (id: string) => Binding; variants?: Variants };

export function ThemeCards({ value, bind, variants }: Controls & { value: ThemeMode }) {
  return <motion.div className="setup-theme-options" role="group" aria-label={t("Theme")} variants={variants}>
    {appearanceThemes.map(([theme, label]) => {
      const { className, ...events } = bind(themeChoice(theme));
      return <button type="button" key={theme} data-theme={theme} data-appearance-choice={themeChoice(theme)}
        className={`setup-theme-option ${className ?? ""}`} aria-pressed={theme === value} {...events}>
        <span className="setup-theme-preview" aria-hidden="true">
          <span className="setup-theme-preview-bar"><i /><i /><i /></span>
          <span className="setup-theme-preview-hero" />
          <span className="setup-theme-preview-row"><i /><i /><i /></span>
        </span>
        <span>{t(label)}</span>
      </button>;
    })}
  </motion.div>;
}

export function AccentSwatches({ value, bind, variants }: Controls & { value: string }) {
  const tooltip = useId();
  return <motion.div className="setup-accent-options" role="group" aria-label={t("Accent color")} variants={variants}>
    <span className="setup-appearance-accent-label">{t("Accent color")}</span>
    {appearanceAccents.map(([label, color]) => {
      const { className, ...events } = bind(accentChoice(color));
      const auto = color === "";
      const button = <button type="button" key={label}
        className={`setup-accent-option${auto ? " is-automatic" : ""} ${className ?? ""}`}
        style={auto ? undefined : { "--setup-swatch": color } as CSSProperties}
        data-appearance-choice={accentChoice(color)}
        aria-label={t(label)} aria-pressed={color === value} aria-describedby={auto ? tooltip : undefined} {...events} />;
      return auto ? <span className="setup-auto-accent" key={label}>{button}
        <span id={tooltip} role="tooltip" className="setup-accent-tooltip">{t("Uses a color from the artwork currently shown.")}</span>
      </span> : button;
    })}
  </motion.div>;
}
