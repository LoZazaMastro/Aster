import { useEffect, useRef, useState } from "react";
import { siEpicgames, siGogdotcom, siIgdb, siIgn, siPlaystation, siWikipedia } from "simple-icons";
import { gameAssociation, searchEmulationMetadata, setEmulatedGameAssociation, setGameAssociation, type AssociationSource, type GameAssociation } from "../asterApi";
import { emulationCatalog } from "../emulationCatalog";
import { searchAssociationOptions, type AssociationCandidate } from "../gameAssociationSources";
import { useScrollFocus } from "../hooks";
import { t } from "../i18n";
import { Layer, useInput } from "../input";
import { replaceAssociatedGames, toast } from "../store";
import type { Game } from "../types";
import { AsterIcon } from "./AsterIcon";
import { AsterLoader } from "./AsterLoader";
import { emulationConsoleName, hasEmulationConsoleWordmark } from "./EmulationConsoleMark";
import { FilterRibbon } from "./FilterRibbon";
import { GameWorkspace } from "./GameWorkspace";
import { SourceIcon } from "./Glyph";
import { useHints, type Hint } from "./Hints";
import { Img } from "./Img";
import { InlineKeyboard } from "./InlineKeyboard";
import { PreferenceDropdown } from "./PreferenceDropdown";
import { SetupScroll } from "./SetupScroll";
import "./game-association.css";

const PICKER_PRIORITY = Layer.modal + 4;
const sources: readonly { id: AssociationSource; label: string }[] = [
  { id: "steam", label: "Steam" },
  { id: "xbox", label: "Xbox" },
  { id: "playstation", label: "PlayStation" },
  { id: "nintendo", label: "Nintendo" },
  { id: "gog", label: "GOG" },
  { id: "epic", label: "Epic" },
  { id: "ign", label: "IGN" },
  { id: "igdb", label: "IGDB" },
  { id: "launchbox", label: "LaunchBox" },
  { id: "wikipedia", label: "Wikipedia" },
];
const brands: Partial<Record<AssociationSource, string>> = {
  playstation: siPlaystation.path, gog: siGogdotcom.path, epic: siEpicgames.path, ign: siIgn.path, igdb: siIgdb.path, wikipedia: siWikipedia.path,
};
const marks: Partial<Record<AssociationSource, string>> = { nintendo: "gamepad", launchbox: "launchbox" };

type Hit = AssociationCandidate;

const hitKey = (association: GameAssociation) => `${association.source}:${association.key ?? association.id}`;
const sameAssociation = (left: GameAssociation | null, right: GameAssociation) =>
  !!left && (left.source ?? "steam") === right.source && (right.source === "steam" ? left.id === right.id : left.key === right.key);

function SourceMark({ source }: { source: AssociationSource }) {
  const brand = brands[source];
  const mark = marks[source];
  return brand ? <svg className="source-icon" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><path d={brand} /></svg>
    : mark ? <AsterIcon name={mark} />
    : <SourceIcon source={source === "xbox" ? "xbox" : "steam"} />;
}

function EditionRow({ hit, active, current, disabled, onFocus, onSelect }: {
  hit: Hit; active: boolean; current: boolean; disabled: boolean; onFocus: () => void; onSelect: () => void;
}) {
  const { association } = hit;
  const name = sources.find((source) => source.id === association.source)?.label;
  return <button type="button" className={"setting game-edition-row" + (active ? " is-focused" : "")} disabled={disabled}
    onFocus={onFocus} onClick={onSelect}>
    <span className="game-edition-cover" aria-hidden="true">
      <SourceMark source={association.source} />
      <Img srcs={hit.covers} lazy />
    </span>
    <span className="setting-text">
      <span className="setting-label">{association.title}</span>
      <span className="setting-sub game-edition-meta">
        <SourceMark source={association.source} />
        <span>{name}</span>
        {association.year != null && <span className="game-edition-year">{association.year}</span>}
      </span>
    </span>
    {current && <span className="setting-value">{t("Current match")}</span>}
  </button>;
}

/** Picks the game a library entry stands for, from Steam, the Xbox Store, the PlayStation Store
 *  or IGN. `onSaved` runs instead of `onClose` once a choice is saved. With `onPick` nothing is
 *  saved: the choice (and its covers) goes back to the caller, for a game not in the library yet,
 *  and `association` is the one shown as current. */
export function GameAssociationPicker({ game, onClose, onSaved, onPick, association: chosen, platformTitle }: {
  game: Game; onClose: () => void; onSaved?: (association: GameAssociation | null) => void;
  onPick?: (association: GameAssociation | null, covers: string[]) => void; association?: GameAssociation | null;
  platformTitle?: string;
}) {
  const platform = game.emulationPlatform;
  const allowedSources = platform ? sources.filter(({ id }) => id === "launchbox") : sources;
  const [query, setQuery] = useState(game.name);
  const [selectedSource, setSource] = useState<AssociationSource>("steam");
  const source = platform ? "launchbox" : selectedSource;
  // A port of an older game (one running on the Switch emulator, say) has its record under the console it
  // first came out on. Only for a game already in the library: at review the choice goes back to the
  // caller, which files it under the game's own console.
  const [consoles, setConsoles] = useState<readonly { id: string; label: string }[]>([]);
  const [searchPlatform, setSearchPlatform] = useState(platform);
  const [consoleOpen, setConsoleOpen] = useState(false);
  const [consoleFocus, setConsoleFocus] = useState(platform ?? "");
  const chooser = !!platform && !onPick && consoles.some(({ id }) => id === platform);
  const lookup = chooser ? searchPlatform ?? platform : platform;
  useEffect(() => {
    if (!platform || onPick) return;
    let active = true;
    void emulationCatalog().then((items) => {
      if (active) setConsoles(items.map(({ id, name }) => ({ id, label: hasEmulationConsoleWordmark(id) ? emulationConsoleName(id) : t(name) })));
    }, () => {});
    return () => { active = false; };
  }, [platform, !onPick]);
  const [current, setCurrent] = useState<GameAssociation | null>(chosen ?? null);
  const [found, setFound] = useState<{ key: string; items: Hit[]; failed?: boolean }>();
  const [edit, setEdit] = useState(false);
  const [saving, setSaving] = useState(false);
  const [selected, setSelected] = useState("search");
  const input = useRef<HTMLInputElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const term = query.trim();
  const searchKey = (lookup ?? source) + ":" + term;
  useEffect(() => {
    let active = true;
    if (chosen === undefined && platform) {
      setCurrent(game.emulationAssociationId ? { source: "launchbox", id: 0, key: String(game.emulationAssociationId), title: game.name } : null);
    } else if (chosen === undefined) {
      void gameAssociation(game.id).then((value) => { if (active) setCurrent(value); }).catch(() => {});
    } else {
      setCurrent(chosen);
    }
    return () => { active = false; };
  }, [game.id, game.name, game.emulationAssociationId, platform, chosen]);
  useEffect(() => {
    let active = true;
    if (term.length < 2) return;
    const timer = window.setTimeout(() => {
      const request: Promise<Hit[]> = lookup
        ? searchEmulationMetadata(lookup, term).then(hits => hits
          .filter(hit => hit.platform === lookup)
          .map(hit => ({
            association: { source: "launchbox", id: 0, key: String(hit.id), title: hit.title, year: hit.year },
            covers: hit.covers, fields: hit.year ? 1 : 0,
          })))
        : searchAssociationOptions(source, term);
      void request.then((items) => {
        if (active) setFound({ key: searchKey, items });
      }, () => {
        if (active) setFound({ key: searchKey, items: [], failed: true });
      });
      // Andrea, 11 Dec: typing with the pad, 170 ms sent a search per letter and LaunchBox closed after three.
    }, 480);
    return () => { active = false; window.clearTimeout(timer); };
  }, [source, term, searchKey, lookup]);

  const save = async (association: GameAssociation | null, covers: string[] = []) => {
    if (saving) return;
    if (onPick) return onPick(association, covers);
    setSaving(true);
    try {
      const games = platform ? await setEmulatedGameAssociation(game.id, association ? Number(association.key) : null,
          association && lookup && lookup !== platform ? lookup : undefined)
        : await setGameAssociation(game.id, association);
      replaceAssociatedGames(games, [game.id]);
      if (onSaved) onSaved(association);
      else onClose();
    } catch {
      toast(t("Could not save game association"), "warn");
    } finally {
      setSaving(false);
    }
  };
  const response = found?.key === searchKey ? found : undefined;
  const results = response?.items ?? [];
  const options = [...(chooser ? ["console"] : []), "search", ...results.map((hit) => hitKey(hit.association)), ...(current ? ["reset"] : [])];
  const index = Math.max(0, options.indexOf(selected));
  const focus = options[index];
  useScrollFocus(list, focus);
  const onBack = () => { if (!saving) onClose(); };
  const move = (offset: number) => {
    const next = options[index + offset];
    if (!next) return "edge";
    if (next !== "search") input.current?.blur();
    setSelected(next);
  };
  const changeSource = (next: AssociationSource) => {
    if (next === source) return;
    setSource(next);
    setSelected("search");
    list.current?.scrollTo({ top: 0 });
  };
  const openConsoles = () => {
    if (saving || !lookup) return;
    setConsoleFocus(lookup);
    setSelected("console");
    setConsoleOpen(true);
  };
  const chooseConsole = (id: string) => {
    setConsoleOpen(false);
    if (id === lookup) return;
    setSearchPlatform(id);
    list.current?.scrollTo({ top: 0 });
  };
  useInput((action) => {
    if (action === "b") return setConsoleOpen(false);
    if (action === "a") return chooseConsole(consoleFocus);
    if (action === "up" || action === "down") {
      const next = consoles[consoles.findIndex(({ id }) => id === consoleFocus) + (action === "up" ? -1 : 1)];
      return next ? setConsoleFocus(next.id) : "edge";
    }
    return "silent";
  }, PICKER_PRIORITY + 1, consoleOpen);
  useHints([["a", "Select"], ["b", "Back"]], PICKER_PRIORITY + 1, consoleOpen);
  const activate = () => {
    if (focus === "console") openConsoles();
    else if (focus === "search") setEdit(true);
    else if (focus === "reset") void save(null);
    else {
      const hit = results[index - 1];
      if (hit) void save(hit.association, hit.covers);
    }
  };
  useInput((action) => {
    if (saving) return "silent";
    if (action === "b") return onBack();
    if (action === "lb" || action === "rb") {
      const next = allowedSources[allowedSources.findIndex(({ id }) => id === source) + (action === "lb" ? -1 : 1)];
      return next ? changeSource(next.id) : "edge";
    }
    if (action === "up" || action === "down") return move(action === "up" ? -1 : 1);
    if (action === "a") return activate();
    return "silent";
  }, PICKER_PRIORITY, !edit && !consoleOpen);
  const hints: Hint[] = [["a", focus === "search" ? "Edit" : "Select"]];
  if (!platform) hints.push([["lb", "rb"], "Source"]);
  hints.push(["b", "Back"]);
  useHints(hints, PICKER_PRIORITY, !edit && !consoleOpen);

  const searchTitle = t("Search editions");
  const searching = term.length >= 2 && !response;
  const status = term.length < 2 ? "Enter a game title"
    : !response ? null
    : response.failed ? "Game catalog unavailable"
    : !results.length ? "No editions found" : null;
  return <>
    <GameWorkspace game={game} title={t("Correct association")} className="game-workspace-association" entryKey="association">
      <div className="game-association" aria-busy={saving || searching || undefined}>
        {chooser && lookup ? <div className="game-association-console">
          <PreferenceDropdown id="association-console" label={t("Console")} selected={lookup} options={consoles}
            open={consoleOpen} focused={!edit && focus === "console"} optionFocus={consoleFocus}
            onOpen={() => consoleOpen ? setConsoleOpen(false) : openConsoles()} onFocus={() => setSelected("console")}
            onFocusOption={setConsoleFocus} onSelect={chooseConsole} onDismiss={() => setConsoleOpen(false)} />
        </div> : platform ? <p className="game-association-platform">{platformTitle ?? platform.toUpperCase()}</p> :
          <FilterRibbon appearance="text" items={allowedSources} value={source} label={t("Source")} onSelect={changeSource} buttons={["lb", "rb"]} showAll />}
        <div className="game-association-search">
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" aria-hidden="true">
            <circle cx="10.5" cy="10.5" r="5.8" /><path d="m15 15 5 5" />
          </svg>
          <input ref={input} type="search" className={"prompt-input aster-keyboard-field" + (focus === "search" ? " is-focused" : "")}
            aria-label={searchTitle} placeholder={searchTitle} value={query} maxLength={120} disabled={saving}
            onFocus={() => setSelected("search")} onChange={(event) => setQuery(event.target.value)}
            onKeyDown={(event) => {
              if (edit || event.key !== "Enter") return;
              event.stopPropagation();
              if (event.nativeEvent.isComposing) return;
              event.preventDefault();
              move(1);
            }} />
        </div>
        {searching && <div className="game-association-loading"><AsterLoader variant="block" delay={200} /></div>}
        {status && <p className="game-association-status" role="status">{t(status)}</p>}
        {(results.length > 0 || current) && <SetupScroll viewportRef={list} label={t("Editions")}
          frameClassName="is-panel-list game-edition-results" className="game-edition-list">
          {results.map((hit) => {
            const key = hitKey(hit.association);
            return <EditionRow key={key} hit={hit} current={sameAssociation(current, hit.association)}
              active={!edit && focus === key} disabled={saving || edit}
              onFocus={() => setSelected(key)} onSelect={() => void save(hit.association, hit.covers)} />;
          })}
          {current && <button type="button" className={"setting game-edition-reset" + (!edit && focus === "reset" ? " is-focused" : "")}
            disabled={saving || edit} onFocus={() => setSelected("reset")} onClick={() => void save(null)}>
            <span className="setting-label">{t("Restore automatic match")}</span>
          </button>}
        </SetupScroll>}
      </div>
    </GameWorkspace>
    {edit && <InlineKeyboard search field={input} value={query} maxLength={120} inputPriority={PICKER_PRIORITY + 1}
      onChange={setQuery} onConfirm={(value) => { setQuery(value.trim().slice(0, 120)); setEdit(false); }}
      onCancel={() => setEdit(false)} />}
  </>;
}
