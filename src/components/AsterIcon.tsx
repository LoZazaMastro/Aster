import { xboxMark } from "../xboxMark";
import { siDiscord, siNetflix, siSpotify, siSteam, siStremio, siTwitch, siYoutube, siYoutubemusic } from "simple-icons";

const paths: Record<string, string> = {
  play: "M7 3l14 9-14 9z",
  pause: "M7 4h3v16H7zM15 4h3v16h-3z",
  mark: "M12 2l1.9 7.3L21 6l-4.8 6 4.8 6-7.1-3.3L12 22l-1.9-7.3L3 18l4.8-6L3 6l7.1 3.3L12 2Z",
  home: "M3 11l9-7 9 7v9h-6v-6H9v6H3Z",
  library: "M4 4h3v16H4zM10 4h3v16h-3zM16 5l3-1 4 15-3 1z",
  apps: "M4 4h6v6H4zM14 4h6v6h-6zM4 14h6v6H4zM14 14h6v6h-6z",
  music: "M9 18V6l12-3v12M9 9l12-3M9 18c0 1.1-1.3 2-3 2s-3-.9-3-2 1.3-2 3-2 3 .9 3 2Zm12-3c0 1.1-1.3 2-3 2s-3-.9-3-2 1.3-2 3-2 3 .9 3 2Z",
  artist: "M12 12a4 4 0 1 0 0-8 4 4 0 0 0 0 8Zm-7 8v-1a6 6 0 0 1 6-6h2a6 6 0 0 1 6 6v1",
  video: "M3 5h18v14H3zM10 9l5 3-5 3Z",
  collection: "M3 7h7l2 2h9v11H3ZM5 4h12",
  // Tabler «stack-2»: every notice, all categories together (Andrea, 14 Dec: not the folder).
  allNotices: "M12 4l-8 4l8 4l8 -4l-8 -4M4 12l8 4l8 -4M4 16l8 4l8 -4",
  link: "m9 15 6-6m-4-1 2-2a4.2 4.2 0 0 1 6 6l-2 2m-4 2-2 2a4.2 4.2 0 0 1-6-6l2-2",
  // Tabler «Device Gamepad 2» (outline), as Andrea asked on 9 Dec: the same drawing as deviceIcons.ts.
  gamepad: "M12 5h3.5a5 5 0 0 1 0 10h-5.5l-4.015 4.227a2.3 2.3 0 0 1 -3.923 -2.035l1.634 -8.173a5 5 0 0 1 4.904 -4.019h3.4 M14 15l4.07 4.284a2.3 2.3 0 0 0 3.925 -2.023l-1.6 -8.232 M8 9v2 M7 10h2 M14 10h2",
  plug: "M9 3v5m6-5v5M6 8h12v2a6 6 0 0 1-6 6 6 6 0 0 1-6-6V8Zm6 8v5",
  activity: "M3 12h4l2-6 4 12 3-9 2 3h3",
  // Tabler «Cpu» (outline), for the CPU page of the emulator options.
  cpu: "M5 6a1 1 0 0 1 1 -1h12a1 1 0 0 1 1 1v12a1 1 0 0 1 -1 1h-12a1 1 0 0 1 -1 -1z M9 9h6v6h-6z M3 10h2 M3 14h2 M10 3v2 M14 3v2 M21 10h-2 M21 14h-2 M14 21v-2 M10 21v-2",
  battery: "M5 7h12a2 2 0 0 1 2 2v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V9a2 2 0 0 1 2-2Zm16 3v4M7 10v4",
  weather: "M7 18a4 4 0 1 1 .9-7.9A5 5 0 0 1 18 11a3.5 3.5 0 0 1 0 7ZM3 5h1m3-3v2m5 2h-1",
  weatherLocation: "M20 10c0 5-8 11-8 11s-8-6-8-11a8 8 0 1 1 16 0ZM12 13a3 3 0 1 0 0-6 3 3 0 0 0 0 6Z",
  weatherWind: "M3 8h12a2.5 2.5 0 1 0-2.5-2.5M2 12h17a2.5 2.5 0 1 0-2.5-2.5M4 16h10a2.5 2.5 0 1 1-2.5 2.5",
  weatherHumidity: "M12 3c3 4.5 6 7.6 6 11a6 6 0 0 1-12 0c0-3.4 3-6.5 6-11Zm-3 11a3 3 0 0 0 3 3",
  weatherVisibility: "M2 12s3.5-6 10-6 10 6 10 6-3.5 6-10 6-10-6-10-6Zm13 0a3 3 0 1 0-6 0 3 3 0 0 0 6 0Z",
  weatherSunrise: "M3 17h18M5 21h14m-12-4a5 5 0 0 1 10 0m-5-7V3m-3 3 3-3 3 3M4 12l1.5 1.5M20 12l-1.5 1.5",
  weatherSunset: "M3 17h18M5 21h14m-12-4a5 5 0 0 1 10 0m-5-14v7m-3-3 3 3 3-3M4 12l1.5 1.5M20 12l-1.5 1.5",
  news: "M4 4h13v16H4zM7 8h7M7 12h7M7 16h4M17 9h3v11h-3",
  notifications: "M18 8a6 6 0 0 0-12 0c0 6-2 7-2 8h16c0-1-2-2-2-8M10 20a2 2 0 0 0 4 0",
  download: "M12 3v12m-5-5 5 5 5-5M4 17v4h16v-4",
  trash: "M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13M10 10v7m4-7v7",
  search: "M15.5 15.5 20 20M17 10.5a6.5 6.5 0 1 1-13 0 6.5 6.5 0 0 1 13 0Z",
  settings: "M19.4 15a1.7 1.7 0 0 0 .3 1.8l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-1.8-.3 1.7 1.7 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1.1-1.5 1.7 1.7 0 0 0-1.8.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0 .3-1.8 1.7 1.7 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.5-1.1 1.7 1.7 0 0 0-.3-1.8l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.8.3 1.7 1.7 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1.1 1.5 1.7 1.7 0 0 0 1.8-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.8 1.7 1.7 0 0 0 1.5 1H21a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1zM15 12a3 3 0 1 1-6 0 3 3 0 0 1 6 0Z",
  language: "M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0ZM3 12h18M12 3c-2.2 2.5-3.5 5.5-3.5 9s1.3 6.5 3.5 9c2.2-2.5 3.5-5.5 3.5-9S14.2 5.5 12 3Z",
  layoutDefault: "M4 5h16v14H4zM7 9h10m-10 6h10M10 8v2m4 4v2",
  layoutWide: "M3 5h18v14H3zM3 9h18M3 15h18",
  layoutFull: "M3 5h18v14H3zM9 8H6v3m9-3h3v3m-9 5H6v-3m9 3h3v-3",
  audio: "M4 9h4l5-4v14l-5-4H4zM16 9c2 2 2 4 0 6m3-9c4 3 4 9 0 12",
  // Tabler outlines supplied by Shortcuts, under the existing Shortcuts icon notice.
  palette: "M12 21a9 9 0 0 1 0 -18c4.97 0 9 3.582 9 8c0 1.06 -.474 2.078 -1.318 2.828c-.844 .75 -1.989 1.172 -3.182 1.172h-2.5a2 2 0 0 0 -1 3.75a1.3 1.3 0 0 1 -1 2.25 M7.5 10.5a1 1 0 1 0 2 0a1 1 0 1 0 -2 0 M11.5 7.5a1 1 0 1 0 2 0a1 1 0 1 0 -2 0 M15.5 10.5a1 1 0 1 0 2 0a1 1 0 1 0 -2 0",
  photo: "M15 8h.01 M3 6a3 3 0 0 1 3 -3h12a3 3 0 0 1 3 3v12a3 3 0 0 1 -3 3h-12a3 3 0 0 1 -3 -3v-12 M3 16l5 -5c.928 -.893 2.072 -.893 3 0l5 5 M14 14l1 -1c.928 -.893 2.072 -.893 3 0l3 3",
  photoSearch: "M15 8h.01 M11.5 21h-5.5a3 3 0 0 1 -3 -3v-12a3 3 0 0 1 3 -3h12a3 3 0 0 1 3 3v5.5 M15 18a3 3 0 1 0 6 0a3 3 0 1 0 -6 0 M20.2 20.2l1.8 1.8 M3 16l5 -5c.928 -.893 2.072 -.893 3 0l2 2",
  typography: "M4 20l3 0 M14 20l7 0 M6.9 15l6.9 0 M10.2 6.3l5.8 13.7 M5 20l6 -16l2 0l7 16",
  panorama: "M4.338 5.53c5.106 1.932 10.211 1.932 15.317 0a1 1 0 0 1 1.345 .934v11c0 .692 -.692 1.2 -1.34 .962c-5.107 -1.932 -10.214 -1.932 -15.321 0c-.648 .246 -1.339 -.242 -1.339 -.935v-11.027a1 1 0 0 1 1.338 -.935l0 .001",
  "picture-in-picture": "M11 19H5a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2v4 M15 14h5a1 1 0 0 1 1 1v3a1 1 0 0 1-1 1h-5a1 1 0 0 1-1-1v-3a1 1 0 0 1 1-1Z",
  square: "M3 5a2 2 0 0 1 2 -2h14a2 2 0 0 1 2 2v14a2 2 0 0 1 -2 2h-14a2 2 0 0 1 -2 -2v-14",
  portrait: "M5 5a2 2 0 0 1 2 -2h10a2 2 0 0 1 2 2v14a2 2 0 0 1 -2 2h-10a2 2 0 0 1 -2 -2l0 -14",
  books: "M5 5a1 1 0 0 1 1 -1h2a1 1 0 0 1 1 1v14a1 1 0 0 1 -1 1h-2a1 1 0 0 1 -1 -1l0 -14 M9 5a1 1 0 0 1 1 -1h2a1 1 0 0 1 1 1v14a1 1 0 0 1 -1 1h-2a1 1 0 0 1 -1 -1l0 -14 M5 8h4 M9 16h4 M13.803 4.56l2.184 -.53c.562 -.135 1.133 .19 1.282 .732l3.695 13.418a1.02 1.02 0 0 1 -.634 1.219l-.133 .041l-2.184 .53c-.562 .135 -1.133 -.19 -1.282 -.732l-3.695 -13.418a1.02 1.02 0 0 1 .634 -1.219l.133 -.041 M14 9l4 -1 M16 16l3.923 -.98",
  dim: "M9 12a3 3 0 1 0 6 0a3 3 0 1 0 -6 0 M12 5l0 .01 M17 7l0 .01 M19 12l0 .01 M17 17l0 .01 M12 19l0 .01 M7 17l0 .01 M5 12l0 .01 M7 7l0 .01",
  coverDetails: "M4 6a2 2 0 0 1 2 -2h12a2 2 0 0 1 2 2v12a2 2 0 0 1 -2 2h-12a2 2 0 0 1 -2 -2l0 -12 M4 12h8 M12 15h8 M12 9h8 M12 4v16",
  clock: "M3 12a9 9 0 1 0 18 0a9 9 0 0 0 -18 0 M12 7v5l3 3",
  calendar: "M4 7a2 2 0 0 1 2 -2h12a2 2 0 0 1 2 2v12a2 2 0 0 1 -2 2h-12a2 2 0 0 1 -2 -2v-12 M16 3v4 M8 3v4 M4 11h16 M11 15h1 M12 15v3",
  screensaver: "M13 16h-9a1 1 0 0 1 -1 -1v-10a1 1 0 0 1 1 -1h16a1 1 0 0 1 1 1v8 M17 17v5 M21 17v5 M7 20h6 M9 16v4",
  libraryRefresh: "M20 11a8.1 8.1 0 0 0 -15.5 -2m-.5 -4v4h4 M4 13a8.1 8.1 0 0 0 15.5 2m.5 4v-4h-4",
  hidden: "M10.585 10.587a2 2 0 0 0 2.829 2.828 M16.681 16.673a8.717 8.717 0 0 1 -4.681 1.327c-3.6 0 -6.6 -2 -9 -6c1.272 -2.12 2.712 -3.678 4.32 -4.674m2.86 -1.146a9.055 9.055 0 0 1 1.82 -.18c3.6 0 6.6 2 9 6c-.666 1.11 -1.379 2.067 -2.138 2.87 M3 3l18 18",
  addGame: "M14 3v4a1 1 0 0 0 1 1h4 M17 21h-10a2 2 0 0 1 -2 -2v-14a2 2 0 0 1 2 -2h7l5 5v11a2 2 0 0 1 -2 2 M12 11l0 6 M9 14l6 0",
  portraitSearch: "M12 21h-4a2 2 0 0 1 -2 -2v-14a2 2 0 0 1 2 -2h8a2 2 0 0 1 2 2v6 M15 18a3 3 0 1 0 6 0a3 3 0 1 0 -6 0 M20.2 20.2l1.8 1.8 M11 4h2 M12 17v.01",
  storeBadge: "M3 21l18 0 M3 7v1a3 3 0 0 0 6 0v-1m0 1a3 3 0 0 0 6 0v-1m0 1a3 3 0 0 0 6 0v-1h-18l2 -4h14l2 4 M5 21l0 -10.15 M19 21l0 -10.15 M9 21v-4a2 2 0 0 1 2 -2h2a2 2 0 0 1 2 2v4",
  trophy: "M8 21h8M12 17v4M7 4h10v6a5 5 0 0 1-10 0V4ZM7 6H4a3 3 0 0 0 3 4M17 6h3a3 3 0 0 1-3 4",
  favorite: "M12 17.75l-6.172 3.245l1.179 -6.873l-5 -4.867l6.9 -1l3.086 -6.253l3.086 6.253l6.9 1l-5 4.867l1.179 6.873l-6.158 -3.245",
  emulator: "M5 6a1 1 0 0 1 1 -1h12a1 1 0 0 1 1 1v12a1 1 0 0 1 -1 1h-12a1 1 0 0 1 -1 -1l0 -12 M8 10v-2h2m6 6v2h-2m-4 0h-2v-2m8 -4v-2h-2 M3 10h2 M3 14h2 M10 3v2 M14 3v2 M21 10h-2 M21 14h-2 M14 21v-2 M10 21v-2",
  graphicsCard: "M4 6h16a1 1 0 0 1 1 1v8a1 1 0 0 1 -1 1H4z M2 4v14m2-4H2m6 2v3h8v-3m-4-3a2.5 2.5 0 1 1 0-5 2.5 2.5 0 0 1 0 5m5-3h1",
  memoryModule: "M3 8a1 1 0 0 1 1-1h16a1 1 0 0 1 1 1v8H3z M6 16v2m4-2v2m4-2v2m4-2v2M7 10v3m5-3v3m5-3v3",
  networkLink: "M9 4h6v5H9z M3 15h6v5H3z M15 15h6v5h-6z M12 9v3m-6 3v-3h12v3",
  diskDrive: "M6 5h12a2 2 0 0 1 2 1.5l2 7.5v3a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2v-3l2-7.5A2 2 0 0 1 6 5z M2 14h20m-4 2.5h.01M15 16.5h.01",
  audioWave: "M21 12h-2c-.894 0 -1.662 -.857 -1.761 -2c-.296 -3.45 -.749 -6 -2.749 -6s-2.5 3.582 -2.5 8s-.5 8 -2.5 8s-2.452 -2.547 -2.749 -6c-.1 -1.147 -.867 -2 -1.763 -2h-2",
  mediaIcons: "M3 6.5a3.5 3.5 0 1 0 7 0a3.5 3.5 0 1 0 -7 0 M2.5 21h8l-4 -7l-4 7 M14 3l7 7 M14 10l7 -7 M14 14h7v7h-7l0 -7",
  seek: "M7 8l-4 4l4 4 M17 8l4 4l-4 4 M3 12l18 0",
  shoulderSeek: "M4 5v14l12 -7l-12 -7 M20 5l0 14",
  subtitles: "M18 5a3 3 0 0 1 3 3v8a3 3 0 0 1 -3 3h-12a3 3 0 0 1 -3 -3v-8a3 3 0 0 1 3 -3l12 0 M7 15h5 M15 15h2 M17 12h-3 M11 12h-1",
  interfaceSounds: "M10 5a2 2 0 0 1 4 0a7 7 0 0 1 4 6v3a4 4 0 0 0 2 3h-16a4 4 0 0 0 2 -3v-3a7 7 0 0 1 4 -6 M9 17v1a3 3 0 0 0 6 0v-1 M21 6.727a11.05 11.05 0 0 0 -2.794 -3.727 M3 6.727a11.05 11.05 0 0 1 2.792 -3.727",
  bell: "M10 5a2 2 0 1 1 4 0a7 7 0 0 1 4 6v3a4 4 0 0 0 2 3h-16a4 4 0 0 0 2 -3v-3a7 7 0 0 1 4 -6M9 17v1a3 3 0 0 0 6 0v-1",
  restore: "M3.06 13a9 9 0 1 0 .49 -4.087M3 4.001v5h5M12 12m-1 0a1 1 0 1 0 2 0a1 1 0 1 0 -2 0",
  refreshRate: "M3 5a1 1 0 0 1 1 -1h16a1 1 0 0 1 1 1v10a1 1 0 0 1 -1 1h-16a1 1 0 0 1 -1 -1l0 -10 M7 20h10 M9 16v4 M15 16v4 M9 12v-4 M12 12v-1 M15 12v-2 M12 12v-1",
  hdr: "M3 16v-8 M7 8v8 M3 12h4 M10 8v8h2a2 2 0 0 0 2 -2v-4a2 2 0 0 0 -2 -2h-2 M17 12h2a2 2 0 1 0 0 -4h-2v8m4 0l-3 -4",
  film: "M4 6a2 2 0 0 1 2 -2h12a2 2 0 0 1 2 2v12a2 2 0 0 1 -2 2h-12a2 2 0 0 1 -2 -2l0 -12 M8 4l0 16 M16 4l0 16 M4 8l4 0 M4 16l4 0 M4 12l16 0 M16 8l4 0 M16 16l4 0",
  newsSources: "M4 19a1 1 0 1 0 2 0a1 1 0 1 0 -2 0 M4 4a16 16 0 0 1 16 16 M4 11a9 9 0 0 1 9 9",
  temperature: "M10 13.5a4 4 0 1 0 4 0v-8.5a2 2 0 0 0 -4 0v8.5 M10 9l4 0",
  // Shortcuts Tabler pack, «Arcade» (brand-apple-arcade-outline): the Emulation section's icon, as Andrea chose on 8 Dec.
  arcade: "M10 5a2 2 0 1 0 4 0a2 2 0 1 0 -4 0 M20 12.5v4.75a.734 .734 0 0 1 -.055 .325a.704 .704 0 0 1 -.348 .366l-5.462 2.58a5 5 0 0 1 -4.27 0l-5.462 -2.58a.705 .705 0 0 1 -.401 -.691l0 -4.75 M4.431 12.216l5.634 -2.332a5.065 5.065 0 0 1 3.87 0l5.634 2.332a.692 .692 0 0 1 .028 1.269l-5.462 2.543a5.064 5.064 0 0 1 -4.27 0l-5.462 -2.543a.691 .691 0 0 1 .028 -1.27 M12 7l0 6",
  desktopMode: "M3 5a1 1 0 0 1 1 -1h16a1 1 0 0 1 1 1v10a1 1 0 0 1 -1 1h-16a1 1 0 0 1 -1 -1v-10 M7 20h10 M9 16v4 M15 16v4",
  gamingMode: "M12 5h3.5a5 5 0 0 1 0 10h-5.5l-4.015 4.227a2.3 2.3 0 0 1 -3.923 -2.035l1.634 -8.173a5 5 0 0 1 4.904 -4.019h3.4 M14 15l4.07 4.284a2.3 2.3 0 0 0 3.925 -2.023l-1.6 -8.232 M8 9v2 M7 10h2 M14 10h2",
  emulatorGamepad: "M2 8a2 2 0 0 1 2 -2h16a2 2 0 0 1 2 2v8a2 2 0 0 1 -2 2h-16a2 2 0 0 1 -2 -2l0 -8 M6 12h4m-2 -2v4 M15 11l0 .01 M18 13l0 .01",
  hiddenDesktop: "M8 4h12a1 1 0 0 1 1 1v10a1 1 0 0 1 -1 1m-4 0h-12a1 1 0 0 1 -1 -1v-10a1 1 0 0 1 1 -1 M7 20h10 M9 16v4 M15 16v4 M3 3l18 18",
  startupScreen: "M12.5 16h-8.5a1 1 0 0 1 -1 -1v-10a1 1 0 0 1 1 -1h16a1 1 0 0 1 1 1v8 M7 20h4 M9 16v4 M20 21l2 -2l-2 -2 M17 17l-2 2l2 2",
  startupLogo: "M15 8h.01 M11 20h-4a3 3 0 0 1 -3 -3v-10a3 3 0 0 1 3 -3h10a3 3 0 0 1 3 3v4 M4 15l4 -4c.928 -.893 2.072 -.893 3 0l3 3 M14 14l1 -1c.31 -.298 .644 -.497 .987 -.596 M18.42 15.61a2.1 2.1 0 0 1 2.97 2.97l-3.39 3.42h-3v-3l3.42 -3.39",
  startupMotion: "M9.183 6.117a6 6 0 1 0 4.511 3.986 M14.813 17.883a6 6 0 1 0 -4.496 -3.954",
  startupIntensity: "M4 10a2 2 0 1 0 4 0a2 2 0 0 0 -4 0 M6 4v4 M6 12v8 M10 16a2 2 0 1 0 4 0a2 2 0 0 0 -4 0 M12 4v10 M12 18v2 M16 7a2 2 0 1 0 4 0a2 2 0 0 0 -4 0 M18 4v1 M18 9v11",
  startupColor: "M13.58 13.79c.27 .68 .42 1.43 .42 2.21c0 1.77 -.77 3.37 -2 4.46a5.93 5.93 0 0 1 -4 1.54c-3.31 0 -6 -2.69 -6 -6c0 -2.76 1.88 -5.1 4.42 -5.79 M17.58 10.21c2.54 .69 4.42 3.03 4.42 5.79c0 3.31 -2.69 6 -6 6a5.93 5.93 0 0 1 -4 -1.54 M6 8a6 6 0 1 0 12 0a6 6 0 1 0 -12 0",
  startupPreview: "M7 4v16l13 -8l-13 -8",
  setupChecklist: "M3.5 5.5l1.5 1.5l2.5 -2.5 M3.5 11.5l1.5 1.5l2.5 -2.5 M3.5 17.5l1.5 1.5l2.5 -2.5 M11 6l9 0 M11 12l9 0 M11 18l9 0",
  diagnostics: "M14 3v4a1 1 0 0 0 1 1h4 M17 21h-10a2 2 0 0 1 -2 -2v-14a2 2 0 0 1 2 -2h7l5 5v11a2 2 0 0 1 -2 2 M9 17l0 -5 M12 17l0 -1 M15 17l0 -3",
  credits: "M7 12h3v4h-3l0 -4 M10 6h-6a1 1 0 0 0 -1 1v12a1 1 0 0 0 1 1h16a1 1 0 0 0 1 -1v-12a1 1 0 0 0 -1 -1h-6 M10 4a1 1 0 0 1 1 -1h2a1 1 0 0 1 1 1v3a1 1 0 0 1 -1 1h-2a1 1 0 0 1 -1 -1l0 -3 M14 16h2 M14 12h4",
  audioOutput: "M4 15a2 2 0 0 1 2 -2h1a2 2 0 0 1 2 2v3a2 2 0 0 1 -2 2h-1a2 2 0 0 1 -2 -2l0 -3 M15 15a2 2 0 0 1 2 -2h1a2 2 0 0 1 2 2v3a2 2 0 0 1 -2 2h-1a2 2 0 0 1 -2 -2l0 -3 M4 15v-3a8 8 0 0 1 16 0v3",
  systemVolume: "M15 8a5 5 0 0 1 0 8 M17.7 5a9 9 0 0 1 0 14 M6 15h-2a1 1 0 0 1 -1 -1v-4a1 1 0 0 1 1 -1h2l3.5 -4.5a.8 .8 0 0 1 1.5 .5v14a.8 .8 0 0 1 -1.5 .5l-3.5 -4.5",
  systemMuted: "M6 15h-2a1 1 0 0 1 -1 -1v-4a1 1 0 0 1 1 -1h2l3.5 -4.5a.8 .8 0 0 1 1.5 .5v14a.8 .8 0 0 1 -1.5 .5l-3.5 -4.5 M16 10l4 4m0 -4l-4 4",
  micInput: "M9 5a3 3 0 0 1 3 -3a3 3 0 0 1 3 3v5a3 3 0 0 1 -3 3a3 3 0 0 1 -3 -3l0 -5 M5 10a7 7 0 0 0 14 0 M8 21l8 0 M12 17l0 4",
  micLevel: "M15 12.9a5 5 0 1 0 -3.902 -3.9 M15 12.9l-3.902 -3.899l-7.513 8.584a2 2 0 1 0 2.827 2.83l8.588 -7.515",
  displayBrightness: "M9 12a3 3 0 1 0 6 0a3 3 0 1 0 -6 0 M12 5l0 -2 M17 7l1.4 -1.4 M19 12l2 0 M17 17l1.4 1.4 M12 19l0 2 M7 17l-1.4 1.4 M6 12l-2 0 M7 7l-1.4 -1.4",
  lossless: "M4 8V5a1 1 0 0 1 1-1h3M16 4h3a1 1 0 0 1 1 1v3M20 16v3a1 1 0 0 1-1 1h-3M8 20H5a1 1 0 0 1-1-1v-3M8 9h8v6H8zM10 12l4-2v4z",
};

const brands: Record<string, string> = {
  xbox: xboxMark, discord: siDiscord.path, netflix: siNetflix.path, spotify: siSpotify.path,
  steam: siSteam.path, stremio: siStremio.path, twitch: siTwitch.path, youtube: siYoutube.path, youtubeMusic: siYoutubemusic.path,
};
// SteamGridDB: its four stacked grid banners, drawn in one colour with gaps between the layers.
brands.steamgriddb = "M0 6.12H18.8V6.91H1.27V14.09H0ZM1.73 7.38H20.53V8.18H3V15.35H1.73ZM3.47 8.65H22.27V9.45H4.73V16.62H3.47ZM5.2 9.91H24V17.88H5.2Z";
// LaunchBox: Dan Patrick's outline cube («LaunchBox Cube-15», Dark - Just Black), scaled to 24 units (Andrea, 10 Dec, E41).
brands.launchbox = "M23.1,6.41L12,0L0.9,6.41v11.18L12,24l11.1,-6.41V6.41zM12,1.21l4.24,2.45L12,6.11L7.76,3.66L12,1.21zM6.19,19.43L1.95,16.99v-4.08l3.18,1.84l1.06,0.61V19.43zM6.19,14.15l-3.18,-1.84l-1.06,-0.61V7.62l4.24,2.45V14.15zM2.47,6.71l4.24,-2.45l4.24,2.45L6.71,9.16L2.47,6.71zM11.48,22.49l-2.35,-1.36l-1.89,-1.09v-4.08L10.42,17.8l1.06,0.61V22.49zM11.48,17.2L8.3,15.36L7.24,14.75V10.67l4.24,2.45V17.2zM12,12.21L7.76,9.76l4.24,-2.45l4.24,2.45L12,12.21zM16.76,20.04l-1.64,0.95l-2.6,1.5V18.41l1.06,-0.61l3.18,-1.84V20.04zM16.76,14.75l-1.06,0.61l-3.18,1.84v-4.08L16.76,10.67V14.75zM13.05,6.71l4.24,-2.45l4.24,2.45L17.29,9.16L13.05,6.71zM22.05,16.99l-4.24,2.45v-4.08l1.06,-0.61l3.18,-1.84V16.99zM22.05,11.7l-1.06,0.61l-3.18,1.84V10.07L22.05,7.62V11.7z";
// Tabler «Star (Filled)», the Nintendo source in the artwork filters (Andrea, 11 Dec).
brands.starFilled = "M8.243 7.34l-6.38 .925l-.113 .023a1 1 0 0 0 -.44 1.684l4.622 4.499l-1.09 6.355l-.013 .11a1 1 0 0 0 1.464 .944l5.706 -3l5.693 3l.1 .046a1 1 0 0 0 1.352 -1.1l-1.091 -6.355l4.624 -4.5l.078 -.085a1 1 0 0 0 -.633 -1.62l-6.38 -.926l-2.852 -5.78a1 1 0 0 0 -1.794 0l-2.853 5.78z";
// Tabler «device-desktop», «cloud» and «arrow-right»: the two copies of a game's saves (Andrea, 21 Dec).
paths.deviceDesktop = paths.desktopMode;
paths.cloud = "M6.657 18c-2.572 0 -4.657 -2.007 -4.657 -4.483c0 -2.475 2.085 -4.482 4.657 -4.482c.393 -1.762 1.794 -3.2 3.675 -3.773c1.88 -.572 3.956 -.193 5.444 1c1.488 1.19 2.162 3.007 1.77 4.769h.99c1.913 0 3.464 1.56 3.464 3.486c0 1.927 -1.551 3.487 -3.465 3.487h-11.878";
paths.arrowRight = "M5 12l14 0 M13 18l6 -6 M13 6l6 6";
paths.folderMusic ="M3 7h7l2 2h9v11H3ZM9 17c0 1-2 1-2 0s2-1 2 0Zm0 0v-5l6-1v4m0 0c0 1-2 1-2 0s2-1 2 0Z";

export function AsterIcon({ name, viewBox = "0 0 24 24" }: { name: string; viewBox?: string }) {
  const brand = brands[name];
  return <svg className="aster-icon" aria-hidden="true" data-brand={brand ? "" : undefined} viewBox={viewBox} fill={brand ? "currentColor" : "none"} stroke={brand ? "none" : "currentColor"} strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round">
    <path d={brand ?? paths[name] ?? paths.collection} />
  </svg>;
}

export function WeatherLocationIcon({ className, strokeWidth = 2.8 }: { className?: string; strokeWidth?: number }) {
  return <svg className={className} viewBox="0 0 84 60" fill="none" stroke="currentColor" strokeWidth={strokeWidth}
    strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
    <path d="M18.5 34.5a12 12 0 1 1 20.5-8.5M27 4v5M8.5 8.5l3.6 3.6M5 26h5M43 8.5l-3.6 3.6" />
    <path d="M27 52h42a9 9 0 0 0 0-18h-4a14 14 0 0 0-26-5.5A12 12 0 1 0 27 52Z" />
  </svg>;
}

export function ModeIcon({ mode }: { mode: "desktop" | "gaming" }) {
  return <AsterIcon name={mode === "desktop" ? "desktopMode" : "gamingMode"} />;
}
