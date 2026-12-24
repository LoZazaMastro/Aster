import { Fragment } from "react";
import { xboxMark } from "../xboxMark";
import { AmazonGamesIcon } from "./AmazonGamesIcon";
import { siBattledotnet, siEa, siEpicgames, siItchdotio, siGogdotcom, siPlaystation, siSteam, siUbisoft } from "simple-icons";
import { HOME_BUTTONS, homeShortcutIndex } from "../homeShortcut";
import { useHomeShortcut, useInputDevice, usePadFamily, usePadProfile, type Device } from "../input";
import { padButtonLabel, padSystemLabel, type PadProfile } from "../padProfiles";
import type { Source } from "../types";
import xboxGuide from "../assets/kenney-input-prompts/xbox_guide.svg";
import playstation_button_color_cross from "../assets/kenney-input-prompts/playstation_button_color_cross.svg";
import playstation_button_color_circle from "../assets/kenney-input-prompts/playstation_button_color_circle.svg";
import playstation_button_color_square from "../assets/kenney-input-prompts/playstation_button_color_square.svg";
import playstation_button_color_triangle from "../assets/kenney-input-prompts/playstation_button_color_triangle.svg";
import playstation_trigger_l1 from "../assets/kenney-input-prompts/playstation_trigger_l1.svg";
import playstation_trigger_r1 from "../assets/kenney-input-prompts/playstation_trigger_r1.svg";
import playstation_trigger_l2 from "../assets/kenney-input-prompts/playstation_trigger_l2.svg";
import playstation_trigger_r2 from "../assets/kenney-input-prompts/playstation_trigger_r2.svg";
import playstation_dpad from "../assets/kenney-input-prompts/playstation_dpad.svg";
import playstation_stick_l from "../assets/kenney-input-prompts/playstation_stick_l.svg";
import playstation3_button_start from "../assets/kenney-input-prompts/playstation3_button_start.svg";
import playstation3_button_select from "../assets/kenney-input-prompts/playstation3_button_select.svg";
import playstation4_button_options from "../assets/kenney-input-prompts/playstation4_button_options.svg";
import playstation4_touchpad from "../assets/playstation4_touchpad_press.svg";
import playstation5_touchpad from "../assets/playstation5_touchpad_press.svg";
import playstation5_button_options from "../assets/kenney-input-prompts/playstation5_button_options.svg";

/** Goes in a stroked 24-unit svg. */
export const DOWNLOAD = <path d="M12 3.5v12M6.75 10.25 12 15.5l5.25-5.25M4.5 20.5h15" />;
/** Tabler «folder-symlink»: a game moving to another folder, on its page and on the Home. */
export const MOVE_ICON = <path d="M3 21v-4a3 3 0 0 1 3 -3h5M8 17l3 -3l-3 -3M3 11v-5a2 2 0 0 1 2 -2h4l3 3h7a2 2 0 0 1 2 2v8a2 2 0 0 1 -2 2h-8" />;
/** Tabler «shopping-bag», shared by Buy in Details and the corresponding search result. */
export const BAG_ICON = <path d="M6.331 8h11.339a2 2 0 0 1 1.977 2.304l-1.255 8.152a3 3 0 0 1 -2.966 2.544h-6.852a3 3 0 0 1 -2.965 -2.544l-1.255 -8.152a2 2 0 0 1 1.977 -2.304zM9 11v-5a3 3 0 0 1 6 0v5" />;

export type Button = "a" | "b" | "x" | "y" | "lb" | "rb" | "lt" | "rt" | "menu" | "home" | "view" | "dpad" | "dpadx" | "dpaddown" | "stick" | "r3" | "l3";

/** The keyboard's stand-in for each button (input.ts maps them). */
const KEY_CAP: Record<Button, string> = {
  a: "Enter", b: "Esc", x: "Z", y: "S", lb: "1", rb: "2", lt: "3", rt: "4",
  menu: "O", home: "Tab", view: "Esc", dpad: "←↑↓→", dpadx: "←→", dpaddown: "↓", stick: "←↑↓→", r3: "A", l3: "Caps",
};

const PS_FACE = { a: ["×", "Cross"], b: ["○", "Circle"], x: ["□", "Square"], y: ["△", "Triangle"] } as const;

export function useFaceLabels() {
  const device = useInputDevice();
  const family = usePadFamily();
  return (button: keyof typeof PS_FACE) => device === "keys" ? KEY_CAP[button] : padButtonLabel(family, button);
}

const PLAYSTATION = {
  a: [playstation_button_color_cross, PS_FACE.a[1]],
  b: [playstation_button_color_circle, PS_FACE.b[1]],
  x: [playstation_button_color_square, PS_FACE.x[1]],
  y: [playstation_button_color_triangle, PS_FACE.y[1]],
  lb: [playstation_trigger_l1, "L1"],
  rb: [playstation_trigger_r1, "R1"],
  lt: [playstation_trigger_l2, "L2"],
  rt: [playstation_trigger_r2, "R2"],
  dpad: [playstation_dpad, "D-pad"],
  dpadx: [playstation_dpad, "D-pad left and right"],
  dpaddown: [playstation_dpad, "D-pad down"],
  stick: [playstation_stick_l, "Left stick"],
} as const;

const PLAYSTATION_SYSTEM = {
  dualshock3: {
    menu: [playstation3_button_start, "Start"],
    view: [playstation3_button_select, "Select"],
  },
  dualshock4: {
    menu: [playstation4_button_options, "Options"],
    // Andrea, 14 Dec: on these pads the press of the touchpad does what View does, so that is the mark shown
    // (as Steam draws it: the touchpad's outline with the press ring), not Share or Create.
    view: [playstation4_touchpad, "Touchpad"],
  },
  dualsense: {
    menu: [playstation5_button_options, "Options"],
    view: [playstation5_touchpad, "Touchpad"],
  },
} as const;

export function Glyph({ b, size = 1, device, keyLabel }: { b: Button; size?: number; device?: Device; keyLabel?: string }) {
  const activeDevice = useInputDevice();
  const profile = usePadProfile();
  const shown = device ?? activeDevice;
  const shortcut = useHomeShortcut();
  if (b === "home" && shown === "pad" && shortcut) return <HomeShortcutGlyph profile={profile} index={shortcut} size={size} />;
  const key = shown === "keys" ? shown : `${profile.family}:${profile.model}:${profile.home}`;
  return <GlyphMark key={key} b={b} size={size} device={shown} profile={profile} keyLabel={keyLabel} />;
}

/** Request 104: the Home button of a given controller, whichever pad is in hand. It names the controller
 *  (device rows, the battery mark), so it stays the pad's own Home button when a combination opens Home. */
export function PadHomeGlyph({ profile, size = 1 }: { profile: PadProfile; size?: number }) {
  return <GlyphMark b="home" size={size} device="pad" profile={profile} />;
}

/** The pad's mouse and keyboard shortcut, in this pad's marks: Home + Start (Options, +), or with a Home
 *  combination its buttons + R1. */
export function PadControlShortcutGlyph({ profile, index, size = 1 }: { profile: PadProfile; index: number; size?: number }) {
  const combination = homeShortcutIndex(index) > 0;
  return <span style={{ display: "inline-flex", alignItems: "center", gap: ".28em" }}>
    {combination ? <HomeShortcutGlyph profile={profile} index={index} size={size} /> : <GlyphMark b="home" size={size} device="pad" profile={profile} />}
    <span>+</span>
    <GlyphMark b={combination ? "rb" : "menu"} size={size} device="pad" profile={profile} />
  </span>;
}

export function HomeShortcutGlyph({ profile, index, size = 1 }: { profile: PadProfile; index: number; size?: number }) {
  return <span style={{ display: "inline-flex", alignItems: "center", gap: ".28em" }}>
    {HOME_BUTTONS[homeShortcutIndex(index)].map((key, i) => <Fragment key={key}>
      {i > 0 && <span>+</span>}
      <GlyphMark b={key} size={size} device="pad" profile={profile} />
    </Fragment>)}
  </span>;
}

export function GlyphMark({ b, size, device, profile, keyLabel, compactFace }: { b: Button; size: number; device: Device; profile: PadProfile; keyLabel?: string; compactFace?: boolean }) {
  const appearance = { style: { "--g": size } as React.CSSProperties, "data-input-glyph": "" };
  const { family, model, home } = profile;
  if (device === "keys") {
    const keyClass = b === "home" || b === "view" ? `${b}-key` : b;
    return <KeyGlyph label={keyLabel ?? KEY_CAP[b]} size={size} keyClass={keyClass} />;
  }
  if (b === "r3" || b === "l3") {
    return <span className="glyph round" {...appearance} aria-label={family === "nintendo" ? (b === "r3" ? "Right stick" : "Left stick") : undefined}>
      <span style={{ fontSize: "90%" }}>{padButtonLabel(family, b)}</span>
    </span>;
  }
  if (b === "home" && model === "8bitdo-ultimate-2c-wireless") {
    return <span className="glyph round" {...appearance} role="img" aria-label="8BitDo Home">
      <svg viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
        <path d="M6.5 4h3v3h-3zM14.5 4h3v3h-3zM2.5 8h3v3h-3zM6.5 8h3v3h-3zM10.5 8h3v3h-3zM14.5 8h3v3h-3zM18.5 8h3v3h-3zM6.5 12h3v3h-3zM10.5 12h3v3h-3zM14.5 12h3v3h-3zM10.5 16h3v3h-3z" />
      </svg>
    </span>;
  }
  if (b === "home" && home === "xbox") {
    return <span className="glyph pad-glyph" {...appearance} role="img" aria-label="Xbox">
      <span className="glyph-guide-mark" style={{ maskImage: `url(${JSON.stringify(xboxGuide)})` }} />
    </span>;
  }

  if (family === "playstation" && b === "home") {
    return (
      <span className="glyph pad-glyph" {...appearance}>
        <svg role="img" aria-label="PlayStation" viewBox="0 0 24 24" fill="white">
          <path d={siPlaystation.path} />
        </svg>
      </span>
    );
  }

  const systemButtons = model === "dualshock3" || model === "dualshock4"
    ? PLAYSTATION_SYSTEM[model]
    : PLAYSTATION_SYSTEM.dualsense;
  if (family === "playstation" && b !== "home") {
    const [url, label] = b === "menu" || b === "view" ? systemButtons[b] : PLAYSTATION[b];
    return <img className="glyph pad-glyph" {...appearance} src={url} alt={label} draggable={false} />;
  }

  if (compactFace && (b === "a" || b === "b")) {
    const label = padButtonLabel(family, b);
    // The tiny call buttons need the same optical centre for the ring and cap height in every theme.
    const path = label === "A"
      ? "M6 13.5 8.6 6h2.3l2.6 7.5h-2l-.38-1.42H8.36L8 13.5ZM8.81 10.51h1.87L9.74 7.36Z"
      : "M6.8 6h3.4q2.25 0 2.25 2.07 0 1.23-1.19 1.54 1.41.28 1.41 1.84 0 2.05-2.31 2.05H6.8Zm1.8 1.45v1.51h1.4q.78 0 .78-.74 0-.77-.8-.77ZM8.6 10.34v1.7h1.51q.88 0 .88-.85 0-.85-.88-.85Z";
    return <span className={"glyph face compact-face" + (family === "nintendo" ? "" : " " + b)} {...appearance}>
      <svg viewBox="0 0 19.5 19.5" role="img" aria-label={label} fill="currentColor">
        <title>{label}</title>
        <circle cx="9.75" cy="9.75" r="9" stroke="currentColor" strokeWidth="1.5" fill="none" />
        <path fillRule="evenodd" d={path} />
      </svg>
    </span>;
  }
  if (b === "a" || b === "b" || b === "x" || b === "y") {
    return (
      <span className={family === "nintendo" ? "glyph face" : `glyph face ${b}`} {...appearance}>
        {padButtonLabel(family, b)}
      </span>
    );
  }
  if (b === "lb" || b === "rb") {
    return <span className="glyph bumper" {...appearance}>{padButtonLabel(family, b)}</span>;
  }
  if (b === "lt" || b === "rt") {
    return <span className={`glyph trigger ${b}`} {...appearance}>{padButtonLabel(family, b)}</span>;
  }
  if (b === "menu" || b === "view") {
    const label = padSystemLabel(profile, b);
    if (label) return <span className="glyph round" {...appearance}>{label}</span>;
  }
  const icon = {
    home: <path d="m3 11 9-7 9 7v8a1 1 0 0 1-1 1h-5v-6H9v6H4a1 1 0 0 1-1-1z" />,
    menu: <path d="M5 7h14M5 12h14M5 17h14" />,
    view: <><rect x="4" y="5" width="11" height="9" rx="1.5" /><rect x="9" y="10" width="11" height="9" rx="1.5" /></>,
    dpad: <path d="M9.5 3h5v6.5H21v5h-6.5V21h-5v-6.5H3v-5h6.5z" />,
    // Left and right only: the cross with its two side arms filled.
    dpadx: <><path d="M9.5 3h5v6.5H21v5h-6.5V21h-5v-6.5H3v-5h6.5z" /><path d="M4.5 11h5v2h-5zM14.5 11h5v2h-5z" fill="currentColor" stroke="none" /></>,
    // Down only: the cross with its lower arm filled.
    dpaddown: <><path d="M9.5 3h5v6.5H21v5h-6.5V21h-5v-6.5H3v-5h6.5z" /><path d="M11 14.5h2v5h-2z" fill="currentColor" stroke="none" /></>,
    stick: <><circle cx="12" cy="12" r="8" /><circle cx="12" cy="12" r="3.5" /></>,
  }[b];
  return (
    <span className="glyph round" {...appearance}>
      <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
        {icon}
      </svg>
    </span>
  );
}

const BRAND: Partial<Record<Source, { path: string }>> = {
  steam: siSteam,
  epic: siEpicgames,
  gog: siGogdotcom,
  ubisoft: siUbisoft,
  ea: siEa,
  battlenet: siBattledotnet,
  itch: siItchdotio,
};

export function SourceIcon({ source }: { source: Source }) {
  if (source === "amazon") return <AmazonGamesIcon />;
  const brand = BRAND[source];
  return (
    <svg className="source-icon" viewBox="0 0 24 24" fill="currentColor" aria-hidden>
      {brand ? (
        <path d={brand.path} />
      ) : source === "xbox" ? (
        // Not in the icon set, which dropped Microsoft's marks.
        <path d={xboxMark} />
      ) : (
        <path d="M12 2.5l2.6 6.1 6.6.6-5 4.4 1.5 6.5L12 16.7l-5.7 3.4 1.5-6.5-5-4.4 6.6-.6z" />
      )}
    </svg>
  );
}

export const GEAR = (
  <>
    <circle cx="12" cy="12" r="3" />
    <path d="M19.4 15a1.7 1.7 0 0 0 .3 1.8l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-1.8-.3 1.7 1.7 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1.1-1.5 1.7 1.7 0 0 0-1.8.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0 .3-1.8 1.7 1.7 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.5-1.1 1.7 1.7 0 0 0-.3-1.8l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.8.3H9a1.7 1.7 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1 1.5 1.7 1.7 0 0 0 1.8-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.8V9a1.7 1.7 0 0 0 1.5 1H21a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1z" />
  </>
);

function KeyGlyph({ label, size = 1, keyClass }: { label: React.ReactNode; size?: number; keyClass?: string }) {
  return <span className={`glyph key${keyClass ? " " + keyClass : ""}`} style={{ "--g": size } as React.CSSProperties}
    data-input-glyph="">{label}</span>;
}

/** Tabler Brand Windows (Filled), inline so the keyboard hint never loads the shortcut catalogue. */
export function WindowsKeyGlyph() {
  return <KeyGlyph keyClass="home-key" label={<svg role="img" aria-label="Windows" width="1.5em" height="1.5em"
    viewBox="0 0 24 24" fill="currentColor">
    <path d="M21 13v5c0 1.57 -1.248 2.832 -2.715 2.923l-.113 .003l-.042 .018a1 1 0 0 1 -.336 .056l-.118 -.008l-4.676 -.585v-7.407zm-10 0v7.157l-5.3 -.662c-1.514 -.151 -2.7 -1.383 -2.7 -2.895v-3.6zm0 -9.158v7.158h-8v-3.6c0 -1.454 1.096 -2.648 2.505 -2.87zm10 2.058v5.1h-8v-7.409l4.717 -.589c1.759 -.145 3.283 1.189 3.283 2.898" />
  </svg>} />;
}

/** Replaces the translated {button} placeholder with a live button glyph or a keyboard shortcut. */
export function GlyphText({ text, button, windowsKey }: { text: string; button: Button | readonly string[]; windowsKey?: boolean }) {
  const [before, after = ""] = text.split("{button}");
  const combination = typeof button !== "string";
  return <>{before}<span className="glyph-inline" data-key-combination={combination || undefined}>
    {combination ? button.map((label, index) => <Fragment key={label}>
      {index > 0 && <span>+</span>}<KeyGlyph label={label} />
    </Fragment>) : windowsKey ? <WindowsKeyGlyph /> : <Glyph b={button} />}
  </span>{after}</>;
}
