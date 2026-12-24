import firstRun from "./firstRun.json";
// Stand-in backend for developing the UI in a regular browser.
import type { Api, ConnectedController, GameEvent, NearbyDevice } from "./api";
import type { GameAssociation } from "./asterApi";
import discordWindowsIcon from "./assets/discord-windows.png";
import type { Achievements, AppChoice, Art, AudioEndpoints, CustomGameLocation, Game, Quick, Running, Settings, Source } from "./types";

const cdn = (id: number): Art => {
  const base = `https://cdn.cloudflare.steamstatic.com/steam/apps/${id}`;
  return {
    cover: [`${base}/library_600x900_2x.jpg`, `${base}/library_600x900.jpg`],
    hero: [`${base}/library_hero.jpg`, `${base}/header.jpg`],
    logo: [`${base}/logo.png`],
    icon: [`${base}/header.jpg`],
  };
};
const none: Art = { cover: [], hero: [], logo: [], icon: [] };

const DAY = 86400;
const now = Math.floor(Date.now() / 1000);

type Seed = [Source, string, number | null, number, number | null];
// source, name, steam app id (for art), playtime minutes, days since last played
const seeds: Seed[] = [
  ["steam", "Cyberpunk 2077", 1091500, 6240, 0.2],
  ["steam", "Hades II", 1145350, 2710, 1],
  ["steam", "Baldur's Gate 3", 1086940, 9120, 3],
  ["steam", "Black Myth: Wukong", 2358720, 1880, 6],
  ["steam", "ELDEN RING", 1245620, 7300, 12],
  ["steam", "The Witcher 3: Wild Hunt", 292030, 11800, 40],
  ["steam", "Red Dead Redemption 2", 1174180, 4300, 25],
  ["steam", "Resident Evil 4", 2050650, 1320, 60],
  ["steam", "God of War", 1593500, 1980, 90],
  ["steam", "Stardew Valley", 413150, 5400, 8],
  ["steam", "Hollow Knight", 367520, 2200, 120],
  ["steam", "Clair Obscur: Expedition 33", 1903340, 3300, 2],
  ["steam", "Monster Hunter Wilds", 2246340, 940, 15],
  ["steam", "Path of Exile 2", 2694490, 610, null],
  ["steam", "Hogwarts Legacy", 990080, 0, null],
  ["steam", "Ghost of Tsushima", 2215430, 2600, 33],
  ["steam", "Counter-Strike 2", 730, 21000, 4],
  ["epic", "Death Stranding", 1190460, 820, 18],
  ["epic", "Control", 870780, 4100, 9],
  ["gog", "Disco Elysium", 632470, 2400, 200],
  ["xbox", "Forza Horizon 5", 1551360, 3900, 5],
  ["xbox", "Starfield", 1716740, 1200, 70],
  ["xbox", "Indiana Jones and the Great Circle", 2677660, 760, 11],
  ["ubisoft", "Prince of Persia: The Lost Crown", 2751000, 540, 45],
  ["xbox", "Celeste", 504230, 0, null],
  // On the accounts, not installed: one per store, for the details page of each.
  ["ubisoft", "Beyond Good and Evil", 15130, 0, null],
  ["ea", "Battlefield V", 1238810, 0, null],
  ["battlenet", "Diablo III", null, 0, null],
  ["amazon", "Fallout 3: Game of the Year Edition", 22370, 0, null],
  ["xbox", "Hi-Fi RUSH", 1817230, 340, 30],
];
/** Seeds from here on are on the account but not on this PC. */
const FIRST_REMOTE_SEED = 25;

/**
 * A game added from a linked folder: in the app its art and page come from the catalogs matched by
 * its names (local_metadata.rs). Here its art is what the Steam match gives it, and the page below.
 */
const LOCAL_GAME = { id: "custom:linked-game-outer-wilds", appid: 753640, name: "Outer Wilds" };

/** Steam-style counts for some games, Xbox gamerscore (one without a total) for others. */
function achievementsFor(source: Source, i: number, minutes: number): Achievements | null {
  if (!minutes || source === "custom" || source === "epic") return null;
  if (source === "xbox") {
    const gamerscore = 120 + ((i * 290) % 880);
    return { unlocked: 4 + (i % 30), total: i % 2 ? 0 : 50, percent: Math.round(gamerscore / 10), gamerscore, gamerscoreTotal: 1000 };
  }
  const total = 20 + ((i * 13) % 60);
  const unlocked = Math.min(total, Math.round((minutes / 9000) * total) + (i % 5));
  return { unlocked, total, percent: Math.round((100 * unlocked) / total) };
}

let games: Game[] = seeds.map(([source, name, appid, minutes, days], i) => ({
  id: `${source}:${appid ?? i}`,
  source,
  sourceId: String(appid ?? i),
  name,
  installDir: `C:\\Games\\${name}`,
  art: appid ? cdn(appid) : none,
  steamAppId: appid,
  playtimeMinutes: minutes,
  lastPlayed: days == null ? null : Math.floor(now - days * DAY),
  addedAt: now - i * DAY * 3,
  favorite: [0, 2, 9, 20].includes(i),
  hidden: false,
  sizeBytes: (20 + ((i * 37) % 120)) * 1024 ** 3,
  installed: source !== "epic" && source !== "gog" && i !== 14 && i !== 16 && i < FIRST_REMOTE_SEED,
  achievements: achievementsFor(source, i, minutes),
  // What cache.json already has for most games; every fifth one has no known date.
  releaseDate: i % 5 === 4 ? null : `${2009 + ((i * 7) % 17)}-${String(1 + ((i * 5) % 12)).padStart(2, "0")}-${String(1 + ((i * 11) % 28)).padStart(2, "0")}`,
})).map((game) => ({
  ...game,
  // As in the app: Epic, GOG (account signed in) and Amazon games install inside Aster, with its own progress.
  managedInstall: !game.installed && (game.source === "epic" || game.source === "gog" || game.source === "amazon") ? true : undefined,
}));
games.push({
  id: LOCAL_GAME.id, source: "custom", sourceId: LOCAL_GAME.id.slice("custom:".length), name: LOCAL_GAME.name,
  installDir: "D:\\Giochi\\Outer Wilds", art: cdn(LOCAL_GAME.appid), steamAppId: LOCAL_GAME.appid,
  playtimeMinutes: 420, lastPlayed: Math.floor(now - 0.05 * DAY), addedAt: now - 2 * DAY, favorite: false, hidden: false,
  sizeBytes: 8 * 1024 ** 3, installed: true, achievements: null, releaseDate: "2020-06-18",
});
// Personal tags (Properties › Tag), one long enough to slide along its balloon.
const mockTags: Record<string, string> = {
  "Cyberpunk 2077": "Phantom Liberty",
  "ELDEN RING": "Seconda run: build mago, finire Shadow of the Erdtree prima del DLC successivo",
  "Stardew Valley": "Co-op con Giulia",
  "God of War": "Versione con mod 4K",
};
games = games.map((game) => mockTags[game.name] ? { ...game, userTag: mockTags[game.name] } : game);

// Apps for the browser: the real thing reads icons and colours from the installed apps.
const wiki = (path: string) => `https://upload.wikimedia.org/wikipedia/commons/thumb/${path}/330px-${path.split("/").pop()}.png`;
const ICONS = {
  spotify: wiki("8/84/Spotify_icon.svg"),
  discord: discordWindowsIcon,
  youtube: wiki("0/09/YouTube_full-color_icon_%282017%29.svg"),
  netflix: wiki("1/18/Netflix_2016_N_logo.svg"),
  twitch: wiki("d/d3/Twitch_Glitch_Logo_Purple.svg"),
  vlc: wiki("e/e6/VLC_Icon.svg"),
  edge: wiki("9/98/Microsoft_Edge_logo_%282019%29.svg"),
  chrome: wiki("e/e1/Google_Chrome_icon_%28February_2022%29.svg"),
  firefox: wiki("a/a0/Firefox_logo%2C_2019.svg"),
};
const app = (name: string, icon: string | null, color: string, site: string | null, days: number | null): Game => ({
  id: `app:${name.toLowerCase().replace(/\W+/g, "-")}`,
  source: "custom",
  sourceId: name,
  name,
  art: { cover: [], hero: [], logo: [], icon: icon ? [icon] : [] },
  playtimeMinutes: 0,
  lastPlayed: days == null ? null : Math.floor(now - days * DAY),
  favorite: false,
  hidden: false,
  installed: true,
  kind: "app",
  color,
  site,
});
games.push(
  app("Spotify", ICONS.spotify, "#121212", null, 0.1),
  app("YouTube", ICONS.youtube, "#0f0f0f", "youtube.com", 0.4),
  app("Discord", ICONS.discord, "#5865f2", null, 1),
  app("Netflix", ICONS.netflix, "#000000", null, 3),
  app("Twitch", ICONS.twitch, "#18181b", "twitch.tv", 5),
  app("Microsoft Edge", ICONS.edge, "#0a2540", null, null),
);

const appChoices: AppChoice[] = [
  { name: "VLC media player", target: "VideoLAN.VLC", kind: "desktop", icon: ICONS.vlc, color: "#2b2b2b" },
  { name: "Google Chrome", target: "Chrome", kind: "desktop", icon: ICONS.chrome, color: "#1f1f1f" },
  { name: "Firefox", target: "308046B0AF4A39CB", kind: "desktop", icon: ICONS.firefox, color: "#20123a" },
  { name: "Moonlight", target: "Moonlight", kind: "desktop" },
  { name: "WhatsApp", target: "5319275A.WhatsAppDesktop_cv1g1gvanyjgm!App", kind: "store", color: "#0b141a" },
  { name: "YouTube Music", target: "https://music.youtube.com", kind: "site", icon: ICONS.youtube, color: "#030303" },
  { name: "Xbox Cloud Gaming", target: "https://www.xbox.com/play", kind: "site", color: "#107c10" },
  { name: "GeForce NOW", target: "https://play.geforcenow.com", kind: "site", color: "#1a1a1a" },
];

const pickedArt: Record<string, string> = {};
const installing = new Set<string>();
const customLaunchPaths = new Map<string, string>();

const parentFolder = (path: string) => {
  const folder = path.replace(/[\\/][^\\/]*$/, "");
  return /^[a-z]:$/i.test(folder) ? path.slice(0, 3) : folder;
};
function manualLocation(id: string): CustomGameLocation {
  const path = customLaunchPaths.get(id);
  if (!path || !games.some((game) => game.id === id && !game.sourceId.startsWith("linked-game-"))) {
    throw new Error("Only manually added games can change launch location");
  }
  const folder = parentFolder(path);
  return { path, browseFrom: folder };
}

const catalog: Game[] = (
  [
    ["Forza Horizon 5 Standard Edition", 1551360],
    ["Hollow Knight: Silksong", 1030300],
    ["Celeste", 504230],
    ["Vampire Survivors", 1794680],
    ["It Takes Two", 1426210],
    ["Balatro", 2379780],
    ["Dave the Diver", 1868140],
    ["Dead Cells", 588650],
    ["Hi-Fi RUSH", 1817230],
  ] as const
).map(([name, appid]) => ({
  ...games[0],
  id: `gamepass:${appid}`,
  source: "xbox",
  sourceId: "",
  name,
  art: cdn(appid),
  steamAppId: appid,
  playtimeMinutes: 0,
  lastPlayed: null,
  favorite: false,
  installed: false,
  sizeBytes: (3 + name.length * 3) * 1024 ** 3,
  achievements: null,
  tags: name === "Hollow Knight: Silksong" ? ["new", "popular"] : name === "Dead Cells" ? ["leaving"] : name === "It Takes Two" ? ["eaplay", "popular"] : ["new"],
  genres: ["Action & adventure", ...(["Celeste", "Hollow Knight: Silksong", "Dead Cells"].includes(name) ? ["Platformer"] : [])],
}));

// Store shelves for the browser: real art, made-up prices.
const storeSeeds: [string, number, string, number?][] = [
  ["Hades", 1145360, "$24.99"],
  ["HELLDIVERS 2", 553850, "$39.99"],
  ["Palworld", 1623730, "$29.99"],
  ["Sekiro: Shadows Die Twice", 814380, "$23.99", 60],
  ["Street Fighter 6", 1364780, "$23.99", 60],
  ["TEKKEN 8", 1778820, "$34.99", 50],
  ["Split Fiction", 2001120, "$49.99"],
  ["Persona 3 Reload", 2161700, "$27.99", 60],
  ["Metaphor: ReFantazio", 2679460, "$41.99", 40],
  ["SILENT HILL 2", 2124490, "$41.99", 40],
  ["Lethal Company", 1966720, "$9.99"],
  ["Sea of Thieves", 1172620, "$19.99", 50],
  ["Slay the Spire", 646570, "$6.24", 75],
  ["Portal 2", 620, "$0.99", 90],
  ["DOOM Eternal", 782330, "$9.99", 75],
  ["Control Ultimate Edition", 870780, "$7.99", 80],
  ["Dead Space", 1693980, "$14.99", 75],
  ["Factorio", 427520, "$35.00"],
  ["Sid Meier's Civilization VI", 289070, "$5.99", 90],
  ["Terraria", 105600, "$4.99", 50],
];
const xboxSeeds: [string, string, number][] = [["Cyberpunk 2077: Ultimate Edition", "CYBERULT0000", 1091500], ["Ori and the Will of the Wisps", "ORIWISPS0000", 1057090]];
const xboxList = (): Game[] =>
  xboxSeeds.map(([name, id, appid]) => ({ ...storeList[0], id: `msstore:${id}`, source: "xbox", sourceId: "", name, art: cdn(appid), steamAppId: null, price: "$31.99", discount: null, tags: ["store"] }));
const storeList: Game[] = storeSeeds.map(([name, appid, price, discount]) => ({
  ...games[0],
  id: `steam:${appid}`,
  source: "steam",
  sourceId: String(appid),
  name,
  art: cdn(appid),
  steamAppId: appid,
  playtimeMinutes: 0,
  lastPlayed: null,
  favorite: false,
  installed: false,
  sizeBytes: null,
  achievements: null,
  tags: ["store"],
  genres: ["Action", "Adventure"],
  price,
  discount: discount ?? null,
}));

let settings: Settings = {
  sources: { steam: true, epic: true, gog: true, xbox: true, ubisoft: true, amazon: true, ea: true, battlenet: true, itch: true },
  steamgriddbKey: "",
  language: "",
  gamePass: true,
  sounds: true,
  minimizeOnLaunch: true,
  trailers: false,
  aster: structuredClone(firstRun) as Settings["aster"],
};

// Real Steam trailers (DASH), so the player can be tried in the browser too.
const VIDEO = "https://video.akamai.steamstatic.com/store_trailers";
const trailers: Record<number, string> = {
  1091500: `${VIDEO}/1091500/319068602/a0e7ceceecf759bf446feac0658b6fe58a970b94/1792676918/dash_h264.mpd`,
  1145350: `${VIDEO}/1145350/1067641820/dfba9c6a8b09f5bd9b323d6e699ac685065b93d3/1758924611/dash_h264.mpd`,
  1086940: `${VIDEO}/1086940/637951/59ca25b847b0e471638d1e2474acf71b068d57f0/1750615003/dash_h264.mpd`,
  1551360: `${VIDEO}/1551360/442268/66eddb8cdf196bf7c8d9bb8e8895bd7f60133cc1/1750700745/dash_h264.mpd`,
  1903340: `${VIDEO}/1903340/876247/5c4709c3a98d932003a6b85bd5e4bfcd6a777e7a/1748581603/dash_h264.mpd`,
};

const SAMPLE_ACHIEVEMENTS = ["First Steps", "Night Owl", "Collector", "Untouchable", "Speed Demon", "Completionist", "Explorer", "Sharpshooter"];

let quick: Quick = { volume: 45, muted: false, brightness: 80, wifi: { connected: true, name: "Home Wi-Fi", signal: 72 } };
const mockSpatialOptions = [
  { id: "off", label: "Spatial audio off" },
  { id: "sonic", label: "Windows Sonic for Headphones" },
  { id: "dolby-theater", label: "Dolby Atmos for Home Theater" },
  { id: "dolby-headphones", label: "Dolby Atmos for Headphones" },
  { id: "dts-headphones", label: "DTS Headphone:X" },
];
const mockSpatialFormats = new Map<string, string>();
function mockSpatial(id: string) {
  return { selected: mockSpatialFormats.get(id) ?? "off", options: id === "headphones"
    ? mockSpatialOptions.filter((format) => format.id !== "dolby-theater") : mockSpatialOptions };
}
let audio: AudioEndpoints = {
  outputs: [{ id: "speakers", name: "Speakers" }, { id: "headphones", name: "Headphones" }],
  inputs: [{ id: "microphone", name: "Microphone" }, { id: "headset-mic", name: "Headset microphone" }],
  currentOutput: "speakers", currentInput: "microphone", outputChannels: 2, microphone: 65, spatial: mockSpatial("speakers"),
};
let running: Running[] = [];
let steamKey = "";
let xboxTag: string | null = null;
let autostart = false;
/** As on the Ally: Xbox mode, Developer Mode off, so setup has the home app to offer. */
const fullScreen = { active: false, canSwitch: true };
const listeners = new Map<GameEvent, Set<(p: unknown) => void>>();
const emit = (e: GameEvent, payload: unknown) => listeners.get(e)?.forEach((cb) => cb(payload));
const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));
/** Games the preview is moving; a cancel takes the game out. */
const mockMoves = new Set<string>();
/** Request 104: one controller of each link and a few kinds, as Settings › System › Devices shows them. */
let mockWifi = true;
let mockNetworks: import("./api").Network[] = [
  { id: "ethernet|1", kind: "ethernet", name: "Ethernet", state: "internet", signal: null, managed: false },
  { id: "wifi|Casa", kind: "wifi", name: "Casa", state: "internet", signal: 86, managed: false },
  { id: "wifi|Hotspot", kind: "wifi", name: "Pixel 9", state: "disconnected", signal: null, managed: false },
];
const mockAddress = { automatic: true, ip: "192.168.1.50", mask: "255.255.255.0", gateway: "192.168.1.1", dnsAutomatic: true, dns: ["192.168.1.1"], ipv6: "fe80::1c2d:3e4f", mac: "00:11:22:33:44:55", speed: 2.5e9 };
const mockNetworkDetails: Record<string, import("./api").NetworkDetails> = {
  "ethernet|1": { autoConnect: null, metered: false, category: "private", randomAddress: null, security: null, hasPassword: false, address: { ...mockAddress }, adapter: "Realtek Gaming 2.5GbE Family Controller" },
  "wifi|Casa": { autoConnect: true, metered: false, category: "private", randomAddress: "off", security: "WPA2", hasPassword: true, address: { ...mockAddress, ip: "192.168.1.61", speed: 866e6 }, adapter: "Intel Wi-Fi 6E AX211" },
  "wifi|Hotspot": { autoConnect: false, metered: true, category: null, randomAddress: "on", security: "WPA3", hasPassword: true, address: null, adapter: null },
};
let mockControllers: ConnectedController[] = [
  { id: "pad-xbox", name: "Xbox Wireless Controller", vendorId: 0x045e, productId: 0x0b13, kind: "gamepad", connection: "bluetooth", bluetoothId: "bt-xbox" },
  { id: "pad-8bitdo", name: "8BitDo Ultimate 2C Wireless", vendorId: 0x2dc8, productId: 0x310a, kind: "gamepad", connection: "wireless", bluetoothId: null },
  { id: "pad-wheel", name: "Logitech G29 Driving Force", vendorId: 0x046d, productId: 0xc24f, kind: "wheel", connection: "wired", bluetoothId: null },
  { id: "pad-guitar", name: "Guitar Hero Xplorer", vendorId: 0x1430, productId: 0x4748, kind: "guitar", connection: "wired", bluetoothId: null },
];
let mockScan: ReturnType<typeof setTimeout>[] = [];
const mockPairedNearby = new Set<string>();

function stopMockDiscovery() {
  mockScan.forEach(clearTimeout);
  mockScan = [];
}

/** Game folders linked in the browser preview: what a folder holds is made up from its name, and
 *  each apply is kept in `applied` so the review's choices can be checked. */
type MockFolderGame = { gameId: string; path: string; name: string; group: string; recommended: boolean };
type MockLinkedFolder = { id: string; path: string; gameCount: number; gameIds: string[]; status: "ready"; exclusions: { path: string; kind: "file" }[] };
const mockFolderId = (path: string) => [...path.toLowerCase()].reduce((hash, ch) => (hash * 31 + ch.charCodeAt(0)) >>> 0, 7).toString(16);
const mockFolderContents = (root: string): MockFolderGame[] => {
  const base = root.replace(/[\\/]+$/, "");
  const second = /emulat|other|d:/i.test(base);
  const items: [string, string, string][] = second ? [
    ["Hollow Knight\\hollow_knight.exe", "Hollow Knight", "hollow knight"],
    ["Hollow Knight\\_Redist\\vcredist_x64.exe", "Microsoft Visual C++ 2015 Redistributable (x64)", "hollow knight"],
    ["Skyrim Special Edition\\SkyrimSE.exe", "The Elder Scrolls V: Skyrim Special Edition – Anniversary Upgrade with every Creation Club item", "skyrim special edition"],
  ] : [
    ["Hades II\\Ship\\Hades2.exe", "Hades II", "hades ii"],
    ["Hades II\\Support\\DXSETUP_Jun2010.exe", "DirectX End-User Runtime (June 2010)", "hades ii"],
    ["Turning Point - Fall of Liberty\\Binaries\\TurningPoint.exe", "Turning Point: Fall of Liberty", "turning point - fall of liberty"],
    ["TurningPoint.exe", "Turning Point: Fall of Liberty", "turningpoint"],
    ["Turning Point - Fall of Liberty\\PhysX\\PhysX_7.11.13_SystemSoftware.exe", "PhysX 7.11.13 System-Software", "physx"],
  ];
  return items.map(([relative, name, group], index) => {
    const path = base + "\\" + relative;
    return { gameId: "custom:linked-game-" + mockFolderId(path), path, name, group, recommended: index === 0 || !items.slice(0, index).some((item) => item[2] === group) };
  });
};
let mockLinkedFolders: MockLinkedFolder[] = [];
export const mockGameFolders = {
  applied: [] as { path: string; include: string[]; exclude: string[] }[],
  async list() { await wait(120); return structuredClone(mockLinkedFolders); },
  async preview(path: string) {
    await wait(900);
    if (/locked|denied/i.test(path)) throw new Error("Could not open the selected folder");
    return { path: /^[a-z]:[\\/]?$/i.test(path) ? path.slice(0, 2) + "\\" : path.replace(/[\\/]+$/, ""), games: mockFolderContents(path), truncated: false };
  },
  async apply(path: string, include: string[], exclude: string[]) {
    await wait(500);
    this.applied.push({ path, include: [...include], exclude: [...exclude] });
    const id = "folder-" + mockFolderId(path);
    const previous = mockLinkedFolders.find((folder) => folder.id === id);
    const exclusions = [...(previous?.exclusions ?? []).filter((item) => !include.some((other) => other.toLowerCase() === item.path.toLowerCase())),
      ...exclude.filter((item) => !previous?.exclusions.some((other) => other.path.toLowerCase() === item.toLowerCase())).map((item) => ({ path: item, kind: "file" as const }))];
    const kept = mockFolderContents(path).filter((game) => !exclusions.some((item) => item.path.toLowerCase() === game.path.toLowerCase()));
    const gameIds = kept.filter((game, index) => kept.findIndex((other) => other.group === game.group) === index).map((game) => game.gameId);
    const folder: MockLinkedFolder = { id, path, gameCount: gameIds.length, gameIds, status: "ready", exclusions };
    mockLinkedFolders = [...mockLinkedFolders.filter((item) => item.id !== id), folder];
    return structuredClone(mockLinkedFolders);
  },
  executables: [] as { id: string; path: string }[],
  async setExecutable(id: string, path: string) {
    await wait(200);
    this.executables.push({ id, path });
    return structuredClone(games);
  },
  async unlink(id: string) {
    await wait(200);
    mockLinkedFolders = mockLinkedFolders.filter((folder) => folder.id !== id);
    return structuredClone(mockLinkedFolders);
  },
};

/** Associations corrected in the browser preview, by game id. */
export const previewAssociations = new Map<string, GameAssociation>();
const previewSourceNames = { steam: "Steam", xbox: "Xbox", playstation: "PlayStation", nintendo: "Nintendo", gog: "GOG", epic: "Epic Games Store", ign: "IGN", igdb: "IGDB", launchbox: "LaunchBox", wikipedia: "Wikipedia" } as const;

export const mockApi: Api = {
  async getLibrary(rescan) {
    if (rescan) await wait(900);
    // ?mockGames=none, or a list such as ?mockGames=epic,gog: a PC with fewer stores, for empty states.
    const only = new URLSearchParams(location.search).get("mockGames");
    const kept = only === null ? games : games.filter((g) => only.split(",").includes(g.source));
    return structuredClone(kept);
  },
  async resolveArt() {
    return false;
  },
  async measureSizes() {
    return false;
  },
  async getDetails(id) {
    const association = previewAssociations.get(id);
    if (association && association.source !== "steam") {
      await wait(250);
      const name = previewSourceNames[association.source];
      return {
        description: `${association.title}, as ${name} describes it: a sample text for trying the association in a browser.`,
        developers: [`${name} Sample Developer`], publishers: [`${name} Sample Publisher`],
        releaseDate: `${association.year ?? 2021}-05-14`, genres: [`${name} genre`, "Adventure"],
        metacritic: association.source === "xbox" ? 77 : null, userScore: association.source === "ign" ? null : 88,
        features: association.source === "xbox" ? ["Single player", "Cloud saves"] : [], screenshots: [],
      };
    }
    const g = games.find((x) => x.id === id) ?? catalog.find((x) => x.id === id) ?? storeList.find((x) => x.id === id) ?? xboxList().find((x) => x.id === id);
    if (g && g.source === "custom" && g.kind !== "app" && g.steamAppId) {
      // A game added from the PC: each field from the first catalog that has it (local_metadata.rs).
      await wait(250);
      const shots = [753640, 1145350, 367520].map((id) => `https://cdn.cloudflare.steamstatic.com/steam/apps/${id}/library_hero.jpg`);
      return {
        description: `${g.name}: a sample page put together from the catalogs that know the game — the text from GOG, the media and scores from Steam, the logo from SteamGridDB.`,
        developers: ["Mobius Digital"], publishers: ["Annapurna Interactive"], releaseDate: "18 Jun, 2020",
        genres: ["Adventure", "Exploration", "Puzzle"], features: ["Single player", "Controller support", "Cloud saves"],
        metacritic: 85, userScore: 95, screenshots: shots, logo: g.art.logo,
        videos: [{ url: "https://cdn.trailers.xboxservices.com/none/manifest.mpd", thumb: g.art.hero[0], title: "Launch trailer" }],
        trailer: trailers[g.steamAppId] ?? null,
        metadataSources: { description: "gog", developers: "steam", publishers: "steam", releaseDate: "steam", genres: "steam",
          features: "steam", screenshots: "steam", videos: "steam", metacritic: "steam", userScore: "steam", logo: "steamgriddb" },
      };
    }
    if (g && !g.steamAppId && g.source !== "custom") {
      // As the app's store pages do for a game Steam doesn't sell: the text from its encyclopedia entry.
      await wait(250);
      return { description: `${g.name}, as its encyclopedia entry describes it: a sample text for the browser preview.`,
        developers: ["Sample Studio"], publishers: ["Sample Publisher"], releaseDate: "2012-05-15", genres: ["Action RPG"], features: [], screenshots: [] };
    }
    if (!g?.steamAppId) return null;
    await wait(250);
    return {
      description:
        g.name === "Hades II"
          ? "Fight through the Underworld and beyond as its immortal princess, with a new mix of magic and weapons on every run."
          : "A sample game, for trying the interface in a browser.",
      genres: ["Action", "RPG", "Adventure"],
      features: ["Single player", "Online co-op", "Cross-platform", "Controller support", "Cloud saves", "Achievements"],
      videos: [{ url: "https://cdn.trailers.xboxservices.com/none/manifest.mpd", thumb: g?.art.hero[0], title: "Official trailer" }],
      items: g?.name === "Celeste" ? [
        { id: "9MOCKGAME001", title: g.name, kind: "main", size: 12 * 1024 ** 3 },
        { id: "9MOCKADDON01", title: `${g.name}: Farewell`, kind: "addon", size: null },
        { id: "9MOCKADDON02", title: `${g.name}: Soundtrack`, kind: "addon", size: 300 * 1024 ** 2 },
      ] : undefined,
      developers: [g.name === "Hades II" ? "Supergiant Games" : "Sample Studio"],
      releaseDate: "2024",
      metacritic: 80 + (g.name.length % 15),
      userScore: association ? 91 : 70 + (g.name.length % 25),
      screenshots: [...g.art.hero.slice(0, 1), ...g.art.icon],
      trailer: trailers[g.steamAppId] ?? null,
    };
  },
  async getCachedAchievements() {
    return null;
  },
  async getAchievements(id) {
    const g = games.find((x) => x.id === id);
    const a = g?.achievements;
    if (!g || !a) throw "Achievements come from Steam and Xbox accounts";
    await wait(500);
    const total = a.total || 40;
    const unlocked = a.total ? a.unlocked : Math.round((total * a.percent) / 100);
    return Array.from({ length: total }, (_, i) => ({
      name: `${SAMPLE_ACHIEVEMENTS[i % SAMPLE_ACHIEVEMENTS.length]}${i >= SAMPLE_ACHIEVEMENTS.length ? ` ${Math.floor(i / SAMPLE_ACHIEVEMENTS.length) + 1}` : ""}`,
      description: "Demo achievement: in the app this comes from your Steam or Xbox account.",
      icon: null,
      unlocked: i < unlocked,
      unlockedAt: i < unlocked ? now - i * DAY : null,
      rarity: Math.round(((i * 37) % 90) * 10 + 7) / 10,
      gamerscore: g.source === "xbox" ? 10 + (i % 4) * 5 : null,
      progress: g.source === "xbox" && i >= unlocked && i % 3 === 1 ? { current: 3 + (i % 9), target: 25 } : null,
      secret: i >= unlocked && i % 7 === 3,
    }));
  },
  async setFlag(id, flag, value) {
    games = games.map((g) => (g.id === id ? { ...g, [flag]: value } : g));
  },
  async getSettings() {
    return structuredClone(settings);
  },
  async saveSettings(s) {
    settings = structuredClone(s);
  },
  async addCustomGame(path, name) {
    const stem = path.split(/[\\/]/).pop()!.replace(/\.[^.]+$/, "");
    const sourceId = String(Date.now());
    const id = "custom:" + sourceId;
    customLaunchPaths.set(id, path);
    games = [...games, { ...games[24], id, source: "custom", sourceId, name: name ?? stem, installDir: parentFolder(path), favorite: false }];
    return structuredClone(games);
  },
  async renameGame(id, name) {
    games = games.map((g) => (g.id === id ? { ...g, name } : g));
    return structuredClone(games);
  },
  async setSortName(id, name) {
    games = games.map((g) => (g.id === id ? { ...g, sortAs: name.trim() || undefined } : g));
    return structuredClone(games);
  },
  async setGameTag(id, tag) {
    games = games.map((g) => (g.id === id ? { ...g, userTag: tag.trim() || undefined } : g));
    return structuredClone(games);
  },
  async customGameLocation(id) { return manualLocation(id); },
  async gameExecutable(id) {
    const game = games.find((entry) => entry.id === id);
    if (!game || game.kind === "app") return null;
    if (game.source === "custom") return customLaunchPaths.get(id) ?? null;
    // Store games: the mock knows the executable for installed non-Steam games, as the backend does when the store says.
    if (!game.installed || !game.installDir || game.source === "steam") return null;
    return `${game.installDir}\\Binaries\\Win64\\${game.name.replace(/[^a-z0-9]+/gi, "")}.exe`;
  },
  async setCustomGameLocation(id, value) {
    manualLocation(id);
    const path = value.trim().replace(/^"(.*)"$/, "$1");
    if (!/^(?:[a-z]:[\\/]|\\\\)/i.test(path)) throw new Error("Enter the full path to the launch file");
    if (!/\.(exe|lnk|url|bat|cmd)$/i.test(path)) throw new Error("Choose an executable, shortcut or script");
    if ([...customLaunchPaths].some(([otherId, other]) => otherId !== id && other.toLowerCase() === path.toLowerCase())) {
      throw new Error("That one is already in your library");
    }
    customLaunchPaths.set(id, path);
    games = games.map((game) => game.id === id ? { ...game, installDir: parentFolder(path) } : game);
    return structuredClone(games);
  },
  async imagePreview() {
    return null;
  },
  async createFolder(parent, name) {
    if (!name || /[\\/:*?"<>|]/.test(name) || name.endsWith(".")) throw "Enter a valid folder name";
    return { name, path: parent.replace(/[\\/]$/, "") + "\\" + name, kind: "dir" };
  },
  async listDir(path, images) {
    await wait(150);
    if (images)
      return {
        path,
        parent: null,
        entries: path
          ? [
              { name: "Wallpapers", path: `${path}\\Wallpapers`, kind: "dir" },
              { name: "fc27-cover.png", path: `${path}\\fc27-cover.png`, kind: "image", size: 812_000 },
              { name: "screenshot.jpg", path: `${path}\\screenshot.jpg`, kind: "image", size: 1_412_000 },
            ]
          : [
              { name: "Pictures", path: "C:\\Users\\you\\Pictures", kind: "place" },
              { name: "Downloads", path: "C:\\Users\\you\\Downloads", kind: "place" },
            ],
      };
    if (!path)
      return {
        path: null,
        parent: null,
        entries: [
          { name: "Local Disk (C:)", path: "C:\\", kind: "drive" },
        ],
      };
    return {
      path,
      parent: path.length > 3 ? path.replace(/\\[^\\]+$/, "") || "C:\\" : null,
      entries: [
        { name: "Dying Light 2 Stay Human", path: `${path}\\Dying Light 2 Stay Human`, kind: "dir" },
        { name: "Emulators", path: `${path}\\Emulators`, kind: "dir" },
        { name: "DyingLightGame_x64_rwdi.exe", path: `${path}\\DyingLightGame_x64_rwdi.exe`, kind: "exe", size: 412_000_000 },
        { name: "unins000.exe", path: `${path}\\unins000.exe`, kind: "exe", size: 3_200_000 },
      ],
    };
  },
  async installProgramFolder() { return null; },
  async storeInstallOptions(id, language) {
    await wait(350);
    const own = games.find((g) => g.id === id && g.managedInstall && !g.installed);
    if (!own) throw "Game not found — refresh the library";
    const signedOut = new URLSearchParams(location.search).get("mockSignedOut")?.split(",") ?? [];
    if (signedOut.includes(own.source)) throw `Sign in to ${own.source === "epic" ? "Epic Games" : own.source === "gog" ? "GOG" : "Amazon Games"} in Settings → Library → Accounts to install this game`;
    const base = language.split("-")[0];
    // The last folder used (Settings), as the real dialog suggests it; ?mockLowSpace: a full drive.
    const where = settings.aster?.installFolder ?? "C:\\Users\\Player\\AppData\\Local\\Aster\\Games";
    const params = new URLSearchParams(location.search);
    const room = params.has("mockLowSpace") ? 3 * 1024 ** 3 : 412 * 1024 ** 3;
    const partialBytes = params.get("mockInterrupted") === id ? 2.3 * 1024 ** 3 : null;
    if (own.source === "gog") {
      const languages = ["de-DE", "en-US", "es-ES", "fr-FR", "it-IT", "pl-PL", "ru-RU", "zh-Hans"];
      return { location: where, freeBytes: room, languages, partialBytes,
        language: languages.find((l) => l.startsWith(base)) ?? "en-US", downloadsLanguage: true, sizeBytes: own.sizeBytes };
    }
    if (own.source === "epic") {
      const languages = ["ar", "de", "en", "es-ES", "es-MX", "fr", "it", "ja", "ko", "pl", "pt-BR", "ru", "th", "tr", "zh-Hans", "zh-Hant"];
      return { location: where, freeBytes: room, languages, partialBytes,
        language: languages.find((l) => l.split("-")[0] === base) ?? "en", downloadsLanguage: false, sizeBytes: own.sizeBytes };
    }
    return { location: where, freeBytes: room, languages: [], language: null, downloadsLanguage: false, sizeBytes: own.sizeBytes, partialBytes };
  },
  async installLocationSpace(path) {
    await wait(120);
    return path.toUpperCase().startsWith("D:") ? 1.6 * 1024 ** 4 : new URLSearchParams(location.search).has("mockLowSpace") ? 3 * 1024 ** 3 : 412 * 1024 ** 3;
  },
  async xboxInstallVolumes() { return []; },
  async startXboxUpdate() { throw new Error("Windows can't update this Xbox game"); },
  async startManagedUpdate() { throw new Error("Aster couldn't prepare this game update"); },
  async startSteamUpdate() { throw new Error("Steam's background update control isn't available"); },
  async steamVerifyGame() { throw new Error("The files couldn't be checked"); },
  // Steam takes the updates into its queue; the first downloads, then applies, the others wait in line.
  async queueSteamUpdates(ids) {
    await wait(300);
    ids.forEach((id, index) => emit("install-progress", { id, update: true, updateSource: "steam",
      state: index === 0 ? "downloading" : "pending", percent: index === 0 ? 40 : 0,
      downloaded: index === 0 ? 160 * 1024 ** 2 : 0, total: index === 0 ? 400 * 1024 ** 2 : 0 }));
    return ids;
  },
  // Measured on LaunchBox's European boxes, 9 Dec.
  async emulationCoverAspects() {
    await wait(120);
    return { ps1: 1, ps2: .695, ps3: .87, psp: .583, switch: .618, "3ds": .9, nds: .9, n64: 1.371, snes: 1.447,
      gc: .699, wii: .711, "mega-drive": .731, xbox: .704, xbox360: .703, dreamcast: 1.024, gba: 1 };
  },
  async steamInstallCancelable() { return false; },
  async steamInstallWithdrawal() { return null; },
  async cancelSteamInstall() { throw new Error("Steam hasn't confirmed the cancellation. Check the download status."); },
  async resumeSteamTransfer(id) {
    await wait(300);
    emit("install-progress", { id, update: true, updateSource: "steam", state: "installing", percent: 50,
      downloaded: 9 * 1024 ** 3, total: 18 * 1024 ** 3 });
  },
  async installGame(id, _chosen, options) {
    const own = games.find((g) => g.id === id && g.managedInstall && !g.installed);
    if (own) {
      // ?mockSignedOut=epic (or gog, amazon): the store account isn't signed in to Aster.
      const signedOut = new URLSearchParams(location.search).get("mockSignedOut")?.split(",") ?? [];
      if (signedOut.includes(own.source)) throw `Sign in to ${own.source === "epic" ? "Epic Games" : own.source === "gog" ? "GOG" : "Amazon Games"} in Settings → Library → Accounts to install this game`;
      (window as unknown as { __asterInstallChoice?: unknown }).__asterInstallChoice = options;
      installing.add(id);
      let percent = 0;
      const total = own.sizeBytes ?? 20 * 1024 ** 3;
      const bytes = () => ({ downloaded: Math.round((total * percent) / 100), total });
      emit("install-progress", { id, state: "pending", percent, downloaded: 0, total: 0 });
      const tick = setInterval(() => {
        if (!installing.has(id)) { clearInterval(tick); return emit("install-progress", { id, state: "canceled", percent, ...bytes() }); }
        percent = Math.min(100, percent + 3);
        if (percent < 100) return emit("install-progress", { id, state: "downloading", percent, ...bytes() });
        clearInterval(tick);
        installing.delete(id);
        games = games.map((g) => g.id === id ? { ...g, installed: true } : g);
        emit("install-progress", { id, state: "installing", percent: 100, downloaded: 0, total: 0 });
        setTimeout(() => emit("install-progress", { id, state: "done", percent: 100, downloaded: 0, total: 0 }), 500);
      }, 700);
      return;
    }
    const game = catalog.find((g) => g.id === id) ?? (id.startsWith("msstore:") ? { ...xboxList()[0], id, sourceId: "Mock.Game_abc", sizeBytes: 8 * 1024 ** 3 } : undefined);
    if (!game) throw "Only Store games install from Aster";
    installing.add(id);
    let percent = 0;
    const total = game.sizeBytes ?? 8 * 1024 ** 3;
    const bytes = () => ({ downloaded: (total * percent) / 100, total });
    emit("install-progress", { id, state: "pending", percent, ...bytes() });
    const tick = setInterval(() => {
      if (!installing.has(id)) {
        clearInterval(tick);
        return emit("install-progress", { id, state: "canceled", percent, ...bytes() });
      }
      percent = Math.min(100, percent + 9);
      if (percent < 100) return emit("install-progress", { id, state: "downloading", percent, ...bytes() });
      clearInterval(tick);
      installing.delete(id);
      games = [...games, { ...game, id: `xbox:${id}`, installed: true, tags: [] }];
      emit("install-progress", { id, state: "done", percent, ...bytes() });
    }, 600);
  },
  async cancelInstall(id) {
    // An interrupted download isn't running: canceling removes what it left, at once.
    if (!installing.delete(id)) setTimeout(() => emit("install-progress", { id, state: "canceled", percent: 0, downloaded: 0, total: 0 }), 400);
  },
  async installs() {
    // ?mockInterrupted=<id>: a download of Aster's own that a crash interrupted, shown as paused.
    const id = new URLSearchParams(location.search).get("mockInterrupted");
    const own = id ? games.find((g) => g.id === id && g.managedInstall && !g.installed) : undefined;
    return own ? [{ id: own.id, state: "paused" as const, percent: 41, downloaded: 2.3 * 1024 ** 3, total: 5.6 * 1024 ** 3 }] : [];
  },
  async installsUnderWay() {
    return [];
  },
  async installAccess(id) {
    await wait(500);
    return catalog.find((g) => g.id === id)?.name !== "Dead Cells";
  },
  async installedDrives() {
    await wait(250);
    return [
      { root: "C:\\", name: "Local Disk (C:)", freeBytes: 412 * 1024 ** 3, totalBytes: 953 * 1024 ** 3 },
      { root: "D:\\", name: "Games (D:)", freeBytes: 2.9 * 1024 ** 4, totalBytes: 3.6 * 1024 ** 4 },
    ];
  },
  async moveInstalledGame(id, destination) {
    const game = games.find((g) => g.id === id);
    if (!game?.installed) throw new Error("Game not found — refresh the library");
    const total = game.sizeBytes ?? 8 * 1024 ** 3;
    mockMoves.add(id);
    try {
      for (let step = 1; step <= 10; step++) {
        await wait(300);
        if (!mockMoves.has(id)) throw new Error("Move canceled. The game is still where it was.");
        window.dispatchEvent(new CustomEvent("aster:game-move-progress", { detail: { id, copied: total * step / 10, total } }));
      }
    } finally { mockMoves.delete(id); }
    games = games.map((g) => g.id === id ? { ...g, installDir: destination.replace(/[\\/]+$/, "") + "\\" + g.source + "\\" + g.sourceId } : g);
    emit("linked-library-refreshed", null);
  },
  async cancelGameMove(id) { return mockMoves.delete(id); },
  async moveDestinations(id) {
    const game = games.find((g) => g.id === id);
    if (!game?.installed || !["steam", "epic", "gog"].includes(game.source) && !game.managedInstall) throw new Error("This game can't be moved");
    await wait(150);
    return game.source === "steam"
      ? [{ path: "D:\\SteamLibrary", label: "D:\\SteamLibrary", freeBytes: 1.2 * 1024 ** 4 }, { path: "E:\\Games\\Steam", label: "E:\\Games\\Steam", freeBytes: 310 * 1024 ** 3 }]
      : [{ path: "D:\\", label: "Games (D:)", freeBytes: 2.9 * 1024 ** 4 }];
  },
  async uninstallGame(id) {
    await wait(1500);
    games = games.filter((g) => g.id !== id);
    emit("game-uninstalled", id);
    return false;
  },
  async gamepassCatalog() {
    await wait(400);
    return structuredClone(catalog);
  },
  async artChoices(id, kind, savedOnly) {
    const picked = pickedArt[`${id}:${kind}`] ?? null;
    if (savedOnly) return { picked, options: [], connected: !!settings.steamgriddbKey };
    await wait(500);
    const slot = kind === "square_cover" ? "squareCover" : kind;
    const options = games.filter((g) => g.id !== id && g.art[slot]?.length)
      .map((g) => ({ url: g.art[slot]![0], thumb: g.art[slot]!.at(-1)! }));
    return { picked, options: settings.steamgriddbKey ? options : [], connected: !!settings.steamgriddbKey };
  },
  async setArt(id, kind, src, importLink) {
    if (importLink) throw new Error("Image links are available in the Aster app");
    const key = `${id}:${kind}`;
    const old = pickedArt[key];
    if (src) pickedArt[key] = src;
    else delete pickedArt[key];
    const slot = kind === "square_cover" ? "squareCover" : kind;
    games = games.map((g) =>
      g.id === id ? { ...g, art: { ...g.art, [slot]: [...(src ? [src] : []), ...(g.art[slot] ?? []).filter((s) => s !== old)] } } : g,
    );
    return { games: structuredClone(games), affectedIds: [id], previous: old ? [old] : [], picked: src };
  },
  async setArtForced(id, kind, src) {
    return this.setArt(id, kind, src);
  },
  async appSuggestions() {
    await wait(600);
    return [
      { name: "Battle.net", path: "C:\\ProgramData\\Start Menu\\Battle.net.lnk", target: "C:\\Program Files (x86)\\Battle.net\\Battle.net Launcher.exe" },
      { name: "Dying Light 2 Stay Human", path: "C:\\Users\\you\\Desktop\\Dying Light 2.lnk", target: "C:\\Games\\DL2\\DyingLightGame_x64_rwdi.exe" },
      { name: "RetroArch", path: "C:\\RetroArch\\RetroArch.lnk", target: "C:\\RetroArch\\retroarch.exe" },
    ];
  },
  async appChoices() {
    await wait(500);
    return appChoices.filter((c) => !games.some((g) => g.kind === "app" && g.name === c.name));
  },
  async addApp(target) {
    await wait(300);
    const choice = appChoices.find((c) => c.target === target)!;
    const site = choice.kind === "site" ? new URL(choice.target).hostname.replace(/^www\./, "") : null;
    games.push({ ...app(choice.name, choice.icon ?? null, choice.color ?? "#1a1d26", site, null), addedAt: now });
    return structuredClone(games);
  },
  async addAppFile(path) {
    await wait(300);
    const name = path.split("\\").pop()!.replace(/\.(exe|lnk|url|bat|cmd)$/i, "");
    games.push({ ...app(name, null, "#1a1d26", null, null), addedAt: now });
    return structuredClone(games);
  },
  async removeApp(id) {
    games = games.filter((g) => g.id !== id);
    return structuredClone(games);
  },
  async switchToGame(id) {
    return running.some((r) => r.id === id && r.detected);
  },
  async appOpenedInAster(id) {
    games = games.map((g) => g.id === id ? { ...g, lastPlayed: Math.floor(Date.now() / 1000) } : g);
  },
  async removeCustomGame(id) {
    customLaunchPaths.delete(id);
    games = games.filter((g) => g.id !== id);
    return structuredClone(games);
  },
  async launchGame(id) {
    if (id.startsWith("gamepass:")) return;
    // As the backend does: one launch waits at a time, games already running stay.
    running = running.filter((r) => r.detected && r.id !== id);
    const launch = { id, startedAt: Math.floor(Date.now() / 1000), detected: false };
    running.push(launch);
    setTimeout(() => {
      if (!running.includes(launch)) return;
      launch.detected = true;
      emit("game-started", id);
    }, 2600);
  },
  async closeGame(id) {
    const game = running.find((r) => r.id === id);
    if (!game) return;
    // A game takes a moment to save and quit, as on a device.
    await wait(1500);
    const { startedAt } = game;
    running = running.filter((r) => r !== game);
    const seconds = Math.floor(Date.now() / 1000) - startedAt;
    games = games.map((g) =>
      g.id === id ? { ...g, lastPlayed: Math.floor(Date.now() / 1000), playtimeMinutes: g.playtimeMinutes + Math.round(seconds / 60) } : g,
    );
    setTimeout(() => emit("game-stopped", { id, seconds }), 1200);
  },
  async runningGames() {
    return structuredClone(running);
  },
  async appInFront() {
    return false;
  },
  async openGameFolder() {},
  async powerStatus() {
    return { hasBattery: false, percent: null, charging: false };
  },
  async quickStatus() {
    return structuredClone(quick);
  },
  async setVolume(level) {
    quick = { ...quick, volume: level, muted: level === 0 };
  },
  async audioEndpoints() { return structuredClone(audio); },
  async setAudioEndpoint(kind, id) {
    if (kind === "output") audio = { ...audio, currentOutput: id, spatial: mockSpatial(id) };
    else audio = { ...audio, currentInput: id };
    return structuredClone(audio);
  },
  async setSpatialAudio(endpointId, expected, format) {
    if (audio.currentOutput !== endpointId || audio.spatial?.selected !== expected) {
      throw new Error("The audio output or spatial format changed");
    }
    if (!audio.spatial.options.some(({ id }) => id === format)) throw new Error("Spatial audio is unavailable on this output");
    mockSpatialFormats.set(endpointId, format);
    audio = { ...audio, spatial: mockSpatial(endpointId) };
    return structuredClone(audio.spatial!);
  },
  async setMicrophoneVolume(level) { audio = { ...audio, microphone: level }; },
  async setBrightness(level) {
    const brightness = Math.max(0, Math.min(100, level));
    quick = { ...quick, brightness };
    return brightness;
  },
  async powerAction(action) {
    if (action === "desktop" || action === "fullscreen") fullScreen.active = action === "fullscreen";
    console.info("[mock] power action", action);
  },
  async fullScreenMode() {
    return { ...fullScreen };
  },
  async getAutostart() {
    return autostart;
  },
  async setAutostart(on) {
    autostart = on;
  },
  async accountsStatus() {
    return { steam: { user: "player", connected: steamKey !== "", owned: steamKey ? 214 : 0 }, xboxGamertag: xboxTag };
  },
  async xboxSignIn() {
    await wait(2500);
    xboxTag = "Ellion";
    return mockApi.accountsStatus();
  },
  async steamSignIn() {
    await wait(2500);
    steamKey = "session";
    return mockApi.accountsStatus();
  },
  async disconnectAccount(service) {
    if (service === "xbox") xboxTag = null;
    else steamKey = "";
    return mockApi.accountsStatus();
  },
  async resolveSteamFacts() {
    return false;
  },
  async steamTrending() {
    await wait(200);
    return [{ appId: 730, name: "Counter-Strike 2" }, { appId: 271590, name: "Grand Theft Auto V Enhanced" }];
  },
  async connectedControllers() {
    await wait(250);
    return mockControllers.slice();
  },
  async bluetoothScan() {
    stopMockDiscovery();
    emit("aster-bluetooth-scan", true);
    const found: NearbyDevice[] = [
      { id: "bt-dualsense", name: "DualSense Wireless Controller", kind: "gamepad" },
      { id: "bt-keyboard", name: "Logitech K380", kind: "keyboard" },
      { id: "bt-headphones", name: "WH-1000XM5", kind: "headphones" },
      { id: "bt-mouse", name: "MX Master 3S", kind: "mouse" },
      { id: "bt-phone", name: "Pixel 9", kind: "phone" },
    ];
    found.filter((device) => !mockPairedNearby.has(device.id)).forEach((device, n) => {
      mockScan.push(setTimeout(() => emit("aster-bluetooth-found", device), 700 + n * 900));
    });
  },
  async bluetoothScanStop() {
    stopMockDiscovery();
  },
  async bluetoothPair(id) {
    stopMockDiscovery();
    await wait(600);
    if (id === "bt-keyboard") {
      emit("aster-bluetooth-pin", { mode: "display", pin: "482913", name: "Logitech K380" });
      await wait(6000);
      mockPairedNearby.add(id);
      return;
    }
    await wait(1400);
    mockPairedNearby.add(id);
    if (id === "bt-dualsense") mockControllers.push({ id: "pad-dualsense", name: "DualSense Wireless Controller", vendorId: 0x054c, productId: 0x0ce6, kind: "gamepad", connection: "bluetooth", bluetoothId: "bt-dualsense" });
  },
  async bluetoothUnpair(id) {
    await wait(800);
    mockPairedNearby.delete(id);
    mockControllers = mockControllers.filter((pad) => pad.bluetoothId !== id);
  },
  async bluetoothPin() {},
  async networkStatus() {
    return structuredClone({ wifi: { on: mockWifi, switchable: true }, networks: mockNetworks.filter((one) => mockWifi || one.kind !== "wifi" || one.state === "disconnected") });
  },
  async networkDetails(id) {
    await wait(150);
    return structuredClone(mockNetworkDetails[id] ?? mockNetworkDetails["wifi|Casa"]);
  },
  async networkWifi(on) { await wait(500); mockWifi = on; mockNetworks.forEach((one) => { if (one.kind === "wifi") { one.state = on && one.name === "Casa" ? "internet" : "disconnected"; one.signal = one.state === "internet" ? 86 : null; } }); },
  async networkNearby() {
    await wait(900);
    return { blocked: false, networks: [
      ...mockNetworks.filter((one) => one.kind === "wifi").map((one) => ({ id: one.id, name: one.name, signal: one.name === "Casa" ? 86 : 54, security: "wpa2" as const, saved: one.id, connected: one.state !== "disconnected" })),
      { id: "56696369", name: "FASTWEB-7D21", signal: 48, security: "wpa3" as const, saved: null, connected: false },
      { id: "426172", name: "Bar Centrale", signal: 31, security: "open" as const, saved: null, connected: false },
      { id: "556E69", name: "eduroam", signal: 14, security: "unsupported" as const, saved: null, connected: false },
    ] };
  },
  async networkJoin(request) {
    await wait(1200);
    if (request.password === "sbagliata") throw new Error("The password is not right. Check it and try again.");
    mockNetworks.forEach((one) => { if (one.kind === "wifi") one.state = "disconnected"; });
    mockNetworks.unshift({ id: "wifi|" + request.name, kind: "wifi", name: request.name, state: "internet", signal: 48, managed: false });
  },
  async networkPassword() { await wait(900); },
  async networkConnect(id) { await wait(900); const kind = mockNetworks.find((one) => one.id === id)?.kind; mockNetworks.forEach((one) => { if (one.kind === kind) one.state = one.id === id ? "internet" : kind === "wifi" ? "disconnected" : one.state; }); },
  async networkDisconnect(id) { await wait(500); mockNetworks.forEach((one) => { if (one.id === id) one.state = one.kind === "wifi" ? "disconnected" : "off"; }); },
  async networkForget(id) { await wait(300); mockNetworks = mockNetworks.filter((one) => one.id !== id); },
  async networkAutoConnect(id, on) { await wait(200); mockNetworkDetails[id].autoConnect = on; },
  async networkRandomAddress(id, mode) { await wait(200); mockNetworkDetails[id].randomAddress = mode as "off" | "on" | "daily"; },
  async networkMetered(id, on) { await wait(200); mockNetworkDetails[id].metered = on; },
  async networkPrivate(id, isPrivate) { await wait(600); mockNetworkDetails[id].category = isPrivate ? "private" : "public"; },
  async networkAddress(id, change) { await wait(900); Object.assign(mockNetworkDetails[id].address!, change); },
  async networkLocationSettings() {},
  async steamStoreHome() {
    await wait(300);
    const shelves = [
      { id: "top", title: "Top sellers", games: storeList.slice(0, 7) },
      { id: "new", title: "New releases", games: storeList.slice(6, 14) },
      { id: "deals", title: "Deals", games: storeList.filter((g) => g.discount) },
    ];
    const genres = ["Action", "Adventure", "RPG", "Strategy", "Simulation", "Shooter", "Racing", "Sports", "Puzzle"].map((name, i) => ({ tag: i + 1, name }));
    return { shelves, genres };
  },
  async steamStorePage(_list, _tag, start) {
    await wait(300);
    return { games: storeList.slice(start, start + 12), more: start + 12 < storeList.length };
  },
  async openXboxStore() {},
  async xboxEditions(id) {
    const product = id.replace("msstore:", "").replace("xbox:", "");
    return {
      game: "BASE00000000",
      pfn: "Mock.Game_abc",
      title: xboxList().find((g) => g.id === id)?.name ?? product,
      editions: [
        { id: "BASE00000000", title: "Standard Edition", price: 29.99, was: 59.99, currency: "USD", parts: [] },
        { id: "DELUXE000000", title: "Deluxe Edition", price: 79.99, was: 79.99, currency: "USD", parts: ["BASE00000000", "ADDON0000000"] },
      ],
    };
  },
  async xboxOwnership() {
    await wait(200);
    return { "xbox:1551360": "owned", "xbox:504230": "pass", "xbox:1817230": "pass" };
  },
  async gamePassSubscription() {
    await wait(300);
    return localStorage.getItem("aster.mockGamePass") === "off" ? false : true;
  },
  async editionOnAccount(id) {
    await new Promise((r) => setTimeout(r, 300));
    return id === "BASE00000000";
  },
  async xboxStoreSearch(query) {
    const q = query.toLowerCase();
    return xboxList()
      .filter((g) => g.name.toLowerCase().includes(q))
      .map((game) => ({ game, price: 29.99, was: 59.99, currency: "USD" }));
  },
  async ignMetadataSearch(query) {
    await wait(300);
    const q = query.toLowerCase();
    return [...games, ...storeList].filter((g) => g.name.toLowerCase().includes(q)).slice(0, 4).map((g) => ({
      slug: g.name.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, ""), title: g.name, year: 2020, cover: g.art.cover[0] ?? null,
      details: { description: `${g.name} as IGN describes it, for trying the metadata search in a browser.`, genres: ["Action"], releaseDate: "2020-11-06" },
    }));
  },
  async playstationMetadataSearch(query) {
    await wait(300);
    const q = query.toLowerCase();
    return [...games, ...storeList].filter((g) => g.name.toLowerCase().includes(q)).slice(0, 5).map((g, index) => ({
      id: String(10002690 + index), title: g.name, year: 2019 + index, cover: g.art.cover[0] ?? null, details: { genres: ["Action"] },
    }));
  },
  async metadataSourceSearch(source, query) {
    await wait(300);
    const q = query.toLowerCase();
    return [...games, ...storeList].filter((g) => g.name.toLowerCase().includes(q)).slice(0, 4).map((g, index) => ({
      key: `${1000 + index}`, title: g.name, year: 2016 + index, cover: source === "wikipedia" ? null : g.art.cover[0] ?? null, details: {},
    }));
  },
  async ignMetadataDetails(slug) {
    await wait(300);
    return { description: `The full IGN description of ${slug}.`, developers: ["Sample Studio"], publishers: ["Sample Publisher"], genres: ["Action", "Racing"], releaseDate: "2020-11-06" };
  },
  async steamStoreSearch(query) {
    const q = query.toLowerCase();
    return storeList.filter((g) => g.source === "steam" && g.name.toLowerCase().includes(q));
  },
  async xboxStoreHome() {
    return [{ id: "top", title: "Top sellers", games: xboxList() }];
  },
  async xboxStorePage() {
    return { games: xboxList(), more: false };
  },
  async openUrl(url) {
    window.open(url, "_blank");
  },
  async readClipboard() {
    return navigator.clipboard?.readText?.().catch(() => "") ?? "";
  },
  async appVersion() {
    return "1.1.0";
  },
  async checkUpdate() {
    // ?mockUpdate shows the update offer and the update screen in the browser.
    return new URLSearchParams(location.search).has("mockUpdate") ? "0.4.0" : null;
  },
  async beginUpdate() {},
  async endUpdate() {},
  async updateInProgress() {
    // ?installing shows what a copy opened during an install looks like, for a few seconds.
    return new URLSearchParams(location.search).has("installing") && performance.now() < 6000 ? "0.5.1" : null;
  },
  async installUpdate(onProgress, beforeInstall) {
    const total = 96 * 1024 ** 2;
    for (let step = 0; step <= 40; step++) {
      onProgress(Math.round((total * step) / 40), total);
      await wait(75);
    }
    await beforeInstall();
    await wait(600);
  },
  log(level, message) {
    console[level === "error" ? "error" : level === "warn" ? "warn" : "info"]("[aster]", message);
  },
  on(event, cb) {
    if (!listeners.has(event)) listeners.set(event, new Set());
    listeners.get(event)!.add(cb);
    return () => listeners.get(event)?.delete(cb);
  },
};

/** Browser preview of the Steam sign-in by QR: a sample code, the scan, the approval, then signed in. */
type MockSteamQrEvent = { step: "code"; url: string } | { step: "scanned" } | { step: "approved" };
export const mockSteamQr = {
  listeners: new Set<(event: MockSteamQrEvent) => void>(),
  run: 0,
  async signIn() {
    const run = ++mockSteamQr.run;
    const send = (event: MockSteamQrEvent) => mockSteamQr.listeners.forEach((cb) => cb(event));
    const step = async (ms: number) => {
      await wait(ms);
      if (run !== mockSteamQr.run) throw "Sign-in canceled";
    };
    await step(700);
    send({ step: "code", url: "https://s.team/q/1/preview-of-the-aster-sign-in" });
    await step(4000);
    send({ step: "scanned" });
    await step(2500);
    send({ step: "approved" });
    await step(1200);
    steamKey = "session";
    return mockApi.accountsStatus();
  },
  cancel() { mockSteamQr.run++; },
};

/** DLC lists for the details page in a browser: one Steam game with every state, one with only
 *  installed DLC (as without the account), one with a long list. */
const dlcArt = (id: number) => `https://shared.fastly.steamstatic.com/store_item_assets/steam/apps/${id}/header.jpg`;
const steamDlc = (id: number, title: string, owned: boolean, installed: boolean) =>
  ({ id: String(id), title, owned, installed, storeUrl: owned ? null : `https://store.steampowered.com/app/${id}/`, art: dlcArt(id) });
type MockDlc = Omit<ReturnType<typeof steamDlc>, "owned"> & { owned: boolean | null };
const storeDlc = (id: string, title: string, owned: boolean | null, installed: boolean, art: number): MockDlc =>
  ({ id, title, owned, installed, storeUrl: null, art: dlcArt(art) });
export const mockGameDlcs: Record<string, MockDlc[]> = {
  "xbox:1551360": [
    storeDlc("9NTEST000001", "Forza Horizon 5: Hot Wheels", true, true, 1551360),
    storeDlc("9NTEST000002", "Forza Horizon 5: Rally Adventure", true, false, 1551360),
    storeDlc("9NTEST000003", "Forza Horizon 5 Welcome Pack", false, false, 1551360),
    storeDlc("9NTEST000004", "Forza Horizon 5 Italian Exotics Car Pack", null, false, 1551360),
  ],
  "epic:870780": [
    storeDlc("epicdlc1", "Control: The Foundation", true, true, 870780),
    storeDlc("epicdlc2", "Control: AWE", true, false, 870780),
    storeDlc("epicdlc3", "Control Expansion Pack", false, false, 870780),
  ],
  "steam:292030": [
    steamDlc(378648, "The Witcher 3: Wild Hunt - Hearts of Stone", true, true),
    steamDlc(378649, "The Witcher 3: Wild Hunt - Blood and Wine", true, false),
    steamDlc(355880, "The Witcher 3: Wild Hunt - Expansion Pass", false, false),
  ],
  "steam:1091500": [steamDlc(2138330, "Cyberpunk 2077: Phantom Liberty", true, true)],
  "steam:1245620": [
    steamDlc(2778580, "ELDEN RING Shadow of the Erdtree", false, false),
    steamDlc(2778590, "ELDEN RING Nightreign Preview Pack", false, false),
  ],
  "steam:1086940": Array.from({ length: 9 }, (_, n) => steamDlc(2449460 + n, `Baldur's Gate 3 - Digital Deluxe Pack ${n + 1}`, n < 2, n === 0)),
};