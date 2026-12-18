import type { AssociationSource } from "./asterApi";
import { searchAssociationOptions, type AssociationCandidate } from "./gameAssociationSources";

type Match = Omit<AssociationCandidate, "fields">;
type Ranked = AssociationCandidate & { confidence: number };

const stores: AssociationSource[] = ["steam", "xbox", "playstation", "gog"];
const additional: AssociationSource[] = ["igdb", "launchbox", "nintendo", "epic", "ign", "wikipedia"];
const pending = new Map<string, Promise<Match | null>>();

function titleKey(title: string) {
  return title.normalize("NFKD").toLowerCase().replace(/\p{M}/gu, "").replaceAll("&", " and ")
    .replace(/[^\p{L}\p{N}]+/gu, "");
}

function editions(title: string) {
  return titleKey(title.replace(/(?:[: (]+)(?:for windows(?: 10)?|windows edition|pc edition|game preview)\)?$/i, "")
    .replace(/\b(?:game of the year(?: edition)?|goty edition)\b/i, "GOTY"));
}

function confidence(query: string, title: string) {
  if (titleKey(query) === titleKey(title)) return 3;
  return editions(query) === editions(title) ? 2 : 0;
}

function rank(query: string, candidates: AssociationCandidate[]): Ranked[] {
  return candidates.map((candidate) => ({ ...candidate, confidence: confidence(query, candidate.association.title) }))
    .filter((candidate) => candidate.confidence > 0)
    .sort((a, b) => b.confidence - a.confidence || (b.fields + Number(b.covers.length > 0) * 2)
      - (a.fields + Number(a.covers.length > 0) * 2));
}

async function lookupSources(sources: AssociationSource[], query: string) {
  const replies = await Promise.all(sources.map(async (source) => {
    let timer: ReturnType<typeof setTimeout> | undefined;
    try {
      return await Promise.race([
        searchAssociationOptions(source, query).catch(() => []),
        new Promise<AssociationCandidate[]>((resolve) => { timer = setTimeout(() => resolve([]), 4500); }),
      ]);
    } finally { clearTimeout(timer); }
  }));
  return replies.flat();
}

async function resolve(names: string[]): Promise<Match | null> {
  let alternatives: Ranked[] = [];
  for (const name of names) {
    const first = await lookupSources(stores, name);
    const best = rank(name, first)[0];
    const all = best && best.confidence === 3 && best.covers.length > 0 && best.fields >= 3
      ? first : [...first, ...await lookupSources(additional, name)];
    const matches = rank(name, all);
    const exact = matches.filter((item) => item.confidence === 3);
    if (exact.length) { alternatives = matches; break; }
    if (!alternatives.length) alternatives = matches;
  }
  const [winner] = alternatives;
  if (!winner) return null;
  return { association: winner.association, covers: winner.covers };
}

/** Search exact names from the executable and its nearest game folder, never transmit paths. */
export function findFolderGameAssociation(name: string, directory: string) {
  const names = [name, ...directory.split(/[\\/]/).reverse().filter((part) =>
    !/^(?:game|games|win(?:32|64|dows)?|bin(?:aries)?|x(?:64|86)|shipping|engine|common|release|recomp(?:s)?)$/i.test(part),
  )].filter((title, index, list) => {
    const key = titleKey(title);
    return key.length >= 2 && key.length <= 160 && list.findIndex((other) => titleKey(other) === key) === index;
  }).slice(0, 3);
  const key = names.map(titleKey).join("|");
  let result = pending.get(key);
  if (!result) {
    result = resolve(names);
    if (pending.size >= 300) pending.delete(pending.keys().next().value!);
    pending.set(key, result);
    const request = result;
    const discard = () => { if (pending.get(key) === request) pending.delete(key); };
    void request.then((match) => { if (!match) discard(); }, discard);
  }
  return result;
}
