// What a film's or a series' page shows beyond its add-on's details: the people with their faces,
// the scores, the saga and the trailer behind the title. Nothing here needs a
// key or an account: the people, the critics' scores and the saga come from Wikidata (cinema_extras.rs),
// the trailer is the one the add-on names, played by YouTube's own embed, muted.
import { motion, useIsPresent, useReducedMotion } from "motion/react";
import { useEffect, useLayoutEffect, useRef, useState, type ReactNode, type Ref } from "react";
import { createPortal } from "react-dom";
import imdbLogo from "../assets/imdb.png";
import { api, isTauri } from "../api";
import { invoke } from "../asterApi";
import { AsterEye } from "../components/AsterEye";
import { AsterLoader } from "../components/AsterLoader";
import { Img } from "../components/Img";
import { backdropDismiss } from "../components/backdropDismiss";
import { useHints } from "../components/Hints";
import { useScrollFocus } from "../hooks";
import { language } from "../i18n";
import { Layer, useInput } from "../input";
import { cinemaText as c } from "../locales/cinema";
import { claimCinemaAudio } from "../gameThemePreviewAudio";
import type { Meta } from "../stremio";
import "./cinema-extras.css";

export type CinemaPerson = { id?: string; name: string; role: "director" | "cast"; character?: string; photo?: string };
export type CinemaScore = { source: "rottenTomatoes" | "metacritic"; value: number };
export type CinemaSagaPart = { imdb: string; name: string; year?: number; releaseDate?: string; series?: boolean };
export type CinemaSagaInfo = { name: string; parts: CinemaSagaPart[] };
type ExtrasData = { people: CinemaPerson[]; scores: CinemaScore[]; saga?: CinemaSagaInfo };
type Cached<T> = { value: T; fresh: boolean };
type Memory<T> = { value: T; until: number };
type ExtraPart = typeof PARTS[number];
export type TitleExtras = ExtrasData & { pending: Record<ExtraPart, boolean> };

const imdbTitle = (id?: string) => id && /^tt\d{5,10}$/.test(id) ? id : undefined;
const PARTS = ["people", "saga", "scores"] as const;
const known = new Map<string, Memory<TitleExtras>>();
const asking = new Map<string, Set<() => void>>();
const MEMORY_LIMIT = 128;
const MEMORY_AGE = 5 * 60_000;
const RETRY_DELAY = 8000;

function remember<T>(cache: Map<string, Memory<T>>, key: string, value: T, age: number) {
  cache.delete(key);
  cache.set(key, { value, until: Date.now() + age });
  if (cache.size > MEMORY_LIMIT) {
    const oldest = cache.keys().next().value;
    if (oldest !== undefined) cache.delete(oldest);
  }
}

/** Load the disk snapshot before making any network request. Each missing part can appear on its own. */
function request(key: string, imdb: string, locale: string, includeSaga: boolean) {
  const waiting = asking.get(key);
  if (waiting) return waiting;
  const listeners = new Set<() => void>();
  asking.set(key, listeners);
  void (async () => {
    const saved = await invoke<Partial<Record<ExtraPart, Cached<ExtrasData>>>>("cinema_title_cache", {
      imdb, language: locale, includeSaga,
    }).catch(() => null);
    const previous = known.get(key)?.value;
    let extras: TitleExtras = {
      people: saved?.people?.value.people ?? previous?.people ?? [],
      scores: saved?.scores?.value.scores ?? previous?.scores ?? [],
      saga: includeSaga ? saved?.saga ? saved.saga.value.saga : previous?.saga : undefined,
      pending: { people: !saved?.people && !previous?.people.length,
        scores: !saved?.scores && !previous?.scores.length, saga: includeSaga && !saved?.saga && !previous?.saga },
    };
    const say = (age: number) => {
      remember(known, key, extras, age);
      listeners.forEach((tell) => tell());
    };
    const unresolved = PARTS.filter((part) => (part !== "saga" || includeSaga) && !saved?.[part]?.fresh);
    say(unresolved.length ? 0 : MEMORY_AGE);
    if (!unresolved.length) return;
    await new Promise((resolve) => window.setTimeout(resolve, 120));
    if (!listeners.size) return;
    let complete = true;
    await Promise.all(unresolved.map(async (part) => {
      const answer = await invoke<ExtrasData>("cinema_title_extras", { imdb, language: locale, part }).catch(() => null);
      if (!answer) complete = false;
      // An empty late answer never takes away the people already shown.
      else if (part !== "people" || answer.people.length || !extras.people.length) extras = { ...extras, [part]: answer[part] };
      extras = { ...extras, pending: { ...extras.pending, [part]: false } };
      say(0);
    }));
    say(complete ? MEMORY_AGE : RETRY_DELAY);
    const tries = retried.get(key) ?? 0;
    if (complete) retried.delete(key);
    else if (tries < EXTRAS_RETRIES) {
      retried.set(key, tries + 1);
      // The pages still showing this title ask again once the wait is over.
      // A provider backoff lasts a minute when it names no time: the waits grow past it.
      window.setTimeout(() => watching.get(key)?.forEach((tell) => tell()), EXTRAS_WAITS[tries]);
    }
  })().finally(() => {
    asking.delete(key);
  });
  return listeners;
}

/** The extras of one title: `undefined` before anything is known, `null` when there are none to ask for. */
// A part Wikidata did not answer (it may be holding requests back) is asked again while the page
// stays open, a few times, as Stremio Origin does for its faces.
const retried = new Map<string, number>();
const watching = new Map<string, Set<() => void>>();
const EXTRAS_WAITS = [RETRY_DELAY + 50, 25_000, 65_000];
const EXTRAS_RETRIES = EXTRAS_WAITS.length;
export function useTitleExtras(id: string | undefined, enabled: boolean, includeSaga: boolean) {
  const imdb = imdbTitle(id);
  const locale = language();
  const key = imdb && isTauri ? `${imdb}.${locale}.${includeSaga ? "movie" : "series"}` : undefined;
  const [tick, redraw] = useState(0);
  useEffect(() => {
    if (!key || !enabled) return;
    const tell = () => redraw((count) => count + 1);
    const set = watching.get(key) ?? new Set();
    watching.set(key, set.add(tell));
    return () => { set.delete(tell); if (!set.size) watching.delete(key); };
  }, [key, enabled]);
  useEffect(() => {
    if (!key || !imdb || !enabled) return;
    if (!asking.has(key) && (known.get(key)?.until ?? 0) > Date.now()) return;
    const tell = () => redraw((count) => count + 1);
    const listeners = request(key, imdb, locale, includeSaga);
    listeners.add(tell);
    return () => { listeners.delete(tell); };
  }, [key, imdb, enabled, locale, includeSaga, tick]);
  return key ? known.get(key)?.value : null;
}
const ENTITIES: Record<string, string> = { amp: "&", apos: "'", quot: "\"", lt: "<", gt: ">", nbsp: " ",
  rsquo: "’", lsquo: "‘", rdquo: "”", ldquo: "“", ndash: "–", mdash: "—" };

/** A name as people read it: the add-on can send HTML entities («D&apos;Angelo», even «&amp;apos;»). */
export function personName(name: string) {
  let text = name;
  for (let pass = 0; pass < 2 && text.includes("&"); pass++) {
    text = text.replace(/&(#x[0-9a-f]{1,6}|#\d{1,7}|[a-z]{2,6});/gi, (whole, code: string) => {
      if (code[0] !== "#") return ENTITIES[code.toLowerCase()] ?? whole;
      const point = code[1] === "x" || code[1] === "X" ? Number.parseInt(code.slice(2), 16) : Number.parseInt(code.slice(1), 10);
      return point > 0 && point <= 0x10ffff && (point < 0xd800 || point > 0xdfff) ? String.fromCodePoint(point) : whole;
    });
  }
  return text.replace(/\s+/g, " ").trim();
}

/** What two spellings of one name share: no accents, case, apostrophes or punctuation. */
export const nameKey = (name: string) => personName(name).normalize("NFKD").replace(/\p{M}/gu, "")
  .toLowerCase().replace(/[^\p{L}\p{N}]+/gu, " ").trim();

/** «Destin Daniel Cretton» and «Destin Cretton»: same first name or initial and same surname. Only
 *  trusted inside one title and one role, and only when a single credit fits (as Stremio Origin does). */
function nameVariant(a: string, b: string) {
  const left = a.split(" "), right = b.split(" ");
  if (left.length < 2 || right.length < 2 || left.at(-1) !== right.at(-1) || a === b) return false;
  const [x, y] = [left[0], right[0]];
  return x === y || (x.length === 1 && y.startsWith(x)) || (y.length === 1 && x.startsWith(y));
}

// The faces and identities met on other titles this session: the same person keeps the same face.
const faces = new Map<string, string>();
const identities = new Map<string, Set<string>>();
function learn(person: CinemaPerson) {
  if (!person.id) return;
  if (person.photo) faces.set(person.id, person.photo);
  const key = nameKey(person.name);
  if (key) identities.set(key, (identities.get(key) ?? new Set()).add(person.id));
}

export type CreditedPerson = CinemaPerson & { key: string };

/** Enrich the add-on's credits in place so the people already shown keep their cells, and their focus.
 *  One cell a person: a confirmed identity (one Wikidata entity) is merged across spellings and roles;
 *  two people with the same name and different entities stay apart. */
export function creditPeople(meta: Meta, enriched: readonly CinemaPerson[] = []): CreditedPerson[] {
  const names = (values: Meta["cast"]) => (Array.isArray(values) ? values : typeof values === "string" ? values.split(",") : [])
    .map((person) => personName((typeof person === "string" ? person : person?.name) ?? "")).filter((name) => !!nameKey(name));
  const slots: CreditedPerson[] = [];
  const add = (person: CinemaPerson, key: string) => {
    const slot = { ...person, key };
    slots.push(slot);
    return slot;
  };
  for (const name of meta.type === "series" ? [] : names(meta.director).slice(0, 2)) {
    const key = nameKey(name);
    if (!slots.some((slot) => nameKey(slot.name) === key)) add({ name, role: "director" }, `director:${key}`);
  }
  // A director who also plays is one cell, under their direction.
  for (const name of names(meta.cast)) {
    const key = nameKey(name);
    if (!slots.some((slot) => nameKey(slot.name) === key)) add({ name, role: "cast" }, `cast:${key}`);
  }
  const free = (slot: CreditedPerson, person: CinemaPerson) => !slot.id || slot.id === person.id;
  for (const given of enriched) {
    const person = { ...given, name: personName(given.name) };
    const key = nameKey(person.name);
    if (!key) continue;
    learn(person);
    const open = slots.filter((slot) => free(slot, person));
    const variants = open.filter((slot) => slot.role === person.role && nameVariant(nameKey(slot.name), key));
    // The add-on's own spelling first, so its cell takes the entity; cells left with the same entity fold below.
    const slot = open.find((item) => item.role === person.role && nameKey(item.name) === key)
      ?? open.find((item) => nameKey(item.name) === key)
      ?? (person.id ? slots.find((item) => item.id === person.id) : undefined)
      ?? (variants.length === 1 ? variants[0] : undefined);
    if (!slot) { add(person, person.id ? `id:${person.id}` : `${person.role}:${key}`); continue; }
    slot.id ??= person.id;
    slot.photo ??= person.photo;
    if (person.role === "cast" && person.character) slot.character ??= person.character;
  }
  // An entity confirmed later for an earlier cell (a name looked up after the title's own list) folds
  // the later cell into it.
  const people: CreditedPerson[] = [];
  for (const slot of slots) {
    const first = slot.id ? people.find((item) => item.id === slot.id) : undefined;
    if (!first) { people.push(slot); continue; }
    first.photo ??= slot.photo;
    first.character ??= slot.character;
  }
  for (const person of people) {
    // A name met on another title under one single entity is that person here too.
    const known = !person.id ? identities.get(nameKey(person.name)) : undefined;
    if (known?.size === 1 && !people.some((item) => known.has(item.id ?? ""))) person.id = [...known][0];
    if (person.id && !person.photo) person.photo = faces.get(person.id);
  }
  return people;
}

function Face({ person }: { person: CinemaPerson }) {
  return <span className="cinema-person-face">
    <svg aria-hidden="true" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round">
      <path d="M12 12.2a3.9 3.9 0 1 0 0-7.8 3.9 3.9 0 0 0 0 7.8ZM4.6 20.2c.9-3.4 3.8-5.2 7.4-5.2s6.5 1.8 7.4 5.2" />
    </svg>
    {person.photo && <Img srcs={[person.photo]} keepDecoded />}
  </span>;
}

/** The row of the people of a title, directors first: as many as fit in one line, so nothing is ever cut in half.
 *  Each can be chosen: A opens their films and series. */
export function CinemaPeople({ people, waiting, focused, attrs, onOpen }: {
  people: CreditedPerson[]; waiting?: boolean; focused?: string | null;
  attrs?: (id: string) => Record<string, unknown>; onOpen?: (person: CreditedPerson) => void;
}) {
  const row = useRef<HTMLUListElement>(null);
  const [fit, setFit] = useState(12);
  const shown = waiting || people.length > 0;
  const available = people.length > 0;
  useLayoutEffect(() => {
    const box = row.current;
    if (!box) return;
    const measure = () => {
      const tile = box.firstElementChild as HTMLElement | null;
      if (!tile?.offsetWidth) return;
      const gap = Number.parseFloat(getComputedStyle(box).columnGap) || 0;
      setFit(Math.max(1, Math.min(12, Math.floor((box.clientWidth + gap) / (tile.offsetWidth + gap)))));
    };
    measure();
    const watch = new ResizeObserver(measure);
    watch.observe(box);
    return () => watch.disconnect();
  }, [shown, available]);
  if (!shown) return null;
  return <section className="cinema-people" aria-label={c("Cast")} aria-busy={waiting || undefined}>
      <ul ref={row} className="cinema-people-row">
        {waiting && !available && Array.from({ length: Math.min(fit, 6) }, (_, index) => <li key={index} aria-hidden="true">
          <span className="cinema-person"><span className="cinema-person-face cinema-person-placeholder" /></span>
        </li>)}
        {people.slice(0, fit).map((person) => {
          // Every person can be chosen at once, with or without a face, a role or an entity: the cell's
          // key never changes as details arrive, so neither does the focus.
          const id = attrs && onOpen ? `person:${person.key}` : undefined;
          const role = person.role === "director"
            ? [c("Directed by"), person.character].filter(Boolean).join(" · ") : person.character ?? "";
          const body = <>
            <Face person={person} />
            <strong>{person.name}</strong>
            <small>{role}</small>
          </>;
          return <li key={person.key}>
            {id ? <button type="button" className={`cinema-person${focused === id ? " is-focused" : ""}`} onClick={() => onOpen!(person)} {...attrs!(id)}>{body}</button>
              : <span className="cinema-person">{body}</span>}
          </li>;
        })}
      </ul>
  </section>;
}
function Popup({ title, className = "", onClose, children, surfaceRef }: {
  title: string; className?: string; onClose: () => void; children: ReactNode; surfaceRef?: Ref<HTMLDivElement>;
}) {
  const reduced = useReducedMotion();
  const present = useIsPresent();
  const host = document.querySelector("#root > .app") ?? document.querySelector(".app") ?? document.body;
  return createPortal(<motion.div className="cinema-extras-shade" inert={!present} initial={reduced ? false : { opacity: 0 }} animate={{ opacity: 1 }}
    exit={{ opacity: 0 }} transition={{ duration: reduced ? 0 : .17 }} {...backdropDismiss(onClose)}>
    <div ref={surfaceRef} tabIndex={surfaceRef ? -1 : undefined} className={`cinema-extras ${className}`}
      role="dialog" aria-modal="true" aria-label={title}>
      <h2>{title}</h2>
      {children}
    </div>
  </motion.div>, host);
}

type ScoreTile = { id: string; name: ReactNode; value: number; shown: string; about: string };

function verdict(average: number) {
  if (average >= 80) return c("I would put it on tonight: almost everyone loved it.");
  if (average >= 62) return c("It was well received: it is worth an evening.");
  if (average >= 45) return c("Opinions are split: I am curious what you will think.");
  return c("The critics were cold on this one. You may still like it.");
}

/** The scores of a title, in a pop-up: IMDb's from the add-on, the critics' two from Wikidata. */
export function CinemaReviews({ title, imdbRating, scores, loading, onClose }: {
  title: string; imdbRating?: string; scores: CinemaScore[]; loading: boolean; onClose: () => void;
}) {
  // While it fades away it no longer answers: the page underneath has the pad back.
  const present = useIsPresent();
  const surface = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => { if (present) surface.current?.focus({ preventScroll: true }); }, [present]);
  useInput((action) => action === "b" || action === "a" || action === "menu" ? onClose() : "silent", Layer.modal, present);
  useHints([["b", "Back"]], Layer.modal, present);
  const viewers = Number.parseFloat(imdbRating ?? "");
  const critics = (source: CinemaScore["source"]) => scores.find((score) => score.source === source)?.value;
  const tomatoes = critics("rottenTomatoes");
  const metacritic = critics("metacritic");
  const tiles: ScoreTile[] = [
    ...(Number.isFinite(viewers) && viewers > 0 ? [{ id: "imdb", name: <img src={imdbLogo} alt="IMDb" />, value: viewers * 10,
      shown: `${viewers.toLocaleString(language(), { minimumFractionDigits: 1, maximumFractionDigits: 1 })} / 10`, about: c("The average vote of the viewers") }] : []),
    ...(tomatoes !== undefined ? [{ id: "tomatoes", name: "Rotten Tomatoes", value: tomatoes, shown: `${tomatoes}%`, about: c("How many critics liked it") }] : []),
    ...(metacritic !== undefined ? [{ id: "metacritic", name: "Metacritic", value: metacritic, shown: `${metacritic} / 100`, about: c("The critics’ average vote") }] : []),
  ];
  const average = tiles.length ? tiles.reduce((sum, tile) => sum + tile.value, 0) / tiles.length : undefined;
  return <Popup title={c("Reviews")} className="cinema-reviews" onClose={onClose} surfaceRef={surface}>
    <p className="cinema-reviews-title">{title}</p>
    {average !== undefined && <p className="cinema-extras-voice"><AsterEye mood="happy" size="2.3rem" /><span>{verdict(average)}</span></p>}
    <ul className="cinema-scores">
      {tiles.map((tile) => <li key={tile.id} className="cinema-score">
        <span className="cinema-score-source">{tile.name}</span>
        <strong>{tile.shown}</strong>
        <span className="cinema-score-meter" aria-hidden="true"><i style={{ transform: `scaleX(${Math.max(0, Math.min(100, tile.value)) / 100})` }} /></span>
        <small>{tile.about}</small>
      </li>)}
    </ul>
    {!tiles.length && !loading && <p className="cinema-extras-voice"><AsterEye mood="thinking" size="2.3rem" /><span>{c("I found no scores for this title yet.")}</span></p>}
    {loading && <p className="cinema-extras-note" role="status">{c("I am still asking for the critics’ scores…")}</p>}
    <p className="cinema-extras-note">{c("Scores from IMDb, Rotten Tomatoes and Metacritic, as Stremio and Wikidata report them.")}</p>
  </Popup>;
}

/** Andrea, 14 Dec: the people the add-on names whom the title's own page did not give (no face, not openable)
 * are looked up by name, once the title's people have arrived. */
// Found people are kept per title and only ever added to: an answer for another set of names, or a
// late one, never takes away a face already shown.
const namedFound = new Map<string, CinemaPerson[]>();
const namedAsked = new Map<string, Memory<number>>();
const namedAsking = new Set<string>();
/** Only the row's cells are ever shown, so those are the names asked for (the row holds at most 12). */
export const NAMED_VISIBLE = 12;
// As for the title's own people: past a provider backoff of a minute.
const NAMED_RETRIES = [8_000, 25_000, 65_000];

function keepNamed(title: string, found: readonly CinemaPerson[]) {
  const kept = namedFound.get(title) ?? [];
  const same = (a: CinemaPerson, b: CinemaPerson) => a.role === b.role && nameKey(a.name) === nameKey(b.name);
  const next = [...kept.filter((old) => !found.some((person) => same(old, person) && person.id)), ...found.filter((person) => person.id)];
  namedFound.delete(title);
  namedFound.set(title, next);
  if (namedFound.size > MEMORY_LIMIT) namedFound.delete(namedFound.keys().next().value!);
  return next;
}

export function useNamedPeople(id: string | undefined, people: readonly CinemaPerson[], ready: boolean) {
  const imdb = imdbTitle(id);
  const locale = language();
  const title = imdb && isTauri ? `${imdb}.${locale}` : undefined;
  const missing = people.slice(0, NAMED_VISIBLE).filter((person) => !person.id);
  const names = missing.map((person) => `${person.role}:${nameKey(person.name)}`).join("|");
  const key = title && ready && names ? `${title}.${names}` : undefined;
  const [tick, redraw] = useState(0);
  const wanted = useRef(missing);
  wanted.current = missing;
  useEffect(() => {
    if (!key || !imdb || !title || namedAsking.has(key) || (namedAsked.get(key)?.until ?? 0) > Date.now()) return;
    const tries = namedAsked.get(key)?.value ?? 0;
    namedAsking.add(key);
    void invoke<CinemaPerson[]>("cinema_named_people", {
      imdb, language: locale, people: wanted.current.map(({ name, role }) => ({ name, role })),
    }).then((found) => {
      keepNamed(title, found);
      remember(namedAsked, key, 0, MEMORY_AGE);
    }, () => {
      // Wikidata may be holding requests back: ask again a few times, then settle without a face.
      const wait = NAMED_RETRIES[tries];
      remember(namedAsked, key, tries + 1, wait ?? MEMORY_AGE);
      if (wait) window.setTimeout(() => redraw((count) => count + 1), wait + 50);
    }).finally(() => { namedAsking.delete(key); redraw((count) => count + 1); });
  }, [key, imdb, title, locale, tick]);
  return title ? namedFound.get(title) : undefined;
}

/** A person's films and series, asked once a session; `null` when they could not be had. */
const personTitles = new Map<string, Memory<CinemaSagaPart[] | null>>();
const personAsking = new Map<string, Set<() => void>>();
// The entity of a person the title only named, once asked for when their sheet is opened (null: none).
const resolved = new Map<string, Memory<string | null>>();
export function usePersonTitles(chosen?: CinemaPerson, titleId?: string) {
  const locale = language();
  const imdb = imdbTitle(titleId);
  const named = chosen && !chosen.id && imdb && isTauri ? `${imdb}.${locale}.${chosen.role}:${nameKey(chosen.name)}` : undefined;
  const entity = chosen?.id ?? (named ? resolved.get(named)?.value : undefined);
  const person = chosen && entity ? { ...chosen, id: entity } : chosen;
  const key = person?.id ? `${person.id}.${locale}` : undefined;
  const [, redraw] = useState(0);
  useEffect(() => {
    if (!named || !chosen || !imdb || (resolved.get(named)?.until ?? 0) > Date.now()) return;
    let live = true;
    void invoke<CinemaPerson[]>("cinema_named_people", { imdb, language: locale, people: [{ name: chosen.name, role: chosen.role }] })
      .then((found) => remember(resolved, named, found.find((item) => item.id)?.id ?? null, MEMORY_AGE),
        () => remember(resolved, named, null, RETRY_DELAY))
      .finally(() => { if (live) redraw((count) => count + 1); });
    return () => { live = false; };
  }, [named, imdb, locale]);
  useEffect(() => {
    if (!key || !person?.id) return;
    let listeners = personAsking.get(key);
    if (!listeners) {
      if ((personTitles.get(key)?.until ?? 0) > Date.now()) return;
      const current = new Set<() => void>();
      listeners = current;
      personAsking.set(key, current);
      const args = { person: person.id, language: locale };
      const say = (parts: CinemaSagaPart[] | null, age: number) => {
        remember(personTitles, key, parts, age);
        current.forEach((tell) => tell());
      };
      void (async () => {
        const saved = await invoke<Cached<CinemaSagaPart[]> | null>("cinema_person_cache", args).catch(() => null);
        if (saved) say(saved.value, saved.fresh ? MEMORY_AGE : 0);
        if (saved?.fresh || !current.size) return;
        try { say(await invoke<CinemaSagaPart[]>("cinema_person_titles", args), MEMORY_AGE); }
        catch { say(personTitles.get(key)?.value ?? null, RETRY_DELAY); }
      })().finally(() => personAsking.delete(key));
    }
    const tell = () => redraw((count) => count + 1);
    listeners.add(tell);
    return () => { listeners.delete(tell); };
  }, [key, person?.id, locale]);
  // Undefined while on the way (the sheet shows its loader), null when nothing could be found.
  if (!chosen) return null;
  if (!key) return named && resolved.get(named)?.value !== null ? undefined : null;
  return personTitles.get(key)?.value;
}

function CollectionPoster({ part, eager }: { part: CinemaSagaPart; eager: boolean }) {
  return <span className="cinema-poster">
    <strong>{part.name}</strong>
    <Img className="cinema-poster-image" srcs={[`https://images.metahub.space/poster/medium/${part.imdb}/img`]} lazy={!eager} keepDecoded />
  </span>;
}

/** Keep the top row whole when the current title already fits. Otherwise start on its row. */
function alignFilmographyStart(box: HTMLDivElement, selected: HTMLButtonElement) {
  const first = box.firstElementChild as HTMLElement | null;
  if (!first || box.scrollTop !== 0) return;
  const inset = Number.parseFloat(getComputedStyle(box).scrollPaddingBottom) || 0;
  if (selected.getBoundingClientRect().bottom <= box.getBoundingClientRect().bottom - inset) return;
  const top = selected.offsetTop - first.offsetTop;
  if (top > 0) box.scrollTo({ top, behavior: "instant" });
}

/** A collection of titles as posters on a wide sheet: a saga, or the films and series of one person.
 *  `parts` undefined while they are on their way, null when they could not be had. A opens the chosen one. */
export function CinemaCollection({ title, lead, parts, current, onPick, onClose, filmography = false }: {
  title: string; lead?: ReactNode; parts: CinemaSagaPart[] | null | undefined; current?: string;
  onPick: (part: CinemaSagaPart) => void; onClose: () => void; filmography?: boolean;
}) {
  const list = parts ?? [];
  // Until the pad moves, the choice is the title the page is on, even when the list arrives after the sheet.
  const [selection, setSelection] = useState<string>();
  const dialog = useRef<HTMLDivElement>(null);
  const grid = useRef<HTMLDivElement>(null);
  const alignedGrid = useRef<HTMLDivElement | null>(null);
  const present = useIsPresent();
  const at = Math.max(0, list.findIndex((part) => part.imdb === (selection ?? current)));
  const selected = list[at]?.imdb;
  useLayoutEffect(() => {
    if (!present) return;
    const box = grid.current;
    const card = box?.querySelector<HTMLButtonElement>(".is-focused");
    if (filmography && box && card && alignedGrid.current !== box) {
      alignedGrid.current = box;
      if (selection === undefined) alignFilmographyStart(box, card);
    }
    const target = card ?? dialog.current;
    if (target && document.activeElement !== target) target.focus({ preventScroll: true });
  }, [at, selected, present, selection, filmography]);
  useInput((action) => {
    if (action === "b" || action === "menu") return onClose();
    if (!list.length) return "silent";
    if (action === "a") return onPick(list[at]);
    if (action !== "up" && action !== "down" && action !== "left" && action !== "right") return "silent";
    // The sheet lays its posters out by its own width: a row is as long as the first one is.
    const tiles = Array.from(grid.current?.children ?? []) as HTMLElement[];
    const columns = Math.max(1, tiles.filter((tile) => tile.offsetTop === tiles[0]?.offsetTop).length);
    const next = action === "left" ? (at % columns ? at - 1 : -1) : action === "right" ? ((at + 1) % columns && at + 1 < list.length ? at + 1 : -1)
      : action === "up" ? at - columns : Math.min(at + columns, list.length - 1);
    if (next < 0 || next === at || (action === "down" && Math.floor(next / columns) === Math.floor(at / columns))) return "edge";
    return setSelection(list[next].imdb);
  }, Layer.modal, present);
  useHints(list.length ? [["a", "Select"], ["b", "Back"]] : [["b", "Back"]], Layer.modal, present);
  useScrollFocus(grid, selected, { enabled: present && !!list.length && (!filmography || selection !== undefined), retarget: true });
  return <Popup title={title} className={`cinema-collection${filmography ? " cinema-filmography" : ""}`} onClose={onClose} surfaceRef={dialog}>
    {lead}
    <div className="cinema-collection-body" aria-busy={parts === undefined || undefined}>
    {parts === undefined && <AsterLoader variant="block" delay={160} />}
    {parts !== undefined && !list.length && <p className="cinema-extras-voice"><AsterEye mood="thinking" size="2.3rem" />
      <span>{c(parts === null ? "I could not reach the list of titles. Try again in a moment." : "I found no other titles.")}</span></p>}
    {list.length > 0 && <div className="cinema-collection-grid" ref={grid}>
      {list.map((part, position) => <button key={part.imdb} type="button" className={`cinema-card${position === at ? " is-focused" : ""}`}
        tabIndex={position === at ? 0 : -1} aria-current={part.imdb === current || undefined}
        onFocus={() => { if (present && position !== at) setSelection(part.imdb); }}
        onPointerMove={(event) => { if (event.pointerType === "mouse" && (event.movementX || event.movementY) && present) setSelection(part.imdb); }}
        onClick={() => { if (present) onPick(part); }}>
        <CollectionPoster part={part} eager={position < 8 || position === at} />
        <span className="cinema-card-name">{part.name}</span>
        <small>{[part.year, part.imdb === current ? c("You are here") : undefined].filter(Boolean).join(" · ")}</small>
      </button>)}
    </div>}
    </div>
  </Popup>;
}
/** The YouTube id of the trailer an add-on names for a title. */
export function trailerId(meta?: Meta) {
  const trailers = Array.isArray(meta?.trailers) ? meta.trailers : [];
  const streams = Array.isArray(meta?.trailerStreams) ? meta.trailerStreams : [];
  // The first usable id wins: an add-on may put a whole address or nothing where the id belongs.
  return [...trailers.filter((trailer) => trailer?.type === "Trailer"), ...trailers].map((trailer) => trailer?.source)
    .concat(streams.map((stream) => stream?.ytId)).find((id): id is string => typeof id === "string" && /^[\w-]{11}$/.test(id));
}

const YOUTUBE = "https://www.youtube-nocookie.com";
/** How long a title must stay in focus before its trailer is asked for. */
const TRAILER_DWELL = 2600;
const TRAILER_FADE = 600;
const TRAILER_SOUND_FADE = 900;
/** Includes the time allowed to hold the music and the first player reports with sound. */
const TRAILER_AUDIO_PROBE_LIMIT = 2200;
/** A trailer on screen whose time hasn't moved for this long is taken away (updates come every ~270 ms). */
const STILL_LIMIT = 550;
/** YouTube draws its title and a pause button over the first seconds of playback, and again for a few
 *  seconds after every resume, even without controls: measured gone 4.5 s after play starts. The picture
 *  stays hidden until the video has played this long without a stop (Andrea, 9 Dec: never a pause mark). */
const PLAYER_CHROME = 5000;

type TrailerPlayerReport = { currentTime?: number; muted?: boolean; volume?: number };

/** The trailer of the title in focus, over its picture: muted, without controls, shown only once YouTube
 *  says it is really playing (a video that cannot be embedded is never seen) and faded away when it ends. */
export function CinemaBackdropTrailer({ id, active, audio = false, dwell = TRAILER_DWELL, onShown, priming = false, showcase = false, onReady, onUnavailable }: {
  id?: string; active: boolean; audio?: boolean; priming?: boolean; showcase?: boolean;
  onReady?: (ready: boolean) => void;
  onUnavailable?: () => void;
  /** How long the title waits in focus before its trailer is asked for (0: the screensaver chose it). */
  dwell?: number;
  /** The picture came on screen (true) or left it (false). */
  onShown?: (on: boolean) => void;
}) {
  const reduced = useReducedMotion();
  const [visible, setVisible] = useState(() => document.visibilityState === "visible");
  const [mounted, setMounted] = useState<string>();
  const [playing, setPlaying] = useState<string>();
  // The player stopped by itself: its own pause or replay mark is on the picture, so it leaves at once.
  const [cut, setCut] = useState(false);
  const frame = useRef<HTMLIFrameElement>(null);
  const soundReport = useRef<(info: TrailerPlayerReport) => void>(undefined);
  const wanted = active && visible && (!reduced || showcase) ? id : undefined;
  const unavailable = useRef(onUnavailable);
  unavailable.current = onUnavailable;
  useEffect(() => {
    const watch = () => setVisible(document.visibilityState === "visible");
    document.addEventListener("visibilitychange", watch);
    return () => document.removeEventListener("visibilitychange", watch);
  }, []);
  useEffect(() => {
    setPlaying(undefined);
    // The one leaving stays while it fades; the next waits for the title to hold the focus.
    const leave = window.setTimeout(() => setMounted((current) => current === wanted ? current : undefined), TRAILER_FADE);
    const arrive = wanted ? window.setTimeout(() => setMounted(wanted), dwell) : undefined;
    return () => { window.clearTimeout(leave); window.clearTimeout(arrive); };
  }, [wanted]);
  useEffect(() => {
    if (!mounted) return;
    const player = frame.current?.contentWindow;
    if (!player) return;
    let heardPlayback = false;
    let displayed = false;
    let state = -1;
    let tries = 0;
    let length = 0;
    let over = false;
    // While it plays, the player reports its time about every 270 ms. A picture whose time stops
    // is paused, stalled or buffering, and YouTube draws its own mark on it, even when the "paused"
    // event never reaches Aster (as after the browser holds back a video asked to play with sound).
    let lastTime = -1;
    let movedAt = 0;
    // When the player last started (or resumed) playing: its own marks are drawn for a while after that.
    let playingSince = 0;
    const leaveNow = (reason: string) => {
      if (over) return;
      over = true;
      setCut(true);
      setPlaying(undefined);
      if (isTauri) void api.log("info", `cinema trailer: taken away at once (${reason})`);
    };
    const watchdog = window.setInterval(() => {
      if (displayed && !over && performance.now() - movedAt > STILL_LIMIT) leaveNow("its time stopped");
    }, 120);
    setCut(false);
    const listen = (event: MessageEvent) => {
      if (event.origin !== YOUTUBE || event.source !== player || typeof event.data !== "string") return;
      let data;
      try { data = JSON.parse(event.data); } catch { return; }
      const info = data?.info;
      // Andrea, 11 Dec: a background trailer never shows subtitles (some videos turn them on by themselves).
      const noCaptions = () => {
        for (const module of ["captions", "cc"]) player.postMessage(JSON.stringify({ event: "command", func: "unloadModule", args: [module] }), YOUTUBE);
        player.postMessage(JSON.stringify({ event: "command", func: "setOption", args: ["captions", "track", {}] }), YOUTUBE);
      };
      if (data?.event === "onReady") {
        player.postMessage(JSON.stringify({ event: "command", func: "addEventListener", args: ["onStateChange"] }), YOUTUBE);
        player.postMessage(JSON.stringify({ event: "command", func: "addEventListener", args: ["onAutoplayBlocked"] }), YOUTUBE);
        player.postMessage(JSON.stringify({ event: "command", func: "addEventListener", args: ["onError"] }), YOUTUBE);
        noCaptions();
      }
      if (data?.event === "onAutoplayBlocked" || data?.event === "onError") {
        leaveNow(data.event === "onError" ? "playback error" : "autoplay blocked");
        unavailable.current?.();
        return;
      }
      const before = state;
      if (data?.event === "onStateChange" && typeof info === "number") state = info;
      if (typeof info?.playerState === "number") state = info.playerState;
      if (state !== before) {
        playingSince = state === 1 ? performance.now() : 0;
        if (isTauri) void api.log("info", `cinema trailer: player state ${before} -> ${state}${displayed ? " (on screen)" : ""}`);
      }
      if (typeof info?.duration === "number" && info.duration > 0) length = info.duration;
      // The player can report "cued" or "paused" before autoplay starts. After it has appeared,
      // take its picture away immediately if it could draw a pause, buffering or replay mark.
      if (displayed && [0, 2, 3, 5].includes(state)) { leaveNow(`player state ${state}`); return; }
      if (over || state !== 1 || !info || typeof info !== "object") return;
      soundReport.current?.(info);
      if (typeof info.currentTime !== "number") return;
      if (info.currentTime > lastTime + .01) { lastTime = info.currentTime; movedAt = performance.now(); }
      heardPlayback = true;
      // It leaves in its fade before the end, so the player's end screen is never seen.
      if (length > 0 && info.currentTime > length - TRAILER_FADE / 1000 - 1) { over = true; setPlaying(undefined); return; }
      // Only once the player's own title and pause button have gone (PLAYER_CHROME).
      if (!displayed && info.currentTime > 1.6 && playingSince && performance.now() - playingSince > PLAYER_CHROME) {
        displayed = true;
        setPlaying(mounted);
      }
    };
    window.addEventListener("message", listen);
    const pingPlayer = () => player.postMessage(JSON.stringify({ event: "listening", id: 1, channel: "widget" }), YOUTUBE);
    pingPlayer();
    const ping = window.setInterval(() => {
      if (heardPlayback || ++tries > 40) { window.clearInterval(ping); return; }
      pingPlayer();
    }, 400);
    return () => { window.removeEventListener("message", listen); window.clearInterval(ping); window.clearInterval(watchdog); };
  }, [mounted]);
  const pictureReady = !!mounted && playing === mounted && wanted === mounted;
  const readyReport = useRef(onReady);
  readyReport.current = onReady;
  useEffect(() => { readyReport.current?.(pictureReady); }, [pictureReady]);
  const shownReport = useRef(onShown);
  shownReport.current = onShown;
  const revealed = pictureReady && !priming;
  const reportedShown = useRef(false);
  useEffect(() => {
    if (reportedShown.current === revealed) return;
    reportedShown.current = revealed;
    shownReport.current?.(revealed);
  }, [revealed]);
  // Its sound comes up as the picture does, while Aster's music steps back; both return the same way.
  // Music the user starts meanwhile has the room: this trailer stays silent from then on.
  const [hushed, setHushed] = useState(false);
  const [sound, setSound] = useState<"confirmed" | "blocked">();
  useLayoutEffect(() => { setHushed(false); setSound(undefined); }, [mounted]);
  useLayoutEffect(() => { if (!audio) setSound(undefined); }, [audio]);
  // Keep the poster above the iframe until playback with positive volume is established. WebView2
  // may let an embed play muted and pause it only when its audio is turned up.
  const waitingForSound = revealed && audio && !hushed && sound !== "confirmed";
  const shown = revealed && !waitingForSound;
  const audible = revealed && audio && !hushed && sound !== "blocked";
  const finishFall = useRef<() => void>(undefined);
  useEffect(() => {
    if (!audible) return;
    const player = frame.current?.contentWindow;
    if (!player) return;
    finishFall.current?.();
    const tell = (func: string, args: unknown[] = []) => player.postMessage(JSON.stringify({ event: "command", func, args }), YOUTUBE);
    const mute = () => { tell("setVolume", [0]); tell("mute"); };
    let active = true;
    let interrupted = false;
    let finished = false;
    let probed = false;
    let confirmed = false;
    const lease = claimCinemaAudio(() => {
      interrupted = true;
      mute();
      if (probed && !confirmed) setSound("blocked");
      else setHushed(true);
    });
    let volume = 0;
    let rise = 0;
    let fall = 0;
    let safety = 0;
    let probeTimeout = 0;
    let unmuted = false;
    let positiveVolume = false;
    let heardTime: number | undefined;
    const hear = (info: TrailerPlayerReport) => {
      if (!active || finished || !probed || confirmed) return;
      if (typeof info.muted === "boolean") unmuted = !info.muted;
      if (typeof info.volume === "number") positiveVolume = info.volume > 0;
      if (!unmuted || !positiveVolume || typeof info.currentTime !== "number") return;
      if (heardTime === undefined) { heardTime = info.currentTime; return; }
      if (info.currentTime <= heardTime + .01) return;
      confirmed = true;
      window.clearTimeout(probeTimeout);
      setSound("confirmed");
      const began = performance.now();
      rise = window.setInterval(() => {
        volume = Math.min(1, .01 + (performance.now() - began) / TRAILER_SOUND_FADE);
        tell("setVolume", [Math.round(volume * 100)]);
        if (volume >= 1) window.clearInterval(rise);
      }, 50);
    };
    const finish = () => {
      if (finished) return;
      finished = true;
      if (soundReport.current === hear) soundReport.current = undefined;
      window.clearTimeout(probeTimeout);
      window.clearInterval(rise);
      window.clearInterval(fall);
      window.clearTimeout(safety);
      mute();
      lease.release();
      if (finishFall.current === finish) finishFall.current = undefined;
    };
    const blockSound = () => {
      if (!active || finished) return;
      setSound("blocked");
      finish();
    };
    probeTimeout = window.setTimeout(blockSound, TRAILER_AUDIO_PROBE_LIMIT);
    void lease.ready.then(ready => {
      if (!active || finished) return;
      if (!ready) {
        if (isTauri) void api.log("info", "cinema trailer audio: kept muted while other media was active");
        setHushed(true);
        finish();
        return;
      }
      probed = true;
      soundReport.current = hear;
      // Positive volume is necessary to exercise the autoplay rule before the iframe becomes visible.
      tell("setVolume", [1]);
      tell("unMute");
      if (isTauri) void api.log("info", "cinema trailer audio: prior music held; unmute sent to player");
    }, blockSound);
    return () => {
      active = false;
      window.clearInterval(rise);
      if (interrupted || !volume) { finish(); return; }
      const left = performance.now();
      fall = window.setInterval(() => {
        const level = Math.max(0, volume * (1 - (performance.now() - left) / TRAILER_FADE));
        tell("setVolume", [Math.round(level * 100)]);
        if (level <= 0) finish();
      }, 50);
      finishFall.current = finish;
      safety = window.setTimeout(finish, TRAILER_FADE + 100);
    };
  }, [audible]);
  return <div className="cinema-hero-trailer" data-playing={shown || undefined} data-cut={(cut || waitingForSound) || undefined}>
    {mounted && <iframe key={mounted} ref={frame} title="" tabIndex={-1} allow="autoplay; encrypted-media" referrerPolicy="strict-origin-when-cross-origin"
      src={`${YOUTUBE}/embed/${mounted}?autoplay=1&mute=1&controls=0&playsinline=1&enablejsapi=1&rel=0&iv_load_policy=3&disablekb=1&fs=0&origin=${encodeURIComponent(location.origin)}`} />}
  </div>;
}
