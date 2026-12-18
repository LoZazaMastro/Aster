import { backdropDismiss } from "./backdropDismiss";
import { useId, useLayoutEffect, useRef } from "react";
import { createPortal } from "react-dom";
import { motion, useIsPresent, useReducedMotion } from "motion/react";
import { siIgdb, siIgn, siPlaystation } from "simple-icons";
import { t } from "../i18n";
import { Layer, useInput } from "../input";
import { ease } from "../motion";
import { nextCinemaFocus } from "../views/cinemaFocus";
import { useHints } from "./Hints";
import { IidbLogo } from "./IidbLogo";
import { AsterIcon } from "./AsterIcon";
import { SourceIcon } from "./Glyph";
import { SetupScroll } from "./SetupScroll";
import "./artwork-filter-panel.css";

type Option = { id: string; label: string; selected: boolean; run: () => void };
export type ArtworkFilterGroup = { id: string; title: string; options: readonly Option[]; style?: "check" | "row" | "choice" };

const sourceBrands: Record<string, string> = { playstation: siPlaystation.path, igdb: siIgdb.path, ign: siIgn.path };
const sourceIcons: Record<string, string> = { steamgriddb: "steamgriddb", nintendo: "starFilled", launchbox: "launchbox", local: "photo" };

export function ArtworkSourceLabel({ source, label }: { source: string; label: string }) {
  return <span className="art-source-brand" data-artwork-source={source}>
    <ArtworkSourceMark source={source} />{label}
  </span>;
}

function ArtworkSourceMark({ source }: { source: string }) {
  const brand = sourceBrands[source];
  return <span className="art-filter-brand" aria-hidden="true">
    {source === "iidb" ? <IidbLogo /> : source === "xbox" ? <SourceIcon source="xbox" />
      : brand ? <svg viewBox="0 0 24 24" fill="currentColor"><path d={brand} /></svg>
        : <AsterIcon name={sourceIcons[source] ?? "photo"} />}
  </span>;
}

function Check() {
  return <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.5" strokeLinecap="round" strokeLinejoin="round"><path d="m5 12 4 4 10-10" /></svg>;
}

function FilterGroup({ group }: { group: ArtworkFilterGroup }) {
  const { id, title, options, style } = group;
  const source = id === "source";
  return <section className="art-filter-group" data-artwork-filter-group={id} aria-label={title}>
    <h3>{title}</h3>
    <div className={`art-filter-options${source ? " is-source" : style === "row" ? " is-row" : ""}`}>
      {options.map((option) => <button type="button" className={`setting art-filter-option${source ? " art-filter-source-option" : ""}`}
        key={option.id} data-artwork-filter={`${id}:${option.id}`} data-artwork-source={source ? option.id : undefined}
        aria-pressed={style === "row" ? undefined : option.selected} onClick={option.run}>
        {source && <ArtworkSourceMark source={option.id} />}
        {style === "check" && <span className="art-filter-check" aria-hidden="true">{option.selected && <Check />}</span>}
        <span className="art-filter-label">{option.label}</span>
        {source && <span className="art-filter-source-check" aria-hidden="true">{option.selected && <Check />}</span>}
      </button>)}
    </div>
  </section>;
}

export function ArtworkFilterPanel({ groups, reset, close, active, returningFromProducts }: {
  groups: ArtworkFilterGroup[];
  reset?: () => void;
  close: () => void;
  active: boolean;
  returningFromProducts: boolean;
}) {
  const title = useId();
  const panel = useRef<HTMLElement>(null);
  const focused = useRef(returningFromProducts ? "game:game-title" : undefined);
  const present = useIsPresent();
  const reduced = useReducedMotion();
  const priority = Layer.modal + 2;
  const source = groups.find(({ id }) => id === "source");
  // Andrea, 10 Dec (E57): the filters keep their layout of buttons; changing the source changes the groups shown.
  // The drop-down rule of 26 Nov is for Sort and filter, not for these filters.
  const isContext = ({ id }: ArtworkFilterGroup) => id === "game" || id === "settings";
  const context = groups.filter(isContext);
  const filters = groups.filter((group) => group !== source && !isContext(group));
  const controls = () => Array.from(panel.current?.querySelectorAll<HTMLButtonElement>("[data-artwork-filter]") ?? []);
  const currentControl = (buttons: HTMLButtonElement[]) => buttons.find((button) => button === document.activeElement)
    ?? buttons.find((button) => button.dataset.artworkFilter === focused.current)
    ?? buttons.find((button) => button.hasAttribute("data-artwork-source") && button.getAttribute("aria-pressed") === "true")
    ?? buttons[0];
  useLayoutEffect(() => {
    if (present && active && !panel.current?.contains(document.activeElement)) {
      currentControl(controls())?.focus({ preventScroll: true });
    }
  });
  useInput((action, repeat) => {
    if (action === "b" || action === "x") return repeat ? "silent" : close();
    const buttons = controls();
    const current = currentControl(buttons);
    if (action === "a") return current && !repeat ? current.click() : "silent";
    if (current && (action === "up" || action === "down" || action === "left" || action === "right")) {
      const next = nextCinemaFocus(buttons, current, action);
      if (!next) return "edge";
      next.focus({ preventScroll: true });
      next.scrollIntoView({ block: "nearest", inline: "nearest", behavior: repeat || reduced ? "instant" : "smooth" });
      return;
    }
    return "silent";
  }, priority, present && active);
  useHints([["a", "Select"], ["b", "Back"]], priority, present && active);

  return createPortal(<motion.div className="artwork-preview-overlay art-filter-overlay" inert={!present || !active}
    initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={{ duration: reduced ? 0 : .18, ease }}
    {...backdropDismiss(() => { if (active) close(); })}>
    <motion.section ref={panel} className="art-filter-panel aster-screen-enter" role="dialog" aria-modal={active || undefined} aria-labelledby={title}
      onFocus={(event) => { if (event.target instanceof HTMLButtonElement) focused.current = event.target.dataset.artworkFilter; }}
      initial={false}>
      <header className="art-filter-head"><h2 id={title}>{t("Filters")}</h2></header>
      <SetupScroll className="art-filter-groups" frameClassName="is-panel-list art-filter-scroll" label={t("Filters")}>
        {source && <FilterGroup group={source} />}
        {context.length > 0 && <div className="art-filter-context">
          {context.map((group) => <FilterGroup key={group.id} group={group} />)}
        </div>}
        {filters.map(group => <FilterGroup key={group.id} group={group} />)}
        {reset && <button type="button" className="setting art-filter-option art-filter-reset" data-artwork-filter="reset" onClick={reset}>{t("Reset filters")}</button>}
      </SetupScroll>
    </motion.section>
  </motion.div>, document.querySelector(".app") ?? document.body);
}
