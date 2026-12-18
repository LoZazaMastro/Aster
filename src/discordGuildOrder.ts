/* The order of Discord's servers, in one place.

   Aster hears about the servers from several sources, and each lists them its own way:
   · the client's sorted store (discord_api.js): Discord's own order with its folders, the one the player arranged;
   · the same store before the player's settings arrived, Discord's REST list, a list missing servers that are
     not loaded yet: every one in some other order, or without folders;
   · the hidden page's server bar (discord_widget.js): what is drawn, by its place on screen, often in part;
   · what the previous session saved.
   Shown as they come, the servers would jump every time the source changes. So the order is remembered apart
   from the lists, and every list is shown in the remembered order:
   · only an order of higher or equal rank replaces the remembered one: the client's (2), then a whole pass of
     the page's bar (1), then anything else (0, only when nothing is remembered yet);
   · any other list is sorted by the remembered order and takes its folders from it; it never changes it;
   · a server not remembered yet goes to the end, in the order it was first seen, until an order of rank comes;
   · a server that left goes away with the next order of rank, which no longer names it;
   · a list that lacks servers never removes them from the remembered order.
   Pure functions: discord.ts keeps the remembered order (and saves it), discordGuildOrder.test.mjs tests them. */

export type GuildLike = { id: string; folder?: string };
/** `rank`: where `ids` came from, see above. `folders`: the folder of each server that is in one. */
export type GuildOrder = { v: 1; account?: string; rank: 0 | 1 | 2; ids: string[]; folders: Record<string, string> };
export type GuildAuthority = "client" | "page" | "none";
export type GuildSource = {
  entries: readonly GuildLike[];
  /** Every server in the source's order, also those it has no entry for (not loaded yet). Default: the entries. */
  order?: readonly string[];
  authority: GuildAuthority;
  /** False when the source knows the order but not the folders: the remembered folders stay. */
  folders?: boolean;
  account?: string;
};

const RANK: Record<GuildAuthority, 0 | 1 | 2> = { none: 0, page: 1, client: 2 };
const unique = (ids: readonly unknown[]) => [...new Set(ids.filter((id): id is string => typeof id === "string" && id.length > 0))];

export function emptyGuildOrder(account?: string): GuildOrder { return { v: 1, account, rank: 0, ids: [], folders: {} }; }

/** What was saved, checked; a plain list of ids is what earlier versions saved. */
export function parseGuildOrder(saved: unknown): GuildOrder {
  if (Array.isArray(saved)) return { ...emptyGuildOrder(), rank: 1, ids: unique(saved) };
  if (!saved || typeof saved !== "object") return emptyGuildOrder();
  const value = saved as Partial<GuildOrder>;
  if (value.v !== 1 || !Array.isArray(value.ids)) return emptyGuildOrder();
  const folders: Record<string, string> = {};
  if (value.folders && typeof value.folders === "object") for (const [id, name] of Object.entries(value.folders)) if (typeof name === "string") folders[id] = name;
  return { v: 1, account: typeof value.account === "string" ? value.account : undefined, rank: value.rank === 2 ? 2 : value.rank === 1 ? 1 : 0, ids: unique(value.ids), folders };
}

/** The remembered order after hearing a source. Returns `memory` itself when nothing changed. */
export function learnGuildOrder(memory: GuildOrder, source: GuildSource): GuildOrder {
  // Another account: nothing of the previous one applies.
  if (source.account && memory.account && source.account !== memory.account) memory = emptyGuildOrder(source.account);
  else if (source.account && !memory.account) memory = { ...memory, account: source.account };
  const ids = unique(source.order ?? source.entries.map((entry) => entry.id));
  if (!ids.length) return memory;
  const rank = RANK[source.authority];
  const said = new Map(source.entries.map((entry) => [entry.id, entry.folder]));
  if (!memory.ids.length || (rank > 0 && rank >= memory.rank)) {
    const folders: Record<string, string> = {};
    for (const id of ids) {
      // A server the source names without an entry, or a source without folders: its folder is the remembered one.
      const folder = source.folders !== false && said.has(id) ? said.get(id) : memory.folders[id];
      if (folder) folders[id] = folder;
    }
    const same = rank === memory.rank && ids.length === memory.ids.length && ids.every((id, index) => id === memory.ids[index])
      && Object.keys(folders).length === Object.keys(memory.folders).length && ids.every((id) => folders[id] === memory.folders[id]);
    return same ? memory : { v: 1, account: memory.account, rank, ids, folders };
  }
  // A lesser source: its order is not taken; servers it is the first to name are remembered at the end.
  const known = new Set(memory.ids);
  const fresh = ids.filter((id) => !known.has(id));
  if (!fresh.length) return memory;
  const folders = { ...memory.folders };
  for (const id of fresh) { const folder = said.get(id); if (folder) folders[id] = folder; }
  return { ...memory, ids: [...memory.ids, ...fresh], folders };
}

/** A list that lacks servers its own order names (not loaded yet), with those taken from what was known. */
export function fillGuilds<T extends GuildLike>(entries: readonly T[], order: readonly string[] | undefined, known: readonly T[] | undefined): T[] {
  if (!order?.length || !known?.length) return [...entries];
  const have = new Set(entries.map((entry) => entry.id));
  const pool = new Map<string, T>();
  for (const entry of known) if (!pool.has(entry.id)) pool.set(entry.id, entry);
  const out = [...entries];
  for (const id of order) {
    const entry = have.has(id) ? undefined : pool.get(id);
    if (entry) { out.push(entry); have.add(id); }
  }
  return out;
}

/** Any list of servers in the remembered order, with the remembered folders; servers not remembered go last, as they came. */
export function orderGuilds<T extends GuildLike>(entries: readonly T[], memory: GuildOrder): T[] {
  const place = new Map(memory.ids.map((id, index) => [id, index]));
  const seen = new Set<string>();
  const rows: { entry: T; at: number }[] = [];
  entries.forEach((entry, index) => {
    if (!entry?.id || seen.has(entry.id)) return;
    seen.add(entry.id);
    const known = place.get(entry.id);
    // The client's folders are the ones shown, whoever lists the server: the page names folders in its own words.
    const folder = known !== undefined && memory.rank === 2 ? memory.folders[entry.id] : entry.folder ?? memory.folders[entry.id];
    rows.push({ entry: folder === entry.folder ? entry : { ...entry, folder }, at: known ?? memory.ids.length + index });
  });
  return rows.sort((a, b) => a.at - b.at).map((row) => row.entry);
}
