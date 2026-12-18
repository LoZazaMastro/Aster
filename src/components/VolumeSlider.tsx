import { sliderSound } from "../sound";
import { useSurfaceSuspended } from "../surface";
import { stickLevels } from "../rightStick";
import { useImperativeHandle, useLayoutEffect, useRef, type ComponentPropsWithRef, type CSSProperties } from "react";
import "./volume-slider.css";

type VolumeSliderProps = Omit<ComponentPropsWithRef<"input">, "type" | "min" | "value" | "onChange" | "aria-label" | "style"> & {
  value: number;
  label: string;
  focused?: boolean;
  directFocused?: boolean;
  onChange: (value: number) => void;
  onDirectChange?: (value: number) => void;
};

export function VolumeSlider({ value, label, focused, directFocused, onChange, onDirectChange, ref, className = "", max = 100, step = 1, ...props }: VolumeSliderProps) {
  const suspended = useSurfaceSuspended();
  const limit = Number(max);
  const safeMax = Number.isFinite(limit) && limit > 0 ? limit : 100;
  const current = Number.isFinite(value) ? Math.min(safeMax, Math.max(0, value)) : 0;
  const node = useRef<HTMLInputElement>(null);
  useImperativeHandle(ref, () => node.current!, []);
  useLayoutEffect(() => {
    const input = node.current;
    if (!input) return;
    stickLevels.set(input, (direction) => {
      const delta = Number(step) > 0 ? Number(step) : 1;
      const next = Math.min(safeMax, Math.max(0, Number((current + (direction === "right" ? delta : -delta)).toFixed(6))));
      if (next === current) return;
      sliderSound(current, next, safeMax);
      (onDirectChange ?? onChange)(next);
    });
    return () => { stickLevels.delete(input); };
  }, [current, step, safeMax, onChange, onDirectChange]);
  const style = { "--volume-fill": (100 * current / safeMax) + "%" } as CSSProperties;
  return <input {...props} ref={node} data-stick-focused={suspended ? false : directFocused} className={("volume-slider" + (focused ? " is-slider-focused " : " ") + className).trim()}
    type="range" min={0} max={safeMax} step={step} value={current} style={style} aria-label={label}
    onChange={(event) => {
      const next = Number(event.currentTarget.value);
      sliderSound(current, next, safeMax);
      onChange(next);
    }} />;
}
