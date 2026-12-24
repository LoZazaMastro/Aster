import { useMemo } from "react";
import { locale, t } from "../i18n";
import { gamePassGames, useStore, xboxPage } from "../store";
import type { Game } from "../types";
import { gameNameOrder } from "../gameOrder";
import { Browse, uniqueGames, type Mode, type Pager, type Shelf } from "./Browse";
import "./game-pass-covers.css";

/** Xbox Store queries use the English genre names. */
const STORE_GENRES = ["Action & adventure", "Shooter", "Role playing", "Racing & flying", "Strategy", "Simulation", "Sports", "Fighting", "Platformer", "Puzzle & trivia", "Family & kids", "Card & board"];
const storePager = (list: string, genre: string | null = null): Pager => (_, page) => xboxPage(list, genre, page + 1);

export function GamePass({ active }: { active: boolean }) {
  const games = useStore((s) => s.games);
  const catalog = useStore((s) => s.catalog);
  const enabled = useStore((s) => !!s.settings?.gamePass && !!s.settings?.sources.xbox);

  const modes = useMemo<Mode[]>(() => {
    const all = enabled ? uniqueGames(gamePassGames(games, catalog)) : [];
    const tagged = (tag: string) => all.filter((game) => game.tags?.includes(tag));
    const shelves: Shelf[] = [
      { id: "new", title: "Recently added", games: tagged("new") },
      { id: "leaving", title: "Leaving soon", games: tagged("leaving") },
      { id: "popular", title: "Most popular", games: tagged("popular") },
      { id: "eaplay", title: "EA Play", games: tagged("eaplay") },
      { id: "all", title: "All of Game Pass", games: [...all].sort(gameNameOrder(locale())) },
    ];
    return [{
      id: "pass", label: "XBOX Game Pass",
      ...(all.length ? { shelves: shelves.filter((shelf) => shelf.games.length) } : { games: [] }),
    }];
  }, [catalog, enabled, games]);

  return <Browse active={active} label={t("XBOX Game Pass")} modes={modes} xbox
    emptyText={enabled ? undefined : t("Off")} />;
}

export function XboxStore({ active }: { active: boolean }) {
  const games = useStore((s) => s.games);
  const catalog = useStore((s) => s.catalog);
  const storeShelves = useStore((s) => s.xboxStore);

  // An installed or subscribed copy can still play or install from the store's page.
  const own = useMemo(() => {
    const all = gamePassGames(games, catalog);
    const pass = new Map(catalog.map((game, index) => [game.id.replace("gamepass:", "msstore:"), all[index]]));
    const library = new Map(games.filter((game) => game.source === "xbox").map((game) => [game.sourceId.toLowerCase(), game]));
    return (game: Game) => pass.get(game.id) ?? library.get(game.sourceId.toLowerCase()) ?? game;
  }, [catalog, games]);

  const modes = useMemo<Mode[]>(() => {
    const featured = storeShelves?.filter((shelf) => shelf.games.length).map((shelf) => ({
      ...shelf, games: shelf.games.map(own), pager: storePager(shelf.id),
    }));
    return [
      ...(featured?.length ? [{ id: "featured", label: "Featured", shelves: featured }] : []),
      { id: "all", label: "All games", pager: storePager("popular") },
      ...STORE_GENRES.map((genre) => ({ id: genre, label: genre, pager: storePager("popular", genre) })),
    ];
  }, [own, storeShelves]);

  return <Browse active={active} label={t("Xbox Store")} modes={modes} own={own} xbox />;
}
