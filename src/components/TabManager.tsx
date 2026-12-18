import { pagePopupHost } from "../surface";
import { useReducedMotion } from "motion/react";
import { useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { BUILTIN_TABS, patchAster, tabName, tabOptions } from "../aster";
import { HOME_MEDIA } from "../homeMedia";
import { t } from "../i18n";
import { Layer, useInput } from "../input";
import { hasEmulatedGames, toast, useStore, type View } from "../store";
import { useServiceLinks } from "../serviceLinks";
import type { AsterSettings, CustomTab, TabRuleKind } from "../types";
import type { Hint, PanelRow } from "../ui";
import { HomeMediaIcon } from "./HomeMediaIcon";
import { SettingsPopup } from "./SettingsPopup";
import { TabIconPicker } from "./TabIconPicker";
import { TextPrompt } from "./TextPrompt";
import "./tab-manager.css";

const RULES: [TabRuleKind, string, boolean?][] = [
  ["title", "Title contains", true], ["source", "Source", true], ["installed", "Installed"],
  ["favorite", "Favorites"], ["played", "Played"], ["unplayed", "Unplayed"],
  ["tag", "Tag or genre", true], ["folder", "Install folder", true],
  ["minutes", "Playtime in minutes", true], ["size", "Size in GiB", true],
];

type Item = ReturnType<typeof tabOptions>[number];
export function TabManager({ onClose }: { onClose: () => void }) {
  const settings = useStore((s) => s.settings);
  const prefs = settings?.aster;
  const accounts = useStore((s) => s.accounts);
  const links = useServiceLinks();
  const [focus, setFocus] = useState<View | null>(null);
  const [selected, setSelected] = useState<View | null>(null);
  const [iconTarget, setIconTarget] = useState<View | null>(null);
  const [ruleIndex, setRuleIndex] = useState<number | null>(null);
  const [prompt, setPrompt] = useState<{ title: string; initial: string; save: (value: string) => void } | null>(null);
  const emulated = useStore(hasEmulatedGames);
  const all = tabOptions(settings, accounts, links, emulated);
  const available = all.filter((option) => option.available);
  const defaultHidden = BUILTIN_TABS.filter((x) => all.some((option) => option.id === x.id && !option.visible)).map((x) => x.id);
  const hidden = prefs?.hiddenTabs ?? defaultHidden;
  const custom = prefs?.tabs ?? [];
  const tab = custom.find((x) => `custom:${x.id}` === selected);
  const index = all.findIndex((x) => x.id === selected);
  const item = all[index];
  const iconItem = all.find(({ id }) => id === iconTarget);
  const save = (patch: Partial<AsterSettings>) => { void patchAster(patch).catch(() => toast(t("Could not save settings"), "warn")); };
  const setTab = (change: Partial<CustomTab>) => save({ tabs: custom.map((x) => x.id === tab?.id ? { ...x, ...change } : x) });
  const toggle = (option: Item) => {
    if (option.required) return;
    const shown = all.filter((tab) => tab.available && tab.visible && !tab.required);
    if (shown.length === 1 && shown[0].id === option.id) return toast(t("Keep at least one section visible"), "warn");
    if (option.id.startsWith("custom:")) return save({ tabs: custom.map((entry) => `custom:${entry.id}` === option.id ? { ...entry, hidden: option.visible } : entry) });
    const id = BUILTIN_TABS.find((x) => x.id === option.id)?.id;
    if (id) save({ hiddenTabs: option.visible ? [...hidden, id] : hidden.filter((x) => x !== id) });
  };
  const changeIcon = (id: View, value?: string) => {
    const tabIcons = { ...prefs?.tabIcons };
    if (value) tabIcons[id] = value;
    else delete tabIcons[id];
    const media = HOME_MEDIA.find((entry) => entry.id === id);
    const legacy = media ? prefs?.homeMedia?.[media.id] : undefined;
    save({ tabIcons, ...(media && legacy?.icon ? {
      homeMedia: { ...prefs?.homeMedia, [media.id]: { shown: legacy.shown } },
    } : {}) });
    setIconTarget(null);
  };
  const order = (ids: View[]) => {
    const known = new Set(all.map(({ id }) => id));
    const nextOrder = ids.filter((id) => known.has(id));
    const reordered = new Set(nextOrder);
    const previous = new Set(prefs?.tabOrder);
    let next = 0;
    save({ tabOrder: all.filter(({ id }) => reordered.has(id) || previous.has(id))
      .map(({ id }) => reordered.has(id) ? nextOrder[next++] : id) });
  };
  const text = (title: string, initial: string, save: (value: string) => void) => setPrompt({ title, initial, save });
  const rows: PanelRow[] = tab && item ? [
      { id: "rename", label: t("Rename section"), run: () => text(t("Rename section"), tab.name, (name) => setTab({ name: name.slice(0, 32) })) },
      { id: "match", label: t(tab.match === "all" ? "All rules" : "Any rule"), run: () => setTab({ match: tab.match === "all" ? "any" : "all" }) },
      ...tab.rules.map((rule, n) => ({ id: `rule${n}`, label: t(RULES.find(([key]) => key === rule.kind)?.[1] ?? rule.kind), detail: rule.value, value: t(rule.exclude ? "Exclude" : "Include"), run: () => setRuleIndex(n) })),
      { id: "add-rule", label: t("Add rule"), run: () => setRuleIndex(tab.rules.length) },
      { id: "remove", label: t("Remove section"), disabled: all.filter((x) => x.available && x.visible && !x.required).every((x) => x.id === item.id), run: () => {
        const tabIcons = { ...prefs?.tabIcons };
        delete tabIcons[item.id];
        save({ tabs: custom.filter((x) => x.id !== tab.id), tabOrder: prefs?.tabOrder?.filter((id) => id !== selected), tabIcons });
        setSelected(null);
      } },
  ] : [];
  const rule = ruleIndex != null ? tab?.rules[ruleIndex] : null;
  const ruleRows = tab && ruleIndex != null ? [
    ...RULES.map(([kind, label, withValue]) => {
      const write = (value?: string) => {
        const rules = tab.rules.slice();
        rules[ruleIndex] = { kind, value, exclude: rule?.exclude };
        setTab({ rules });
        setRuleIndex(null);
      };
      return { id: kind, label: t(label), run: () => withValue ? text(t(label), rule?.kind === kind ? rule.value ?? "" : "", write) : write() };
    }),
    ...(rule ? [
      { id: "exclude", label: t(rule.exclude ? "Include" : "Exclude"), run: () => {
        setTab({ rules: tab.rules.map((x, i) => i === ruleIndex ? { ...x, exclude: !x.exclude } : x) });
        setRuleIndex(null);
      } },
      { id: "remove", label: t("Remove rule"), run: () => { setTab({ rules: tab.rules.filter((_, i) => i !== ruleIndex) }); setRuleIndex(null); } },
    ] : []),
  ] : null;

  // Andrea, 10 Dec (E79): Manage tabs is a pop-up like «Manage installed games», with Settings' rows and
  // switches. One pop-up for its three pages (sections, a custom section, a rule): only the list changes.
  const [draft, setDraft] = useState<View[] | null>(null);
  const [moving, setMoving] = useState<View | null>(null);
  const page = ruleRows ? "rule" : item ? "tab" : "overview";
  const shownItems = draft ? draft.flatMap((id) => available.filter((option) => option.id === id)) : available;
  const current = available.find((option) => option.id === (moving ?? focus)) ?? available[0];
  const live = !prompt && !iconItem;
  // Andrea, 10 Dec: a moved section slides to its new place, and the one it swaps with slides the other way.
  const reduced = useReducedMotion();
  const drawn = useRef<Map<string, number> | null>(null);
  const rowBoxes = () => new Map(Array.from(document.querySelectorAll<HTMLElement>(".settings-popup [data-guide-target^='row-']"),
    (row) => [row.dataset.guideTarget!, row.getBoundingClientRect().top]));
  useLayoutEffect(() => {
    const before = drawn.current;
    drawn.current = null;
    if (!before || reduced) return;
    for (const [target, top] of rowBoxes()) {
      const shift = (before.get(target) ?? top) - top;
      const row = document.querySelector<HTMLElement>(`.settings-popup [data-guide-target='${target}']`);
      if (shift && row) row.animate([{ transform: `translateY(${shift}px)` }, { transform: "none" }], { duration: 200, easing: "cubic-bezier(.2, .8, .2, 1)" });
    }
  }, [draft]);
  const confirm = (keep: boolean) => {
    if (keep && draft) order(draft);
    if (moving) setFocus(moving);
    setDraft(null);
    setMoving(null);
  };
  useInput((action, repeat) => {
    if (draft) {
      // Andrea, 10 Dec: X, which started the reorder, also confirms it.
      // Andrea, 14 Dec: «se premo A o B mentre sto spostando non succede un cazzo»: A fell into the
      // "silent" below before reaching the row, and X, which started the move, did too. Both keep the new place.
      if (action === "a" || action === "x") return repeat ? "silent" : confirm(true);
      if (action === "b") return confirm(false);
      if (action === "up" || action === "down") {
        const at = draft.indexOf(moving!);
        const to = at + (action === "up" ? -1 : 1);
        if (to < 0 || to >= draft.length) return "edge";
        const next = draft.slice();
        [next[at], next[to]] = [next[to], next[at]];
        drawn.current = rowBoxes();
        setDraft(next);
        return;
      }
      return "silent";
    }
    if (action === "x" && current && available.length > 1) {
      setDraft(available.map(({ id }) => id));
      setMoving(current.id);
      return;
    }
    if (action === "y" && current) return setIconTarget(current.id);
    if (action === "menu" && current?.id.startsWith("custom:")) return setSelected(current.id);
    return false;
  }, Layer.modal + 1, page === "overview" && live);
  const overviewRows: PanelRow[] = shownItems.map((option) => ({
    id: option.id, label: tabName(option), leading: <HomeMediaIcon kind={option.icon} />,
    value: option.required ? undefined : <span className={`switch${option.visible ? " on" : ""}`} aria-hidden="true"><span /></span>,
    checked: !draft && !option.required ? option.visible : undefined,
    readOnly: option.required && !draft ? true : undefined, pressed: moving === option.id || undefined,
    hint: draft ? "Confirm" : option.visible ? "Hide section" : "Show section",
    run: () => draft ? confirm(true) : toggle(option),
  }));
  const overviewHints: Hint[] = draft ? [["dpad", "Move"]] : [
    ...(available.length > 1 ? [["x", "Reorder sections"] as Hint] : []),
    ...(current ? [["y", "Change icon"] as Hint] : []),
    ...(current?.id.startsWith("custom:") ? [["menu", "Edit"] as Hint] : []),
  ];
  const listRows = page === "rule" ? ruleRows! : page === "tab" ? rows : overviewRows;

  return <>
    <SettingsPopup label={t("Manage tabs")} active={live}
      heading={page === "rule" ? t("Add rule") : page === "tab" && item ? tabName(item) : t("Manage tabs")}
      listKey={page === "overview" ? "overview" : page === "tab" ? "tab:" + selected : "rule"}
      initialId={page === "overview" ? (moving ?? focus ?? undefined) : undefined}
      rows={listRows} extraHints={page === "overview" ? overviewHints : undefined}
      onFocusRow={page === "overview" && !draft ? (id) => setFocus(id as View) : undefined}
      onClose={page === "rule" ? () => setRuleIndex(null) : page === "tab" ? () => setSelected(null) : onClose} />
    {/* Andrea, 11 Dec (E63): Manage tabs is portalled above the app; the picker rendered inside Settings stayed under it. */}
    {iconItem && createPortal(<TabIconPicker key={iconItem.id} name={tabName(iconItem)} value={iconItem.icon}
      defaultIcon={BUILTIN_TABS.find(({ id }) => id === iconItem.id)?.icon ?? "collection"}
      onSelect={(value) => changeIcon(iconItem.id, value)} onClose={() => setIconTarget(null)} />, pagePopupHost())}
    {prompt && <TextPrompt title={prompt.title} hint="" initial={prompt.initial} onDone={(value) => {
      if (value) prompt.save(value);
      setPrompt(null);
    }} />}
  </>;
}