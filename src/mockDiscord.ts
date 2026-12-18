// Sample Discord for `npm run dev`: stands in for the hidden Discord WebView when
// localStorage "aster.mockDiscord" is set. discord.ts loads it only in development, in the browser.
//   "1" (or any value)  signed in, in a voice call
//   "nocall"            signed in, no call
//   "expired"           the session ran out: Discord asks to sign in again
//   "signedout"         no Discord account linked
//   "cold"              the first answers come late (no lists yet), to see the loading state
// More flags (aster.mockDiscordLatency, aster.mockDiscordFlaky, aster.mockDiscordReal) are described where they act.
// All names, IDs and messages are invented.
import { useStore } from "./store";
import type { AccountsStatus } from "./types";
import type { DiscordControl, DiscordConversation, DiscordEntry, DiscordFriend, DiscordGuildsAnswer, DiscordMessage, DiscordSettingsSection, DiscordStatus, DiscordWidgetState, FriendsTab } from "./discord";

const flag = localStorage.getItem("aster.mockDiscord") ?? "1";
const linked = flag !== "signedout";
let expired = flag === "expired";
let cold = flag === "cold" ? 4 : 0;

// The store's sample accounts know nothing of Discord: the flag links it.
function link(accounts: AccountsStatus | null) {
  if (accounts && accounts.discordLinked !== linked) useStore.setState({ accounts: { ...accounts, discordLinked: linked } });
}
link(useStore.getState().accounts);
useStore.subscribe((state) => link(state.accounts));

const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));
const sf = (n: number) => String(100000000000000000n + BigInt(n));

// Pictures drawn here, so the sample works offline: avatars and screenshots as small SVGs.
const HUES = [12, 38, 145, 200, 228, 262, 300, 335, 170, 90, 20, 250];
function avatar(n: number) {
  const h = HUES[n % HUES.length], k = HUES[(n * 5 + 3) % HUES.length];
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1">`
    + `<stop offset="0" stop-color="hsl(${h} 70% 62%)"/><stop offset="1" stop-color="hsl(${k} 60% 38%)"/></linearGradient></defs>`
    + `<rect width="64" height="64" fill="url(#g)"/><circle cx="32" cy="26" r="11" fill="hsl(${h} 40% 92%)" opacity=".92"/>`
    + `<path d="M12 64c2-14 10-21 20-21s18 7 20 21z" fill="hsl(${h} 40% 92%)" opacity=".92"/></svg>`;
  return "data:image/svg+xml," + encodeURIComponent(svg);
}
function picture(n: number) {
  const h = HUES[(n * 3) % HUES.length];
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 320 180"><defs><linearGradient id="s" x1="0" y1="0" x2="0" y2="1">`
    + `<stop offset="0" stop-color="hsl(${h} 70% 70%)"/><stop offset="1" stop-color="hsl(${h + 30} 60% 40%)"/></linearGradient></defs>`
    + `<rect width="320" height="180" fill="url(#s)"/><circle cx="${240 - n * 20}" cy="52" r="22" fill="hsl(48 100% 85%)"/>`
    + `<path d="M0 150 70 80l50 45 60-70 140 125H0z" fill="hsl(${h + 180} 35% 22%)" opacity=".85"/>`
    + `<path d="M0 180 90 120l70 40 50-25 110 45z" fill="hsl(${h + 160} 30% 14%)"/></svg>`;
  return "data:image/svg+xml," + encodeURIComponent(svg);
}
function guildIcon(n: number) {
  const h = HUES[(n * 7 + 1) % HUES.length];
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><rect width="64" height="64" fill="hsl(${h} 55% 45%)"/>`
    + `<path d="M32 12 50 44H14z" fill="hsl(${h} 70% 85%)"/><circle cx="32" cy="46" r="7" fill="hsl(${h + 40} 80% 70%)"/></svg>`;
  return "data:image/svg+xml," + encodeURIComponent(svg);
}

type Person = { name: string; avatar?: string; status: DiscordStatus; activity?: string };
const people: Person[] = [
  { name: "Giulia Ferri", avatar: avatar(0), status: "online", activity: "Sta giocando a Forza Horizon 5" },
  { name: "Marco_88", avatar: avatar(1), status: "online" },
  { name: "Sara Lunetta", avatar: avatar(2), status: "idle" },
  { name: "pixelwolf", avatar: avatar(3), status: "dnd", activity: "Sta giocando a Valorant" },
  { name: "Davide R.", status: "online" },
  { name: "Chiara", avatar: avatar(5), status: "online", activity: "Sta ascoltando Spotify" },
  { name: "NoScopeNico", avatar: avatar(6), status: "dnd" },
  { name: "Elena Bassi", status: "offline" },
  { name: "Tommy", avatar: avatar(8), status: "online", activity: "Sta giocando a Hades II" },
  { name: "Luca Verdi", avatar: avatar(9), status: "offline" },
  { name: "Francesca", avatar: avatar(10), status: "idle" },
];
const STATUS_TEXT: Record<DiscordStatus, string> = { online: "Online", idle: "Inattivo", dnd: "Non disturbare", offline: "Offline" };
const unread = [2, 0, 0, 5, 0, 0, 0, 1, 0, 0, 12];
const dms: DiscordFriend[] = [...people.map((p, n) => ({ id: sf(500 + n), name: p.name, url: "https://discord.com/channels/@me/" + sf(500 + n), avatar: p.avatar,
  detail: p.activity ?? (p.status === "offline" ? undefined : STATUS_TEXT[p.status]), unread: unread[n] || undefined, status: p.status })),
  // A bot writes in direct messages too, but is nobody's friend.
  { id: sf(599), name: "MEE6", url: "https://discord.com/channels/@me/" + sf(599), avatar: guildIcon(9), detail: "✨ Crea il tuo bot · /bot-maker", status: "online", bot: true }];
const allFriends: DiscordEntry[] = [...people.map((p, n) => ({ id: sf(900 + n), name: p.name, avatar: p.avatar, status: p.status, messageable: true,
  dm: n % 4 === 2 ? undefined : dms[n].id, detail: p.activity ?? STATUS_TEXT[p.status] })),
  { id: sf(999), name: "MEE6", avatar: guildIcon(9), status: "online", messageable: true, dm: sf(599), detail: "✨ Crea il tuo bot", bot: true }];
const friends = allFriends.filter((p) => p.status !== "offline");
// Requests and blocked users of the friends page's other tabs.
const requests: DiscordEntry[] = [
  { id: sf(950), name: "CapitanoRetro", avatar: avatar(4), detail: "Richiesta di amicizia in arrivo", request: "incoming" },
  { id: sf(951), name: "Mirko_Speedrun", detail: "Richiesta di amicizia in arrivo", request: "incoming" },
  { id: sf(952), name: "LunaPixel", avatar: avatar(7), detail: "Richiesta di amicizia inviata", request: "outgoing" },
];
const blocked: DiscordEntry[] = [{ id: sf(960), name: "SpamBot3000", detail: "Bloccato", blocked: true }];
let friendsTab: FriendsTab = "online";
const friendList = (tab: FriendsTab) => tab === "online" ? friends : tab === "all" ? allFriends : tab === "pending" ? requests : blocked;

// Servers: two in a folder, mentions and unread messages here and there.
const guilds: DiscordEntry[] = ["Squadra del giovedì", "Retro Handheld Italia", "Aster Beta", "Indie Night", "Lofi & Chill", "Speedrun IT", "Handheld PC Club", "Torneo di Natale"]
  .map((name, n) => ({ id: sf(200 + n), name, avatar: n === 1 || n === 3 ? undefined : guildIcon(n),
    mentions: n === 2 ? 3 : n === 6 ? 1 : undefined, hasUnread: n === 2 || n === 4 || n === 6 || undefined,
    folder: n === 5 || n === 6 ? "Competitivo" : undefined }));
// «aster.mockDiscordGuilds»: where each read of the server list comes from, one word per read, the last one
// kept (e.g. "fail,rest,client"), to see that the order of the servers never moves between sources:
//   client   Discord's own order with its folders (the client's sorted store)
//   early    the store answering before the player's settings arrived: every server, in another order, no folders
//   partial  Discord's order, but two servers are not loaded yet
//   rest     Discord's REST list: every server by id, no folders, no order of the player's
//   fail     no answer
// With the flag set, Discord's own order is not the order of the ids, and the page lists servers in Discord's order.
const guildSources = () => (localStorage.getItem("aster.mockDiscordGuilds") ?? "").split(",").map((word) => word.trim()).filter(Boolean);
const DISCORD_ORDER = [3, 0, 5, 6, 2, 7, 1, 4];
const sortedGuilds = () => guildSources().length ? DISCORD_ORDER.map((n) => guilds[n]) : guilds;
let guildReads = 0;
function guildsAnswer(): DiscordGuildsAnswer | null {
  const sources = guildSources();
  const order = sortedGuilds().map((guild) => guild.id);
  if (!sources.length) return { guilds, order, folders: true, sorted: true, partial: false };
  const source = sources[Math.min(guildReads++, sources.length - 1)];
  const plain = guilds.map(({ folder: _, mentions: __, hasUnread: ___, ...guild }) => guild);
  if (source === "fail") return null;
  if (source === "rest") return { guilds: plain, sorted: false, partial: false };
  if (source === "early") return { guilds: plain, order: plain.map((guild) => guild.id), folders: true, sorted: false, partial: false };
  if (source === "partial") return { guilds: sortedGuilds().filter((guild) => !guild.folder), order, folders: true, sorted: true, partial: true };
  return { guilds: sortedGuilds(), order, folders: true, sorted: true, partial: false };
}
// Each server has its own channels: some at the top, the others under categories in Discord's order (text
// first, then voice), a stage, a forum, a voice channel the player may not join; channels the player cannot
// see are never listed (a hidden «staff» category is left out on purpose).
type MockChannel = { n: number; name: string; kind: NonNullable<DiscordEntry["kind"]>; category?: string; locked?: boolean; limit?: number; topic?: string };
const SERVER_CHANNELS: MockChannel[][] = [
  [{ n: 0, name: "regole", kind: "text", topic: "Leggi prima di scrivere" },
    { n: 1, name: "benvenuto", kind: "text", category: "Informazioni" }, { n: 2, name: "annunci", kind: "announcement", category: "Informazioni" },
    { n: 3, name: "generale", kind: "text", category: "Chiacchiere" }, { n: 4, name: "screenshot", kind: "text", category: "Chiacchiere" }, { n: 5, name: "clip", kind: "forum", category: "Chiacchiere" },
    { n: 6, name: "cerco-gruppo", kind: "text", category: "Giochi" }, { n: 7, name: "off-topic", kind: "text", category: "Giochi" },
    { n: 50, name: "Lobby", kind: "voice", category: "Canali vocali" }, { n: 51, name: "Partita classificata", kind: "voice", category: "Canali vocali", limit: 5 },
    { n: 52, name: "AFK", kind: "voice", category: "Canali vocali" }, { n: 53, name: "Palco eventi", kind: "stage", category: "Canali vocali" },
    { n: 54, name: "Staff vocale", kind: "voice", category: "Canali vocali", locked: true }],
  [{ n: 0, name: "presentazioni", kind: "text", category: "Comunità" }, { n: 1, name: "mercatino", kind: "text", category: "Comunità" },
    { n: 2, name: "emulazione", kind: "text", category: "Tecnica" }, { n: 3, name: "mod-hardware", kind: "text", category: "Tecnica" },
    { n: 50, name: "Chiacchiere retro", kind: "voice", category: "Vocali" }, { n: 51, name: "Live modding", kind: "stage", category: "Vocali" }],
  [{ n: 0, name: "novità", kind: "announcement" }, { n: 1, name: "segnalazioni", kind: "text", category: "Beta" }, { n: 2, name: "idee", kind: "forum", category: "Beta" },
    { n: 3, name: "build-notturne", kind: "text", category: "Beta" }, { n: 50, name: "Test di gruppo", kind: "voice", category: "Beta" }],
];
function channelPlan(g: number) {
  return SERVER_CHANNELS[g - 200] ?? [{ n: 0, name: "generale", kind: "text" as const, category: "Testo" }, { n: 1, name: "media", kind: "text" as const, category: "Testo" },
    { n: 50, name: "Generale", kind: "voice" as const, category: "Voce" }];
}
// Who sits in which voice channel, by channel id; the player joins and leaves through the API.
const voiceRooms = new Map<string, string[]>([[sf(200 * 100 + 50), ["Giulia Ferri", "pixelwolf", "Davide R."]], [sf(200 * 100 + 52), ["Tommy"]],
  [sf(201 * 100 + 50), ["Chiara"]], [sf(202 * 100 + 50), ["Marco_88", "NoScopeNico"]]]);
const voiceFlags = new Map<string, { muted?: boolean; deafened?: boolean; streaming?: boolean }>([["pixelwolf", { muted: true }], ["Tommy", { deafened: true }], ["Davide R.", { streaming: true }]]);
function voiceUsersOf(channel: string, speaking: string[] = []) {
  const names = [...(voiceRooms.get(channel) ?? []), ...(voice_.inCall && voice_.channelId === channel ? ["Andrea"] : [])];
  return names.map((name, at) => ({ id: name === "Andrea" ? sf(1) : sf(900 + Math.max(0, people.findIndex((p) => p.name === name)) + at * 0), name,
    avatar: name === "Andrea" ? avatar(11) : people.find((p) => p.name === name)?.avatar,
    ...(name === "Andrea" ? { muted: voice_.muted || undefined, deafened: voice_.deafened || undefined } : voiceFlags.get(name)), speaking: speaking.includes(name) || undefined }));
}
function channels(guild: string): DiscordEntry[] {
  const g = Number(BigInt(guild) - 100000000000000000n);
  const talking = [["Giulia Ferri"], [], ["pixelwolf"], ["Giulia Ferri", "Davide R."], []][Math.floor(Date.now() / 2300) % 5];
  return channelPlan(g).map((plan) => {
    const id = sf(g * 100 + plan.n);
    const voice = plan.kind === "voice" || plan.kind === "stage";
    const users = voice ? voiceUsersOf(id, talking) : undefined;
    return { id, name: plan.name, kind: plan.kind, category: plan.category, categoryId: plan.category ? sf(g * 100 + 90 + plan.category.length) : undefined,
      hasUnread: !voice && (plan.n === 3 || plan.n === 6) || undefined, mentions: g === 202 && plan.n === 1 ? 3 : undefined,
      users: users?.map((user) => user.name), userAvatars: users?.map((user) => user.avatar ?? null), voiceUsers: users?.length ? users : undefined,
      locked: plan.locked, limit: plan.limit, topic: plan.topic };
  });
}
// Roles of every server: two shown apart in the member list, one to ping.
const ROLES = { admin: sf(700), mod: sf(701), ping: sf(702) };
const roleNames: Record<string, { name: string; color?: string }> = { [ROLES.admin]: { name: "Admin", color: "#e74c3c" }, [ROLES.mod]: { name: "Moderatori", color: "#3498db" },
  [ROLES.ping]: { name: "Serata giochi", color: "#f1c40f" } };
let membersShown = false;
function members(): DiscordEntry[] {
  return [...allFriends.slice(0, 9).map((person) => ({ ...person, dm: undefined, group: person.status === "offline" ? "OFFLINE — 2" : "ONLINE — 7" }))]
    .sort((a, b) => Number(a.status === "offline") - Number(b.status === "offline"));
}
function memberList(guild: string) {
  const g = Number(BigInt(guild) - 100000000000000000n);
  const roster = allFriends.filter((person) => !person.bot).slice(0, 10 + (g % 2));
  const activity = (person: DiscordEntry) => person.detail?.startsWith("Sta giocando a ") ? { type: 0, name: person.detail.slice(15) }
    : person.detail?.startsWith("Sta ascoltando ") ? { type: 2, name: person.detail.slice(15) } : undefined;
  const entry = (person: DiscordEntry, group: string, color?: string) => ({ id: person.id, name: person.name, avatar: person.avatar, status: person.status, activity: activity(person), group, color });
  const admins = roster.slice(0, 1).map((person) => entry(person, ROLES.admin, "#e74c3c"));
  const mods = roster.slice(1, 3).filter((person) => person.status !== "offline").map((person) => entry(person, ROLES.mod, "#3498db"));
  const rest = roster.slice(3).filter((person) => person.status !== "offline").map((person) => entry(person, "online"));
  const bot = { id: sf(999), name: "MEE6", avatar: guildIcon(9), status: "online" as const, bot: true, group: "online" };
  const away = roster.filter((person, at) => at >= 1 && person.status === "offline").map((person) => entry(person, "offline"));
  const online = [...rest, bot];
  return { groups: [{ id: ROLES.admin, name: "Admin", count: admins.length }, { id: ROLES.mod, name: "Moderatori", count: mods.length },
    { id: "online", count: online.length }, { id: "offline", count: away.length }].filter((group) => group.count),
  members: [...admins, ...mods, ...online, ...away], partial: false };
}

// Presence and custom status: each takes two steps, like the menu of the real page.
let presence: DiscordStatus | "invisible" = "online";
let customStatus = "Su Aster 🎮";
let presenceStep = 0;

// User settings, as Discord's own pages list them.
type Page = { title: string; controls: DiscordControl[] };
const settingsPages: Record<DiscordSettingsSection, Page> = {
  account: { title: "Il mio account", controls: [] },
  profiles: { title: "Profili", controls: [
    { id: "text-0", kind: "text", label: "Nome visualizzato", value: "Andrea" },
    { id: "text-1", kind: "text", label: "Pronomi", value: "" },
    { id: "text-2", kind: "text", label: "Su di me", value: "Gioco dal divano con il ROG Ally 🎮", note: "Puoi usare il markdown e i link, se vuoi." },
    { id: "switch-0", kind: "switch", label: "Mostra il badge Nitro del profilo", value: true },
  ] },
  voice: { title: "Voce e video", controls: [
    { id: "select-0", kind: "select", label: "Dispositivo di ingresso", value: "Predefinito — Microfono (Realtek Audio)", options: ["Predefinito — Microfono (Realtek Audio)", "Cuffie Arctis Nova (USB)", "Microfono ROG Ally"] },
    { id: "select-1", kind: "select", label: "Dispositivo di uscita", value: "Predefinito — Altoparlanti (Realtek Audio)", options: ["Predefinito — Altoparlanti (Realtek Audio)", "Cuffie Arctis Nova (USB)", "Monitor LG (HDMI)"] },
    { id: "slider-0", kind: "slider", label: "Volume di ingresso", value: 72 },
    { id: "slider-1", kind: "slider", label: "Volume di uscita", value: 100 },
    { id: "radio-0", kind: "radio", label: "Modalità di ingresso", value: 0, options: ["Attività vocale", "Push to talk"] },
    { id: "switch-0", kind: "switch", label: "Determina automaticamente la sensibilità di ingresso", value: true, note: "Discord decide da solo quando stai parlando." },
    { id: "radio-1", kind: "radio", label: "Soppressione del rumore", value: 0, options: ["Krisp", "Standard", "Nessuna"], note: "Toglie il rumore di fondo dalla tua voce." },
    { id: "switch-1", kind: "switch", label: "Cancellazione dell'eco", value: true, note: "Evita che gli altri sentano la loro voce dai tuoi altoparlanti." },
    { id: "switch-2", kind: "switch", label: "Controllo automatico del guadagno", value: true },
  ] },
  notifications: { title: "Notifiche", controls: [
    { id: "switch-0", kind: "switch", label: "Abilita le notifiche sul desktop", value: true },
    { id: "switch-1", kind: "switch", label: "Abilita il badge dei messaggi non letti", value: true, note: "Mostra un badge rosso sull'icona dell'app." },
    { id: "switch-2", kind: "switch", label: "Abilita il lampeggio della barra delle applicazioni", value: false },
    { id: "switch-3", kind: "switch", label: "Suoni: messaggio", value: true },
    { id: "switch-4", kind: "switch", label: "Suoni: utente si unisce", value: true },
    { id: "select-0", kind: "select", label: "Notifiche push quando sei inattivo", value: "10 minuti", options: ["1 minuto", "10 minuti", "1 ora", "Mai"] },
  ] },
  privacy: { title: "Privacy e sicurezza", controls: [
    { id: "radio-0", kind: "radio", label: "Filtro dei contenuti espliciti nei messaggi diretti", value: 1, options: ["Filtra tutti", "Filtra quelli di chi non è amico", "Non filtrare"] },
    { id: "switch-0", kind: "switch", label: "Consenti messaggi diretti dai membri dei server", value: true, note: "Vale per i server in cui entri d'ora in poi." },
    { id: "switch-1", kind: "switch", label: "Richieste di messaggio", value: true },
    { id: "switch-2", kind: "switch", label: "Mostra l'attività corrente come messaggio di stato", value: true },
    { id: "switch-3", kind: "switch", label: "Usa i dati per migliorare Discord", value: false },
  ] },
  text: { title: "Testo e immagini", controls: [
    { id: "switch-0", kind: "switch", label: "Mostra immagini, video e GIF caricati", value: true },
    { id: "switch-1", kind: "switch", label: "Mostra anteprime dei link", value: true, note: "Le anteprime dei siti incollati in chat." },
    { id: "switch-2", kind: "switch", label: "Mostra reazioni alle emoji", value: true },
    { id: "switch-3", kind: "switch", label: "Converti le faccine in emoji", value: true, note: "Per esempio :) diventa 🙂." },
    { id: "switch-4", kind: "switch", label: "Riproduci automaticamente le GIF", value: true },
  ] },
  accessibility: { title: "Accessibilità", controls: [
    { id: "slider-0", kind: "slider", label: "Saturazione", value: 100 },
    { id: "switch-0", kind: "switch", label: "Sottolinea sempre i link", value: false },
    { id: "radio-0", kind: "radio", label: "Riduci animazioni", value: 1, options: ["Sincronizza con il computer", "Attivo", "Disattivo"] },
    { id: "switch-1", kind: "switch", label: "Animazione automatica delle emoji", value: true },
    { id: "slider-1", kind: "slider", label: "Velocità della sintesi vocale", value: 50 },
  ] },
  language: { title: "Lingua", controls: [
    { id: "radio-0", kind: "radio", label: "Seleziona una lingua", value: 1, options: ["English, US", "Italiano", "Français", "Deutsch", "Español", "Русский"] },
  ] },
  activity: { title: "Privacy delle attività", controls: [
    { id: "switch-0", kind: "switch", label: "Condividi la tua attività rilevata con gli altri", value: true, note: "Mostra a cosa stai giocando sotto il tuo nome." },
    { id: "switch-1", kind: "switch", label: "Consenti agli amici di unirsi alla tua partita", value: true },
    { id: "switch-2", kind: "switch", label: "Consenti alle persone nei canali vocali di unirsi", value: false },
  ] },
  keybinds: { title: "Tasti di scelta rapida", controls: [] },
  advanced: { title: "Avanzate", controls: [
    { id: "switch-0", kind: "switch", label: "Modalità sviluppatore", value: false, note: "Mostra il comando per copiare gli ID di utenti, server e messaggi." },
    { id: "switch-1", kind: "switch", label: "Accelerazione hardware", value: true },
  ] },
  appearance: { title: "Aspetto", controls: [
    { id: "radio-0", kind: "radio", label: "Tema", value: 0, options: ["Scuro", "Chiaro", "Sincronizza con il computer"] },
    { id: "radio-1", kind: "radio", label: "Visualizzazione messaggi", value: 0, options: ["Comoda", "Compatta"] },
    { id: "slider-0", kind: "slider", label: "Dimensione del carattere della chat", value: 40, text: "16px" },
  ] },
};
let settingsOpen = false;
let eventsStep = 0;
let menuStep = 0;
let settingsSection: DiscordSettingsSection | null = null;
let listOpen: string | null = null;

// With "1" the call begins right after the first answer, so Aster sees it start and can time it.
let callStartsIn = flag === "1" || !["nocall", "expired", "signedout", "cold"].includes(flag) ? 1 : -1;
const voice_ = { inCall: false, guild: sf(200), channel: "Lobby", channelId: sf(200 * 100 + 50), muted: false, deafened: false };
const loc: { guild: string | null; channel: string | null } = { guild: null, channel: null };
// «aster.mockDiscordReal» = "1": like the real hidden page, the address changes at once and the page draws the
// new conversation 1.5 s later, and its own popouts never open (it is not painted). Only the page-driven actions
// (calls, GIFs, waves) see this; what the tab shows is read by id through discord_api and is unaffected.
const real = localStorage.getItem("aster.mockDiscordReal") === "1";
const rendered: { guild: string | null; channel: string | null } = { guild: null, channel: null };
let renderTimer = 0;

// Conversations: a few authors, groups of messages, a picture now and then, times over two days.
const conversations = new Map<string, DiscordMessage[]>();
const replyingTo = new Map<string, string>();
const channelNotify = new Map<string, number>();
const replyTarget = new Map<string, DiscordMessage>();
const LINES = [
  "Ci sei stasera per la sessione?", "Porto il ROG Ally, così gioco dal divano", "Perfetto! Apro la lobby verso le 21:30 🎮",
  "Se fai tardi scrivimi qui, ti aspetto in vocale.", "Guarda che panorama ho trovato ieri", "Ok, arrivo tra cinque minuti",
  "Qualcuno ha voglia di una partita classificata?", "Io ci sono, mi manca solo un aggiornamento", "Ho appena finito il boss finale, che fatica",
  "Domani riprovo con la build nuova", "Ahah, ti ho visto cadere dal ponte 😂", "Mandami lo screenshot quando puoi",
];
/** Every conversation's ids start from a number of its own, so a test can tell whose a message is. */
export function mockConversationBase(key: string) {
  let hash = 7;
  for (const ch of key) hash = (hash * 31 + ch.charCodeAt(0)) % 9973;
  return 1_000_000 + hash * 1000;
}
function conversation(key: string, guild: string | null): DiscordMessage[] {
  let list = conversations.get(key);
  if (list) return list;
  const channelId = key.split("/").pop()!;
  const seed = Number(BigInt(channelId) % 97n);
  const base = mockConversationBase(key);
  const other = guild ? null : dms.find((d) => key.endsWith(d.id));
  const where = guild ? channels(guild).find((c) => c.id === channelId)?.name ?? "thread" : other?.name ?? "";
  const authors = other ? [other.name, "Tu"] : [people[seed % 5].name, "Tu", people[(seed + 3) % 9].name, people[(seed + 5) % 7].name];
  const start = Date.now() - 26 * 3600_000;
  const id = (n: number) => sf(base + n);
  const who = (name: string) => ({ author: name === "Tu" ? "Andrea" : name, authorId: name === "Tu" ? sf(1) : sf(900 + Math.max(0, people.findIndex((p) => p.name === name))),
    mine: name === "Tu" || undefined, avatar: name === "Tu" ? avatar(11) : people.find((p) => p.name === name)?.avatar });
  list = [];
  // The oldest messages are from last year and from a few months ago: the day separators show the year only for the first.
  const lastYear = new Date(); lastYear.setFullYear(lastYear.getFullYear() - 1, 3, 11); lastYear.setHours(22, 9, 0, 0);
  const summer = new Date(); summer.setMonth(6, 8); summer.setHours(18, 19, 0, 0);
  if (summer.getTime() > Date.now()) summer.setFullYear(summer.getFullYear() - 1);
  list.push({ id: id(0), ...who(authors[0]), time: lastYear.toISOString(),
    text: guild ? "Benvenuti in <#" + channelId + ">! Qui si parla di **" + where + "**." : "Ciao " + (other?.name ?? "") + ", ci sei?", reactions: [{ emoji: "❤️", key: "❤️", count: 1 }] });
  list.push({ id: id(1), ...who(authors[0]), time: new Date(lastYear.getTime() + 60_000).toISOString(), text: "scrivete se giocate poi" });
  // An archive older than the 50 messages Discord sends first: search finds it, and opening a result loads it around.
  for (let n = 0; n < 40; n++) list.push({ id: id(100 + n), ...who(authors[n % authors.length]), time: new Date(lastYear.getTime() + (n + 2) * 3600_000).toISOString(),
    text: "Messaggio d'archivio n." + (n + 1) + " in " + (guild ? "#" + where : where) });
  if (guild) list.push({ id: id(2), author: "", system: "joined", highlight: "PEPPA", wave: true, text: "", time: summer.toISOString() });
  let at = start, author = 0;
  for (let n = 0; n < 22; n++) {
    if (n % 3 === 0 || (n * seed) % 4 === 1) author = (author + 1 + (n % 2)) % authors.length;
    at += (n === 9 ? 20 : 1 + ((n * seed) % 7)) * 60_000 * (n === 9 ? 60 : 1);
    const name = authors[author];
    const time = new Date(Math.min(at, Date.now() - 60_000)).toISOString();
    if (guild && (n === 6 || n === 13)) {
      list.push({ id: id(10 + n), author: "", system: "joined", highlight: n === 6 ? "Deleted User" : "leohcm", wave: true, text: "", time });
      continue;
    }
    const previous = list[list.length - 1];
    const message: DiscordMessage = { id: id(10 + n), ...who(name), time, text: LINES[(n + seed) % LINES.length] };
    if (n === 2 && guild) { message.text = "Ehi <@&" + ROLES.ping + ">, sto pinging the <@&" + ROLES.ping + "> role: stasera <t:" + Math.floor((Date.now() + 3 * 3600_000) / 1000) + ":R> si gioca! <:pepe:" + sf(600) + ">";
      message.refs = { roles: { [ROLES.ping]: roleNames[ROLES.ping] } }; }
    if (n === 3) { message.text = "<@" + sf(900) + "> guarda " + (guild ? "<#" + sf(Number(BigInt(guild) - 100000000000000000n) * 100 + 3) + ">" : "qui") + ", c'è `la patch 1.2` e *tanto* altro ~~forse~~ ||spoiler||";
      message.refs = { users: { [sf(900)]: "Giulia Ferri" }, channels: guild ? { [sf(Number(BigInt(guild) - 100000000000000000n) * 100 + 3)]: "generale" } : {} }; }
    if (n === 7) { message.text = ""; message.images = [picture(seed + n)]; message.files = undefined; }
    if (n === 12) { message.text = "image.png"; message.images = [picture(seed), picture(seed + 2)]; }
    if (n === 4) message.reactions = [{ emoji: "😂", key: "😂", count: 3, me: true }, { emoji: "🔥", key: "🔥", count: 1 }, { emoji: ":pepe:", key: "pepe:" + sf(600), image: guildIcon(3), count: 2 }];
    if (n === 18) message.reactions = [{ emoji: "👍", key: "👍", count: 2 }];
    if (n === 20) message.reactions = [{ emoji: "❤️", key: "❤️", count: 1, me: true }];
    if ((n === 10 || n === 19) && previous && !previous.system) message.reply = { author: previous.author, text: previous.text || "", id: previous.id, attachment: !previous.text || undefined };
    if (n === 14) message.embeds = [{ provider: "YouTube", title: "Hades II — Trailer di lancio", description: "Combatti oltre gli Inferi nel seguito del pluripremiato roguelike.",
      url: "https://www.youtube.com/watch?v=hades2", image: picture(seed + 40), video: true, color: "#ff0000" }];
    if (n === 15) message.files = [{ name: "salvataggio-hades2.zip", url: "https://cdn.discordapp.com/attachments/1/2/salvataggio-hades2.zip", size: 2_400_000 },
      { name: "clip-boss.mp4", url: "https://cdn.discordapp.com/attachments/1/3/clip-boss.mp4", size: 18_000_000, video: true }];
    if (n === 17) { message.text = "Info utili per chi installa Bazzite: https://bazzite.gg"; message.bot = true; Object.assign(message, { author: "Bazzite Bot", avatar: guildIcon(5), mine: undefined, authorId: sf(998) });
      message.embeds = [{ color: "#8b5cf6", author: "Universal Blue", title: "Bazzite", url: "https://bazzite.gg", description: "Il sistema operativo per giocare su **PC da salotto** e portatili.",
        fields: [{ name: "Versione", value: "42.2", inline: true }, { name: "Base", value: "Fedora", inline: true },
          { name: "Other links", value: "[Bazzite documentation](https://docs.bazzite.gg)\n[Bazzite forums](https://universal-blue.discourse.group)" }],
        thumbnail: guildIcon(5), footer: "bazzite.gg" }];
      message.links = [{ label: "Download", url: "https://bazzite.gg/#image-picker" }, { label: "Bazzite documentation", url: "https://docs.bazzite.gg" }, { label: "Bazzite forums", url: "https://universal-blue.discourse.group" }]; }
    if (n === 21) { message.stickers = [{ name: "Wumpus felice", image: guildIcon(7) }]; message.text = ""; }
    if (n === 8) message.pinned = true;
    if (n === 5) message.edited = time;
    list.push(message);
  }
  conversations.set(key, list);
  return list;
}

function state(directory: boolean): DiscordWidgetState | null {
  if (expired) return { requiresLogin: true, inCall: false, controls: [], participants: [], friends: [] };
  const where = voice_.inCall ? guilds.find((g) => g.id === voice_.guild) : undefined;
  const base: DiscordWidgetState = {
    inCall: voice_.inCall, controls: voice_.inCall ? ["mic", "sound", "leave"] : [],
    participants: voice_.inCall ? voiceUsersOf(voice_.channelId).map((user) => user.name) : [],
    friends: loc.guild ? [] : dms, currentId: loc.guild ? undefined : loc.channel ?? undefined, accountId: sf(1),
    accountName: "Andrea", accountAvatar: avatar(11), accountStatus: presence === "invisible" ? "offline" : presence, accountNote: customStatus || undefined,
    accountTag: "andrea.aster", settingsOpen, panelControls: ["mic", "sound"], muted: voice_.muted, deafened: voice_.deafened,
    voiceChannel: voice_.inCall ? voice_.channel + (where ? " / " + where.name : "") : undefined,
    // Someone talks now and then, as Discord's speaking ring would show.
    speaking: voice_.inCall ? [["Giulia Ferri"], [], ["pixelwolf"], ["Giulia Ferri", "Davide R."], []][Math.floor(Date.now() / 2300) % 5] : undefined,
  };
  if (!directory) return base;
  const friendsPage = !loc.guild && !loc.channel;
  // «aster.mockDiscordFlaky» = "1": reads come in part now and then, as the real page gives them after a
  // reload or while it draws (servers outside folders only, a few direct messages, an empty friends list).
  const partial = localStorage.getItem("aster.mockDiscordFlaky") === "1" && Math.random() < 0.4;
  const all = friendsPage && friendsTab === "all";
  return { ...base, guilds: partial ? sortedGuilds().filter((guild) => !guild.folder) : sortedGuilds(), guildsComplete: !partial,
    friends: partial && base.friends.length ? base.friends.slice(0, 3) : base.friends,
    friendsAll: all ? (partial ? allFriends.slice(0, 4) : allFriends) : undefined, friendsAllComplete: all ? !partial : undefined,
    guildId: loc.guild ?? undefined, channels: loc.guild ? channels(loc.guild) : [],
    people: friendsPage && !partial ? friendList(friendsTab) : [], friendsPage, friendsTab: friendsPage ? friendsTab : undefined,
    members: loc.guild && membersShown ? members() : undefined, membersShown: !!loc.guild && membersShown, events: [], home: !loc.guild,
    guildEvents: loc.guild === sf(200) || loc.guild === sf(202) ? { count: 2 } : undefined };
}

async function mockSettings(action: string): Promise<unknown> {
  await sleep(140);
  const [verb, id, raw] = action.split(":");
  if (verb === "logout") { expired = true; settingsOpen = false; return true; }
  if (verb === "close") { if (!settingsOpen) return true; settingsOpen = false; settingsSection = null; return "pending"; }
  if (verb === "open") {
    if (!settingsOpen) { settingsOpen = true; return "pending"; }
    if (settingsSection !== id) { settingsSection = id as DiscordSettingsSection; return "pending"; }
    return true;
  }
  if (!settingsOpen || !settingsSection) return verb === "read" ? null : false;
  const page = settingsPages[settingsSection];
  if (verb === "read") return { section: settingsSection, title: page.title, controls: page.controls.map(({ options, ...control }) => control.kind === "radio" ? { ...control, options } : control) };
  const control = page.controls.find((entry) => entry.id === id);
  if (!control) return false;
  const value = Number(raw);
  if (verb === "set") { control.value = control.kind === "switch" ? value === 1 : value; return true; }
  if (verb === "write") { control.value = action.split(":").slice(3).join(":"); return true; }
  if (verb === "slide") { control.value = value; if (control.text) control.text = Math.round(12 + value / 10) + "px"; return value; }
  if (verb === "options" || verb === "pick") {
    if (listOpen !== id) { listOpen = id; return "pending"; }
    listOpen = null;
    if (verb === "options") return control.options?.map((label) => ({ label, selected: label === control.value }));
    const option = control.options?.[value];
    if (!option) return false;
    control.value = option;
    return true;
  }
  return false;
}

// Something happens a while after start, to see Aster's notifications: Sara writes, Luca comes online.
let started = 0;
function happenings() {
  if (!started) started = Date.now();
  const since = Date.now() - started;
  const sara = dms.find((entry) => entry.name === "Sara Lunetta");
  if (sara && since > 20_000 && !sara.unread) sara.unread = 1;
  const luca = dms.find((entry) => entry.name === "Luca Verdi");
  if (luca && since > 30_000 && luca.status === "offline") { luca.status = "online"; luca.detail = "Online"; }
}

// ---- discord_api: Discord's data by id, as discord_api.js reads it in the real page ----
// «aster.mockDiscordLatency»: "slow" answers between 0.3 and 2.6 s, so answers come back out of order when
// the player moves quickly; "fast" answers at once; anything else between 0.15 and 0.4 s. «aster.mockDiscordFlaky»
// = "1" makes one read in five fail. Fixed cases: the member list of «Retro Handheld Italia» fails the first
// time; threads of «Aster Beta» are not visible to the player; searching «errore» fails, «lento» never answers.
const latency = localStorage.getItem("aster.mockDiscordLatency");
const lag = () => sleep(latency === "fast" ? 30 : latency === "slow" ? 300 + Math.random() * 2300 : 150 + Math.random() * 250);
const apiFailed = new Set<string>();
const notifyLevels = new Map<string, { level: number | null; muted: boolean }>();
export const mockApiLog: { op: string; key: string; at: number }[] = [];
function voiceNow() {
  const guild = voice_.inCall && voice_.guild ? guilds.find((g) => g.id === voice_.guild) : undefined;
  return { available: true, channelId: voice_.inCall ? voice_.channelId : null, guildId: voice_.inCall ? voice_.guild || null : null,
    channelName: voice_.inCall ? voice_.channel : undefined, guildName: guild?.name, connecting: false, muted: voice_.muted, deafened: voice_.deafened, self: { id: sf(1), avatar: avatar(11) },
    users: voice_.inCall ? voiceUsersOf(voice_.channelId, [["Giulia Ferri"], [], ["pixelwolf"], ["Giulia Ferri", "Davide R."], []][Math.floor(Date.now() / 2300) % 5]) : [] };
}
async function mockApi(args: Record<string, unknown>) {
  const op = String(args.op), guild = (args.guild as string | null) ?? null, channel = (args.channel as string | null) ?? null;
  const message = (args.message as string | null) ?? null, text = (args.text as string | null) ?? null, value = (args.value as string | null) ?? null;
  const ok = (data: unknown) => ({ ok: true, data: structuredClone(data) });
  const fail = (error: string) => ({ ok: false, error });
  const key = (guild ?? "@me") + "/" + (channel ?? "");
  mockApiLog.push({ op, key, at: Date.now() });
  await lag();
  if (expired) return fail("login");
  if (localStorage.getItem("aster.mockDiscordFlaky") === "1" && Math.random() < 0.2 && !op.startsWith("voice")) return fail("failed");
  const list = channel ? conversation(key, guild) : [];
  const find = () => list.find((entry) => entry.id === message);
  switch (op) {
    case "guilds": { const answer = guildsAnswer(); return answer ? ok(answer) : fail("unavailable"); }
    case "channels": return guild ? ok({ guild, channels: channels(guild) }) : fail("invalid");
    case "messages": {
      const typist = guild ? "Giulia Ferri" : dms.find((d) => d.id === channel)?.name;
      const at = value === "around" ? list.findIndex((entry) => entry.id === message) : -1;
      if (value === "around" && at < 0) return fail("notfound");
      return ok({ guild, channel, messages: at >= 0 ? list.slice(Math.max(0, at - 25), at + 25) : list.slice(-50), canSend: !(guild && channel?.endsWith("02") && guild === sf(200)), canCall: !guild && !voice_.inCall,
        typingUsers: typist && Math.floor(Date.now() / 6000) % 3 === 0 ? [typist] : undefined });
    }
    case "send": {
      const replying = message ? find() : undefined;
      const sent: DiscordMessage = { id: sf(mockConversationBase(key) + 500 + list.length), author: "Andrea", authorId: sf(1), mine: true, avatar: avatar(11),
        time: new Date().toISOString(), text: String(text), reply: replying ? { author: replying.author, text: replying.text, id: replying.id } : undefined };
      list.push(sent);
      return ok(sent);
    }
    case "edit": { const found = find(); if (!found) return fail("notfound"); found.text = String(text); found.edited = new Date().toISOString(); return ok(found); }
    case "delete": { const at = list.findIndex((entry) => entry.id === message); if (at < 0) return fail("notfound"); list.splice(at, 1); return ok(true); }
    case "react": case "unreact": {
      const found = find();
      if (!found) return fail("notfound");
      const reactions = found.reactions ??= [];
      const existing = reactions.find((entry) => (entry.key ?? entry.emoji) === value);
      if (op === "react") { if (existing) { if (!existing.me) { existing.count++; existing.me = true; } } else reactions.push({ emoji: String(value), key: String(value), count: 1, me: true }); }
      else if (existing?.me) { existing.count--; existing.me = undefined; }
      found.reactions = reactions.filter((entry) => entry.count > 0);
      return ok(true);
    }
    case "pin": case "unpin": { const found = find(); if (!found) return fail("notfound"); found.pinned = op === "pin" || undefined; return ok(true); }
    case "unread": return find() ? ok(true) : fail("notfound");
    case "pins": return ok(list.filter((entry) => entry.pinned).reverse());
    case "threads": {
      if (guild === sf(202)) return fail("forbidden");
      const base = Number(BigInt(channel!) % 1000n);
      return ok([{ id: sf(800_000 + base * 10 + 1), name: "Strategie per il boss finale", count: 42 }, { id: sf(800_000 + base * 10 + 2), name: "Foto del torneo", count: 7 },
        { id: sf(800_000 + base * 10 + 3), name: "Organizzazione serata", archived: true, count: 120 }]);
    }
    case "notify": return ok({ ...(notifyLevels.get(key) ?? { level: null, muted: false }), guildLevel: 1 });
    case "notify-set": {
      const current = notifyLevels.get(key) ?? { level: null, muted: false };
      notifyLevels.set(key, value === "mute" ? { ...current, muted: true } : value === "unmute" ? { ...current, muted: false } : { ...current, level: value === "3" ? null : Number(value) });
      return ok(true);
    }
    case "search": {
      const words = String(text).toLowerCase();
      if (words.includes("errore")) return fail("failed");
      if (words.includes("lento")) { await sleep(60_000); return fail("timeout"); }
      const hits = list.filter((entry) => !entry.system && entry.text.toLowerCase().includes(words)).reverse().slice(0, 25);
      return ok({ total: hits.length, messages: hits });
    }
    case "members": {
      if (guild === sf(201) && !apiFailed.has("members:" + key)) { apiFailed.add("members:" + key); return fail("failed"); }
      return guild ? ok(memberList(guild)) : fail("invalid");
    }
    case "profile": {
      const dm = dms.find((d) => d.id === channel);
      if (!dm) return fail("notfound");
      const n = people.findIndex((p) => p.name === dm.name);
      return ok({ name: dm.name, username: dm.name.toLowerCase().replace(/[^a-z0-9]+/g, "."), pronouns: n % 3 === 0 ? "lei/lei" : undefined,
        about: n % 2 === 0 ? "Gioco soprattutto la sera. Scrivimi per una partita!" : undefined, since: "2019-03-14T00:00:00.000Z",
        activity: people[n]?.activity?.startsWith("Sta giocando a ") ? { type: 0, name: people[n].activity!.slice(15) } : undefined, color: `hsl(${HUES[n % HUES.length]} 55% 42%)`,
        servers: guilds.slice(0, 2 + (n % 3)).map((g) => g.name), friends: people.filter((_, at) => at !== n).slice(0, 2 + (n % 2)).map((p) => p.name) });
    }
    case "voice": return ok(voiceNow());
    case "events": return ok(guild === sf(200) || guild === sf(202) ? [
      { id: sf(810_001), name: "Torneo di Natale — Rocket League", time: new Date(Date.now() + 9 * 86_400_000).toISOString(), detail: "Squadre da tre, iscrizioni nel canale #cerco-gruppo.", count: 14 },
      { id: sf(810_002), name: "Serata retro: Doom co-op", time: new Date(Date.now() + 2 * 86_400_000).toISOString(), count: 6 }] : []);
    case "voice-join": {
      const entry = guild ? channels(guild).find((c) => c.id === channel) : undefined;
      if (!entry || entry.locked) return fail(entry ? "forbidden" : "notfound");
      Object.assign(voice_, { inCall: true, guild, channel: entry.name, channelId: channel });
      return ok(voiceNow());
    }
    case "voice-leave": voice_.inCall = false; return ok(voiceNow());
    case "voice-mute": if (voice_.deafened) { voice_.deafened = false; voice_.muted = false; } else voice_.muted = !voice_.muted; return ok(voiceNow());
    case "voice-deaf": voice_.deafened = !voice_.deafened; return ok(voiceNow());
  }
  return fail("invalid");
}

export async function mockDiscordInvoke<T>(command: string, args: Record<string, unknown>): Promise<T> {
  const answer = (value: unknown) => value as T;
  if (command === "discord_api") return answer(await mockApi(args));
  if (command === "discord_open_login") {
    await sleep(900);
    expired = false;
    return answer({ ...useStore.getState().accounts, discordLinked: true });
  }
  if (command === "discord_workspace_panel") {
    await sleep(180);
    loc.guild = (args.guild as string) ?? null;
    loc.channel = (args.channel as string) ?? null;
    window.clearTimeout(renderTimer);
    const to = { ...loc };
    renderTimer = window.setTimeout(() => Object.assign(rendered, to), real ? 1500 : 0);
    return answer(null);
  }
  if (command === "discord_widget") {
    const action = String(args.action);
    if (action === "status" || action === "directory") {
      await sleep(120);
      if (callStartsIn >= 0 && callStartsIn-- === 0) voice_.inCall = true;
      happenings();
      if (cold > 0) { cold--; await sleep(700); return answer(null); }
      return answer(structuredClone(state(action === "directory")));
    }
    if (action === "mic") { if (voice_.deafened) { voice_.deafened = false; voice_.muted = false; } else voice_.muted = !voice_.muted; return answer(true); }
    if (action === "sound") { voice_.deafened = !voice_.deafened; return answer(true); }
    if (action === "events") {
      await sleep(200);
      if (eventsStep++ < 1) return answer("pending");
      eventsStep = 0;
      return answer([{ name: "Torneo di Natale — Rocket League", time: "sab 20 dic, 21:00", detail: "Squadre da tre, iscrizioni nel canale #cerco-gruppo." },
        { name: "Serata retro: Doom co-op", time: "ven 12 dic, 22:00" }]);
    }
    if (action === "leave") { voice_.inCall = false; return answer(true); }
    if (action.startsWith("friends:")) {
      if (loc.guild || loc.channel) return answer(false);
      await sleep(150);
      friendsTab = action.slice(8) as FriendsTab;
      return answer(true);
    }
    if (action.startsWith("friend-accept:") || action.startsWith("friend-ignore:")) {
      const id = action.slice(action.indexOf(":") + 1);
      const at = requests.findIndex((entry) => entry.id === id);
      if (at < 0) return answer(false);
      const [request] = requests.splice(at, 1);
      if (action.startsWith("friend-accept:")) allFriends.push({ ...request, request: undefined, status: "online", detail: "Online", messageable: true });
      return answer(true);
    }
    if (action === "members:toggle") { if (real) return answer(true); membersShown = !membersShown; return answer(!!loc.guild); }
    if (action.startsWith("presence:") || action.startsWith("custom-status:")) {
      await sleep(200);
      if (presenceStep++ < 1) return answer("pending");
      presenceStep = 0;
      if (action.startsWith("presence:")) presence = action.slice(9) as DiscordStatus | "invisible";
      else customStatus = action.slice(14);
      return answer(true);
    }
    if (action.startsWith("settings:")) return answer(await mockSettings(action.slice(9)));
    if (action.startsWith("person:")) {
      await sleep(500);
      const person = friends.find((p) => p.id === action.slice(7));
      if (!person) return answer(false);
      const dm = dms[allFriends.indexOf(person)];
      if (!dm) return answer(false);
      loc.guild = null; loc.channel = dm.id;
      return answer(dm.id);
    }
    if (action.startsWith("voice:")) {
      const [guild, channel] = action.slice(6).split("/");
      const entry = channels(guild).find((c) => c.id === channel);
      if (!entry) return answer(false);
      await sleep(400);
    Object.assign(voice_, { inCall: true, guild, channel: entry.name, channelId: channel });
      return answer(true);
    }
    return answer(false);
  }
  if (command === "discord_conversation") {
    const channel = args.channel as string, guild = (args.guild as string) ?? null;
    if (loc.channel !== channel || loc.guild !== guild) return answer(null);
    const key = (guild ?? "@me") + "/" + channel;
    const list = conversation(real && rendered.channel ? (rendered.guild ?? "@me") + "/" + rendered.channel : key, real ? rendered.guild : guild);
    if (real && ["threads", "notify", "pins"].includes(String(args.action))) { await sleep(150); return answer("pending"); }
    if (args.action === "read") {
      await sleep(260);
      // Someone types now and then.
      const typist = guild ? "Giulia Ferri" : dms.find((d) => d.id === channel)?.name;
      const typing = typist && Math.floor(Date.now() / 6000) % 3 === 0 ? typist + " sta scrivendo…" : undefined;
      const read: DiscordConversation = { messages: structuredClone(list), canSend: true, canCall: !guild && !voice_.inCall, typing,
        replying: replyingTo.get(key) };
      return answer(read);
    }
    if (args.action === "react") {
      await sleep(180);
      const target = list.find((entry) => entry.id === args.message);
      if (!target) return answer(false);
      const emoji = String(args.emoji).split("|")[0];
      const reactions = target.reactions ??= [];
      const found = reactions.find((entry) => entry.emoji === emoji);
      if (found) { found.count += found.me ? -1 : 1; found.me = !found.me; target.reactions = reactions.filter((entry) => entry.count > 0); }
      else reactions.push({ emoji, count: 1, me: true });
      return answer(true);
    }
    if (args.action === "reply") {
      const target = list.find((entry) => entry.id === args.message);
      if (!target) return answer(false);
      replyingTo.set(key, "Rispondi a " + target.author);
      replyTarget.set(key, target);
      return answer(true);
    }
    if (args.action === "reply-cancel") { replyingTo.delete(key); replyTarget.delete(key); return answer(true); }
    if (args.action === "wave") { await sleep(150); list.push({ id: sf(91_000 + list.length), author: "Andrea", mine: true, avatar: avatar(11), time: new Date().toISOString(), text: "👋" }); return answer(true); }
    if (args.action === "video") return answer(!guild);
    if (args.action === "threads") {
      await sleep(150);
      if (menuStep++ < 1) return answer("pending");
      menuStep = 0;
      return answer([{ id: sf(800_001), name: "Strategie per il boss finale" }, { id: sf(800_002), name: "Foto del torneo" }]);
    }
    if (args.action === "notify" || args.action === "notify-set") {
      await sleep(150);
      if (menuStep++ < 1) return answer("pending");
      menuStep = 0;
      if (args.action === "notify-set") { channelNotify.set(key, Number(args.emoji)); return answer(true); }
      const chosen = channelNotify.get(key) ?? 0;
      return answer(["Tutti i messaggi", "Solo @menzioni", "Niente", "Silenzia il canale"].map((label, index) => ({ label, checked: index === chosen })));
    }
    if (["pin-message", "delete", "mark-unread", "edit"].includes(String(args.action))) {
      await sleep(150);
      if (menuStep++ < 1) return answer("pending");
      menuStep = 0;
      const at = list.findIndex((entry) => entry.id === args.message);
      if (at < 0) return answer(false);
      if (args.action === "delete") list.splice(at, 1);
      if (args.action === "edit") list[at] = { ...list[at], text: String(args.text) };
      return answer(true);
    }
    if (args.action === "forward") {
      await sleep(200);
      if (menuStep++ < 2) return answer("pending");
      menuStep = 0;
      const to = dms.find((d) => d.name.toLowerCase().includes(String(args.text).toLowerCase()));
      const message = list.find((entry) => entry.id === args.message);
      if (!to || !message) return answer(false);
      conversation(to.id === channel ? key : "@me/" + to.id, null).push({ id: sf(92_000 + list.length), author: "Andrea", mine: true, avatar: avatar(11),
        time: new Date().toISOString(), text: "↪ " + (message.text || "Immagine") });
      return answer(true);
    }
    if (args.action === "search") {
      await sleep(250);
      if (menuStep++ < 1) return answer("pending");
      menuStep = 0;
      const words = String(args.text).toLowerCase();
      return answer(list.filter((entry) => !entry.system && entry.text.toLowerCase().includes(words)).slice(0, 25)
        .map((entry) => ({ id: entry.id, author: entry.author, text: entry.text, time: entry.time, avatar: entry.avatar })));
    }
    if (args.action === "search-close" || args.action === "close-panels") return answer(true);
    if (args.action === "jump") { await sleep(200); return answer(list.some((entry) => entry.id === args.message)); }
    if (args.action === "profile") {
      await sleep(300);
      const dm = dms.find((d) => d.id === channel);
      if (!dm || guild) return answer(false);
      const n = people.findIndex((p) => p.name === dm.name);
      return answer({ name: dm.name, username: dm.name.toLowerCase().replace(/[^a-z0-9]+/g, "."), pronouns: n % 3 === 0 ? "lei/lei" : undefined,
        about: n % 2 === 0 ? "Gioco soprattutto la sera. Scrivimi per una partita!" : undefined, since: "2019-03-14T00:00:00.000Z",
        activity: people[n]?.activity, color: `hsl(${HUES[n % HUES.length]} 55% 42%)`,
        servers: guilds.slice(0, 2 + (n % 3)).map((g) => g.name), friends: people.filter((_, at) => at !== n).slice(0, 2 + (n % 2)).map((p) => p.name) });
    }
    if (args.action === "gifs") {
      await sleep(350);
      if (menuStep++ < 1) return answer("pending");
      menuStep = 0;
      return answer(Array.from({ length: 12 }, (_, n) => ({ id: String(n), src: picture(n * 2 + 3) })));
    }
    if (args.action === "gif-send") {
      await sleep(200);
      list.push({ id: sf(93_000 + list.length), author: "Andrea", mine: true, avatar: avatar(11), time: new Date().toISOString(), text: "", images: [picture(Number(args.emoji) * 2 + 3)] });
      return answer(true);
    }
    if (args.action === "add-to-dm") {
      await sleep(200);
      if (menuStep++ < 2) return answer("pending");
      menuStep = 0;
      list.push({ id: sf(94_000 + list.length), author: "", system: true, highlight: String(args.text), text: "Andrea ha aggiunto " + args.text + " al gruppo.", time: new Date().toISOString() });
      return answer(true);
    }
    if (args.action === "pins") {
      await sleep(200);
      return answer(list.filter((_, index) => index === 4 || index === 11).map((entry) => ({ id: entry.id, author: entry.author, text: entry.text || "Immagine", time: entry.time, avatar: entry.avatar })));
    }
    if (args.action === "send") {
      await sleep(250);
      const answering = replyTarget.get(key);
      list.push({ id: sf(90_000 + list.length), author: "Andrea", mine: true, avatar: avatar(11), time: new Date().toISOString(), text: String(args.text),
        reply: answering ? { author: answering.author, text: answering.text || "Immagine" } : undefined });
      replyingTo.delete(key); replyTarget.delete(key);
      return answer(true);
    }
    if (args.action === "call") {
      const dm = dms.find((d) => d.id === channel);
      Object.assign(voice_, { inCall: true, guild: "", channel: dm?.name ?? "", muted: false, deafened: false });
      return answer(true);
    }
  }
  return answer(null);
}
