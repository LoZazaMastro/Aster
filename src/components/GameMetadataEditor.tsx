import { useEffect, useLayoutEffect, useRef, useState, type MouseEvent } from "react";
import { featureLabel } from "../featureLabel";
import { AnimatePresence } from "motion/react";
import { AsterLoader } from "./AsterLoader";
import { patchAster } from "../aster";
import { errorText, t } from "../i18n";
import { Layer, type Action, useInput } from "../input";
import { toast, useStore } from "../store";
import type { Details, Game } from "../types";
import { nextCinemaFocus } from "../views/cinemaFocus";
import { AsterIcon } from "./AsterIcon";
import { GameAssociationPicker } from "./GameAssociationPicker";
import { GameWorkspace } from "./GameWorkspace";
import { useHints, type Hint } from "./Hints";
import { SetupScroll } from "./SetupScroll";
import { InlineKeyboard } from "./InlineKeyboard";
import "./game-metadata-editor.css";

export type GameMetadata = Pick<Details, "description" | "developers" | "publishers" | "releaseDate" | "genres" | "metacritic" | "userScore" | "features">;

declare module "../types" {
  interface AsterSettings { gameMetadata?: Record<string, GameMetadata> }
}

export function mergeGameMetadata(original: Details | null, custom?: GameMetadata): Details | null {
  return custom && Object.keys(custom).length ? { screenshots: [], ...original, ...custom } : original;
}

const fields = [
  ["description", "Description"],
  ["developers", "Developers"],
  ["publishers", "Publishers"],
  ["releaseDate", "Release date"],
  ["genres", "Genres"],
  ["metacritic", "Critic score"],
  ["userScore", "User score"],
  ["features", "Features"],
] as const;
const maxDescription = 10_000;
const maxEntry = 150;
const maxEntries = 50;
type ScalarField = "description" | "releaseDate" | "metacritic" | "userScore";
type ScoreField = "metacritic" | "userScore";
type ListField = "developers" | "publishers" | "genres" | "features";
type Field = ScalarField | ListField;
type Draft = Record<ScalarField, string> & Record<ListField, string[]>;
type Target = Field | "association" | "reset" | `chip:${ListField}:${number}` | `add:${ListField}`;
const emptyEntries: Record<ListField, string> = { developers: "", publishers: "", genres: "", features: "" };
const directions = { ArrowLeft: "left", ArrowRight: "right", ArrowUp: "up", ArrowDown: "down" } as const;

function listField(field: Field): field is ListField {
  return Object.hasOwn(emptyEntries, field);
}

function scoreField(field: Field): field is ScoreField {
  return field === "metacritic" || field === "userScore";
}

function makeDraft(value: GameMetadata | null): Draft {
  return {
    description: value?.description ?? "",
    developers: value?.developers ?? [],
    publishers: value?.publishers ?? [],
    releaseDate: value?.releaseDate ?? "",
    genres: value?.genres ?? [],
    metacritic: String(value?.metacritic ?? ""),
    userScore: String(value?.userScore ?? ""),
    features: value?.features ?? [],
  };
}

function same(left: string | string[], right: string | string[]) {
  return Array.isArray(left) && Array.isArray(right)
    ? left.length === right.length && left.every((item, index) => item === right[index])
    : left === right;
}

function appendEntry(items: string[], text: string) {
  const value = text.trim();
  return value && items.length < maxEntries && !items.some((item) => item.toLocaleLowerCase() === value.toLocaleLowerCase())
    ? [...items, value]
    : items;
}

function isReleaseDate(value: string) {
  if (!/^\d{4}(?:-\d{2}(?:-\d{2})?)?$/.test(value)) return false;
  const full = value.length === 4 ? value + "-01-01" : value.length === 7 ? value + "-01" : value;
  const parsed = new Date(full + "T00:00:00Z");
  return !Number.isNaN(parsed.valueOf()) && parsed.toISOString().slice(0, 10) === full;
}

export function GameMetadataEditor({ game, original, loading, onClose, onReload }: {
  game: Game; original: Details | null; loading: boolean; onClose: () => void;
  /** Present when the game's association can be corrected; reloads `original` afterwards. */
  onReload?: () => void;
}) {
  const [picker, setPicker] = useState(false);
  const [firstFocus, setFirstFocus] = useState<Target>("description");
  useInput((action) => {
    if (action === "b") return onClose();
    return "silent";
  }, Layer.modal, loading && !picker);
  useHints([["b", "Back"]], Layer.modal, loading && !picker);
  const openPicker = () => {
    if (document.activeElement instanceof HTMLElement) document.activeElement.blur();
    setPicker(true);
  };
  // The new source's fields replace the page, edits included: «Reset metadata» brings the
  // source's back after the player changes them.
  const associated = async () => {
    setPicker(false);
    setFirstFocus("association");
    const stored = useStore.getState().settings?.aster?.gameMetadata;
    if (stored?.[game.id]) {
      const all = { ...stored };
      delete all[game.id];
      try {
        await patchAster({ gameMetadata: all });
      } catch (error) {
        toast(errorText(error), "warn");
      }
    }
    onReload?.();
  };
  return <>
    <GameWorkspace game={game} title={t("Metadata")} className="game-metadata-editor">
      {loading
        ? <div className="game-metadata-loading"><AsterLoader variant="page" delay={200} /></div>
        : <MetadataForm game={game} original={original} onClose={onClose} firstFocus={firstFocus}
          inactive={picker} onAssociate={onReload ? openPicker : undefined} />}
    </GameWorkspace>
    <AnimatePresence>
      {picker && <GameAssociationPicker key="association" game={game} onClose={() => setPicker(false)} onSaved={() => void associated()} />}
    </AnimatePresence>
  </>;
}

function MetadataForm({ game, original, onClose, firstFocus, inactive, onAssociate }: {
  game: Game; original: Details | null; onClose: () => void; firstFocus: Target; inactive: boolean; onAssociate?: () => void;
}) {
  const custom = useStore((state) => state.settings?.aster?.gameMetadata?.[game.id]);
  const [initial, setInitial] = useState(() => makeDraft(mergeGameMetadata(original, custom)));
  const [draft, setDraft] = useState(initial);
  const [entries, setEntries] = useState(emptyEntries);
  const [selection, setSelection] = useState<Target>(firstFocus);
  const [editing, setEditing] = useState<Field | null>(null);
  const [invalid, setInvalid] = useState<Field | null>(null);
  const [busy, setBusy] = useState<"save" | null>(null);
  const editingInput = useRef<HTMLInputElement | HTMLTextAreaElement>(null);
  const pendingFocus = useRef<Target | null>(firstFocus);
  const viewport = useRef<HTMLDivElement>(null);
  const inFlight = useRef<typeof busy>(null);
  const hasOverride = !!custom && Object.keys(custom).length > 0;
  const hasChanges = fields.some(([id]) => !same(draft[id], initial[id]))
    || Object.values(entries).some((entry) => entry.trim());

  const controlFor = (target: Target) => viewport.current?.querySelector<HTMLElement>(`[data-metadata-control="${CSS.escape(target)}"]`);
  const focus = (target: Target) => {
    const control = controlFor(target);
    control?.focus({ preventScroll: true });
    control?.scrollIntoView({ block: "nearest", inline: "nearest", behavior: "instant" });
  };
  const wasInactive = useRef(inactive);
  useEffect(() => {
    if (wasInactive.current && !inactive) focus("association");
    wasInactive.current = inactive;
  });
  useLayoutEffect(() => {
    if (inactive || editing || busy || !pendingFocus.current) return;
    const target = pendingFocus.current;
    pendingFocus.current = null;
    focus(target);
  });
  const add = (id: ListField, value: string) => {
    setDraft((current) => ({ ...current, [id]: appendEntry(current[id], value) }));
    setEntries((current) => ({ ...current, [id]: "" }));
  };
  const remove = (id: ListField, index: number) => {
    const next = draft[id].filter((_, i) => i !== index);
    pendingFocus.current = index < next.length ? `chip:${id}:${index}` : id;
    setDraft((current) => ({ ...current, [id]: next }));
  };
  const change = (id: ScalarField, value: string) => {
    setDraft((current) => ({ ...current, [id]: value }));
    if (invalid === id) setInvalid(null);
  };

  async function persist(reset = false) {
    if (inFlight.current) return;
    const source = makeDraft(original);
    if (reset && !hasOverride) {
      setDraft(source);
      setEntries(emptyEntries);
      setInvalid(null);
      pendingFocus.current = "description";
      return;
    }
    if (!reset && !hasChanges) return onClose();
    const stored = useStore.getState().settings?.aster?.gameMetadata;
    const previous = stored?.[game.id];
    const next: GameMetadata = reset ? {} : { ...previous };
    if (!reset) {
      for (const [id] of fields) {
        const edited = listField(id) ? appendEntry(draft[id], entries[id]) : draft[id];
        if (same(edited, initial[id])) continue;
        const value = Array.isArray(edited) ? edited : edited.trim();
        if (same(value, initial[id])) continue;
        if (same(value, source[id])) {
          delete next[id];
          continue;
        }
        if (value && ((id === "releaseDate" && !isReleaseDate(String(value)))
          || (scoreField(id) && !/^(?:100|\d{1,2})$/.test(String(value))))) {
          setInvalid(id);
          focus(id);
          return;
        }
        Object.assign(next, { [id]: scoreField(id) ? (value ? Number(value) : null) : value || null });
      }
    }
    const all = { ...stored };
    if (Object.keys(next).length) all[game.id] = next;
    else delete all[game.id];
    inFlight.current = "save";
    setBusy("save");
    try {
      await patchAster({ gameMetadata: all });
      if (reset) {
        setDraft(source);
        setInitial(source);
        setEntries(emptyEntries);
        setInvalid(null);
        pendingFocus.current = "description";
      } else onClose();
    } catch (error) {
      const prior = useStore.getState().settings;
      if (prior?.aster?.gameMetadata === all) {
        useStore.setState({ settings: { ...prior, aster: { ...prior.aster, gameMetadata: stored } } });
      }
      toast(errorText(error), "warn");
    } finally {
      inFlight.current = null;
      setBusy(null);
    }
  }

  const beginEditing = (target: Field, field: HTMLInputElement | HTMLTextAreaElement) => {
    if (busy) return;
    editingInput.current = field;
    setEditing(target);
  };
  const navigate = (action: Action) => {
    if (inFlight.current || inactive) return "silent";
    if (action === "b") return void persist();
    const current = controlFor(selection);
    if (action === "a") return current?.click();
    if (action !== "up" && action !== "down" && action !== "left" && action !== "right") return "silent";
    if (!current || !viewport.current) return "edge";
    let controls = [...viewport.current.querySelectorAll<HTMLElement>("[data-metadata-control]:not(:disabled)")];
    if (action === "up" || action === "down") {
      const origin = current.getBoundingClientRect();
      const center = origin.top + origin.height / 2;
      controls = controls.filter((control) => {
        const rect = control.getBoundingClientRect();
        return Math.abs(rect.top + rect.height / 2 - center) >= Math.min(rect.height, origin.height) / 2;
      });
    }
    const next = nextCinemaFocus(controls, current, action);
    if (!next) return "edge";
    focus(next.dataset.metadataControl as Target);
  };
  useInput(navigate, Layer.modal, !editing && !inactive);
  const actionLabel = selection.startsWith("chip:") ? "Remove"
    : fields.some(([id]) => id === selection) ? "Edit" : "Select";
  const hints: Hint[] = [["a", actionLabel], ["b", "Back"]];
  useHints(hints, Layer.modal, !editing && !inactive);

  const control = (target: Target) => ({
    onFocus: () => setSelection(target),
    "data-metadata-control": target,
    "data-focused": selection === target ? "" : undefined,
  });
  const editingFieldProps = (id: Field) => ({
    ...control(id),
    className: "prompt-input aster-keyboard-field",
    readOnly: editing !== id,
    "data-aster-navigation": editing !== id ? "" : undefined,
    onClick: (event: MouseEvent<HTMLInputElement | HTMLTextAreaElement>) => beginEditing(id, event.currentTarget),
  });
  const closeKeyboard = () => {
    pendingFocus.current = editing;
    setEditing(null);
  };
  return <>
    <form className="game-metadata-form" onSubmit={(event) => event.preventDefault()} aria-busy={!!busy || undefined}
      onKeyDown={(event) => {
        if (event.key === "Tab") return event.stopPropagation();
        if (editing || inactive || event.nativeEvent.isComposing) return;
        const action = event.key === "Enter" ? "a" : event.key === "Escape" ? "b" : directions[event.key as keyof typeof directions];
        if (!action) return;
        event.stopPropagation();
        event.preventDefault();
        if (!event.repeat || (action !== "a" && action !== "b")) navigate(action);
      }}>
      <SetupScroll label={t("Metadata")} viewportRef={viewport} className="game-metadata-scroll" frameClassName="is-panel-list game-metadata-scroll-frame">
        <div className="game-metadata-fields">
          {onAssociate && <button type="button" className="aster-row game-metadata-action" {...control("association")}
            onClick={() => { if (!busy) onAssociate(); }}><AsterIcon name="networkLink" /><span>{t("Fix association")}</span></button>}
          {fields.map(([id, text]) => {
            const fieldLabel = t(text);
            const inputId = "aster-metadata-" + id;
            return <div className={"game-metadata-field is-" + id} key={id}>
              <label htmlFor={inputId}>{fieldLabel}</label>
              {listField(id) ? <div className="game-metadata-list">
                {draft[id].map((item, index) => {
                  const title = id === "features" ? featureLabel(item) : item;
                  return <button key={item + ":" + index} type="button" className="game-metadata-chip"
                    aria-label={t("Remove {name}", { name: title })} {...control(`chip:${id}:${index}`)} onClick={() => { if (!busy) remove(id, index); }}>
                    <span>{title}</span><span aria-hidden="true">×</span>
                  </button>;
                })}
                <div className="game-metadata-entry">
                  <input id={inputId} type="text" value={entries[id]} placeholder={t("Add")} maxLength={maxEntry}
                    {...editingFieldProps(id)} onChange={(event) => setEntries({ ...entries, [id]: event.target.value })} />
                  <button className="game-metadata-add" type="button" aria-label={t("Add to {field}", { field: fieldLabel })}
                    disabled={!entries[id].trim()} {...control(`add:${id}`)} onClick={() => { if (!busy) { add(id, entries[id]); focus(id); } }}>+</button>
                </div>
              </div> : id === "description" ? <textarea id={inputId} rows={4} value={draft[id]} maxLength={maxDescription}
                {...editingFieldProps(id)} onChange={(event) => change(id, event.target.value)} />
                : <input id={inputId} type="text" value={draft[id]} inputMode={scoreField(id) ? "numeric" : undefined}
                  placeholder={scoreField(id) ? "0–100" : t("YYYY-MM-DD")} aria-invalid={invalid === id || undefined}
                  aria-describedby={invalid === id ? inputId + "-error" : undefined} {...editingFieldProps(id)}
                  onChange={(event) => change(id, event.target.value)} />}
              {invalid === id && <p id={inputId + "-error"} className="game-metadata-error" role="alert">
                {t(scoreField(id) ? "Use a number from 0 to 100" : "Use YYYY, YYYY-MM or YYYY-MM-DD")}
              </p>}
            </div>;
          })}
          <button type="button" className="aster-row game-metadata-action" {...control("reset")} disabled={!hasOverride && !hasChanges}
            onClick={() => void persist(true)}>{t("Reset metadata")}</button>
          {busy === "save" && <p className="game-metadata-loading" role="status">{t("Saving…")}</p>}
        </div>
      </SetupScroll>
    </form>
    {editing && <InlineKeyboard field={editingInput} value={listField(editing) ? entries[editing] : draft[editing]}
      multiline={editing === "description"} maxLength={editing === "description" ? maxDescription : listField(editing) ? maxEntry : undefined}
      onChange={(value) => {
        if (listField(editing)) setEntries((before) => ({ ...before, [editing]: value }));
        else change(editing, value);
      }} onCancel={closeKeyboard} onConfirm={(value) => {
        closeKeyboard();
        if (listField(editing)) add(editing, value);
      }} />}
  </>;
}

