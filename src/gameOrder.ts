/**
 * The one alphabetical order of games, everywhere a list goes by name: the Library's tabs and grids,
 * the Home shelves' ties, Apps, Game Pass. A game's «Sort as» (its properties, as in Steam) stands in for
 * its title. ™ ® © don't count, and numbers go in natural order: «LEGO® The Lord of the Rings™ 2»
 * comes right after «LEGO® The Lord of the Rings™», and «Game 10» after «Game 9».
 *
 * No imports on purpose: the tests load this file as it is.
 */

export type NamedGame = { name: string; sortAs?: string | null };

/** The name a game is sorted by: its «Sort as» when it has one, else its title. */
export const gameSortName = (game: NamedGame) => game.sortAs?.trim() || game.name;

const plain = (name: string) => name.replace(/[™®©\u24C7\u24E1\u2117]/g, "").replace(/_/g, " ").replace(/\s+/g, " ").trim();

const collators = new Map<string, Intl.Collator>();
function collator(locale?: string) {
  const key = locale ?? "";
  let found = collators.get(key);
  if (!found) {
    found = new Intl.Collator(locale || undefined, { sensitivity: "base", numeric: true });
    collators.set(key, found);
  }
  return found;
}

/** Two names in title order; the symbols only break a tie, so the order is always the same. */
export function compareSortNames(a: string, b: string, locale?: string) {
  const order = collator(locale);
  return order.compare(plain(a), plain(b)) || order.compare(a, b);
}

/** Two games by the name each is sorted by. */
export function compareGames(a: NamedGame, b: NamedGame, locale?: string) {
  return compareSortNames(gameSortName(a), gameSortName(b), locale);
}

/** `compareGames` for one locale, ready for `Array.prototype.sort`. */
export const gameNameOrder = (locale?: string) => (a: NamedGame, b: NamedGame) => compareGames(a, b, locale);

/**
 * Puts the games that have a «Sort as» into a list ordered another way (A–Z keeps a saga in the order
 * it came out, so its titles aren't alphabetical). Each one goes right after the game whose own sort
 * name comes last among those not after its «Sort as»: in a plain alphabetical list that is exactly
 * its alphabetical place, and inside a saga it lands next to the game it was named after. Ones that
 * share a place keep their own alphabetical order.
 */
export function placeBySortName<T extends NamedGame>(ordered: readonly T[], chosen: readonly T[], locale?: string): T[] {
  if (!chosen.length) return [...ordered];
  const names = ordered.map(gameSortName);
  const after = new Map<number, T[]>();
  for (const game of [...chosen].sort((a, b) => compareGames(a, b, locale))) {
    const wanted = gameSortName(game);
    let place = -1;
    for (let i = 0; i < names.length; i++) {
      if (compareSortNames(names[i], wanted, locale) > 0) continue;
      if (place < 0 || compareSortNames(names[i], names[place], locale) >= 0) place = i;
    }
    const bucket = after.get(place);
    if (bucket) bucket.push(game);
    else after.set(place, [game]);
  }
  const result: T[] = [...(after.get(-1) ?? [])];
  ordered.forEach((game, i) => result.push(game, ...(after.get(i) ?? [])));
  return result;
}
