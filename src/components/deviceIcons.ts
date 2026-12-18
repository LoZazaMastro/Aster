import type { ShortcutIcon } from "./ShortcutGlyph";

/** Request 104: device-type icons, copied as they are from the Tabler outlines in the Shortcuts
 *  catalogue (src/assets/shortcuts, see its NOTICE), so the scan shows them without loading it. */
export const DEVICE_ICONS = {
  gamepad: ["Device Gamepad 2 (Outline)", 0, [["M12 5h3.5a5 5 0 0 1 0 10h-5.5l-4.015 4.227a2.3 2.3 0 0 1 -3.923 -2.035l1.634 -8.173a5 5 0 0 1 4.904 -4.019h3.4"],["M14 15l4.07 4.284a2.3 2.3 0 0 0 3.925 -2.023l-1.6 -8.232"],["M8 9v2"],["M7 10h2"],["M14 10h2"]]],
  keyboard: ["Keyboard (Outline)", 0, [["M2 8a2 2 0 0 1 2 -2h16a2 2 0 0 1 2 2v8a2 2 0 0 1 -2 2h-16a2 2 0 0 1 -2 -2l0 -8"],["M6 10l0 .01"],["M10 10l0 .01"],["M14 10l0 .01"],["M18 10l0 .01"],["M6 14l0 .01"],["M18 14l0 .01"],["M10 14l4 .01"]]],
  mouse: ["Mouse (Outline)", 0, [["M6 7a4 4 0 0 1 4 -4h4a4 4 0 0 1 4 4v10a4 4 0 0 1 -4 4h-4a4 4 0 0 1 -4 -4l0 -10"],["M12 7l0 4"]]],
  headphones: ["Headphones (Outline)", 0, [["M4 15a2 2 0 0 1 2 -2h1a2 2 0 0 1 2 2v3a2 2 0 0 1 -2 2h-1a2 2 0 0 1 -2 -2l0 -3"],["M15 15a2 2 0 0 1 2 -2h1a2 2 0 0 1 2 2v3a2 2 0 0 1 -2 2h-1a2 2 0 0 1 -2 -2l0 -3"],["M4 15v-3a8 8 0 0 1 16 0v3"]]],
  headset: ["Headset (Outline)", 0, [["M4 14v-3a8 8 0 1 1 16 0v3"],["M18 19c0 1.657 -2.686 3 -6 3"],["M4 14a2 2 0 0 1 2 -2h1a2 2 0 0 1 2 2v3a2 2 0 0 1 -2 2h-1a2 2 0 0 1 -2 -2v-3"],["M15 14a2 2 0 0 1 2 -2h1a2 2 0 0 1 2 2v3a2 2 0 0 1 -2 2h-1a2 2 0 0 1 -2 -2v-3"]]],
  speaker: ["Device Speaker (Outline)", 0, [["M5 5a2 2 0 0 1 2 -2h10a2 2 0 0 1 2 2v14a2 2 0 0 1 -2 2h-10a2 2 0 0 1 -2 -2l0 -14"],["M9 14a3 3 0 1 0 6 0a3 3 0 1 0 -6 0"],["M12 7l0 .01"]]],
  microphone: ["Microphone (Outline)", 0, [["M9 5a3 3 0 0 1 3 -3a3 3 0 0 1 3 3v5a3 3 0 0 1 -3 3a3 3 0 0 1 -3 -3l0 -5"],["M5 10a7 7 0 0 0 14 0"],["M8 21l8 0"],["M12 17l0 4"]]],
  phone: ["Device Mobile (Outline)", 0, [["M6 5a2 2 0 0 1 2 -2h8a2 2 0 0 1 2 2v14a2 2 0 0 1 -2 2h-8a2 2 0 0 1 -2 -2v-14"],["M11 4h2"],["M12 17v.01"]]],
  computer: ["Device Laptop (Outline)", 0, [["M3 19l18 0"],["M5 7a1 1 0 0 1 1 -1h12a1 1 0 0 1 1 1v8a1 1 0 0 1 -1 1h-12a1 1 0 0 1 -1 -1l0 -8"]]],
  watch: ["Device Watch (Outline)", 0, [["M6 9a3 3 0 0 1 3 -3h6a3 3 0 0 1 3 3v6a3 3 0 0 1 -3 3h-6a3 3 0 0 1 -3 -3v-6"],["M9 18v3h6v-3"],["M9 6v-3h6v3"]]],
  tv: ["Device Tv (Outline)", 0, [["M3 9a2 2 0 0 1 2 -2h14a2 2 0 0 1 2 2v9a2 2 0 0 1 -2 2h-14a2 2 0 0 1 -2 -2l0 -9"],["M16 3l-4 4l-4 -4"]]],
  printer: ["Printer (Outline)", 0, [["M17 17h2a2 2 0 0 0 2 -2v-4a2 2 0 0 0 -2 -2h-14a2 2 0 0 0 -2 2v4a2 2 0 0 0 2 2h2"],["M17 9v-4a2 2 0 0 0 -2 -2h-6a2 2 0 0 0 -2 2v4"],["M7 15a2 2 0 0 1 2 -2h6a2 2 0 0 1 2 2v4a2 2 0 0 1 -2 2h-6a2 2 0 0 1 -2 -2l0 -4"]]],
  other: ["Bluetooth (Outline)", 0, [["M7 8l10 8l-5 4l0 -16l5 4l-10 8"]]],
  wheel: ["Steering Wheel (Outline)", 0, [["M3 12a9 9 0 1 0 18 0a9 9 0 1 0 -18 0"],["M10 12a2 2 0 1 0 4 0a2 2 0 1 0 -4 0"],["M12 14l0 7"],["M10 12l-6.75 -2"],["M14 12l6.75 -2"]]],
  bluetooth: ["Bluetooth (Outline)", 0, [["M7 8l10 8l-5 4l0 -16l5 4l-10 8"]]],
  plus: ["Plus (Outline)", 0, [["M12 5l0 14"],["M5 12l14 0"]]],
} satisfies Record<string, ShortcutIcon>;